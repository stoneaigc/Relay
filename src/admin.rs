use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, Path, State},
    http::HeaderMap,
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::{EmailConfig, ProviderKind};
use crate::error::ApiError;
use crate::state::{AppState, KeyEntry, UserState};
use crate::{jwt, storage};

/// 任何模型/组/路由改动后,从 DB 重建内存路由图。
async fn rebuild_routing(state: &AppState) -> Result<(), ApiError> {
    let r = storage::load_routing(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    state.rebuild_concurrency();
    state.routing.store(Arc::new(r));
    Ok(())
}

fn admin_guard(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    // 管理员专属 Key:由外层 admin_key_auth 中间件校验后注入身份头
    // (客户端伪造值会被中间件先清除,仅服务端校验通过才写入)。
    if headers.contains_key(ADMIN_IDENTITY_HEADER) {
        return Ok(());
    }
    let cfg = state.config();
    jwt::from_headers(&cfg.auth.jwt_secret, headers, "admin").map(|_| ())
}

/// 服务端注入的管理员身份头(admin_key_auth 中间件写入;入站一律清除防伪造)。
pub const ADMIN_IDENTITY_HEADER: &str = "x-admin-identity";

/// admin_api 外层认证中间件:支持「管理员专属 API Key」(Bearer relay_adm_*)直连管理接口。
/// JWT 请求原样透传给既有 admin_guard;Key 请求查库校验后注入身份与审计归因头。
pub async fn admin_key_auth(
    State(state): State<Arc<AppState>>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::header::AUTHORIZATION;
    // 防伪造:无论何种通道,先清掉客户端自带的两类服务端头。
    req.headers_mut().remove(ADMIN_IDENTITY_HEADER);
    req.headers_mut().remove(crate::audit::AUDIT_ACTOR_HEADER);
    let key_token = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| t.starts_with(storage::ADMIN_KEY_PREFIX))
        .map(str::to_string);
    if let Some(token) = key_token {
        return match storage::find_admin_key(&state.db, &storage::hash_key(&token)).await {
            Ok(Some((id, name))) => {
                storage::touch_admin_key(&state.db, id).await;
                if let Ok(hv) = axum::http::HeaderValue::from_str(&name) {
                    req.headers_mut().insert(ADMIN_IDENTITY_HEADER, hv);
                }
                let actor = format!("admin-key:{name}");
                if let Ok(hv) = axum::http::HeaderValue::from_str(&actor) {
                    req.headers_mut().insert(crate::audit::AUDIT_ACTOR_HEADER, hv);
                }
                next.run(req).await
            }
            _ => ApiError::Unauthorized.into_response(),
        };
    }
    next.run(req).await
}

/// 价格合法性:可空;有值时必须是有限非负数($/1M tokens)。
fn price_ok(p: Option<f64>) -> bool {
    p.map(|v| v.is_finite() && v >= 0.0).unwrap_or(true)
}

/// base_url 合法性:必须是可解析的 http(s) 地址,防止任意字符串入库污染配置。
fn valid_base_url(u: &str) -> bool {
    matches!(reqwest::Url::parse(u.trim()), Ok(p) if matches!(p.scheme(), "http" | "https"))
}

/// 统一分页查询参数:page(默认1,>=1)、page_size(默认20,clamp到1..=100)。
#[derive(Deserialize, Default)]
pub struct PageQuery {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_size: Option<u32>,
}

/// GET /admin/api/users 的查询参数(分页 + 关键字搜索)。
#[derive(Deserialize)]
pub struct UsersQuery {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_size: Option<u32>,
    /// 搜索关键字:模糊匹配 用户名/手机号/用户ID(大小写不敏感)。
    #[serde(default)]
    pub q: Option<String>,
}

/// 规范化分页参数,返回 (page, page_size, offset)。
pub fn normalize_page(page: Option<u32>, page_size: Option<u32>) -> (u32, u32, u32) {
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(20).clamp(1, 100);
    // 极大的 page 会让 (page-1)*page_size 溢出：debug 下 panic、release 下回绕出错误偏移。
    // 用饱和乘法保证任意 page 参数都只会得到空结果，不会打断请求或进程。
    (page, page_size, (page - 1).saturating_mul(page_size))
}

/// 计算总页数:ceil(total / page_size)。
pub fn total_pages(total: i64, page_size: u32) -> u64 {
    if total <= 0 {
        0
    } else {
        ((total as u64) + (page_size as u64) - 1) / (page_size as u64)
    }
}

#[derive(Deserialize)]
pub struct AdminLogin {
    pub username: String,
    pub password: String,
}

/// POST /admin/auth/login
pub async fn login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(body): Json<AdminLogin>,
) -> Result<axum::response::Response, ApiError> {
    // 防爆破:按 IP 滑动窗口计数,5 次失败锁 15 分钟。
    let guard_key = format!("adm:{}", addr.ip());
    if let Some(secs) = state.login_guard.locked_for(&guard_key) {
        return Err(ApiError::TooManyAttempts(format!(
            "失败次数过多,请 {secs} 秒后再试"
        )));
    }
    let (ok, secret, ttl) = {
        let cfg = state.config();
        // 口令校验:后台改过密(settings.admin.password_hash,argon2)则优先;否则用 env/config 明文。
        let pass_ok = match cfg.admin.password_hash.as_deref() {
            Some(hash) => crate::storage::verify_password(hash, &body.password).0,
            None => body.password == cfg.admin.password,
        };
        (
            body.username == cfg.admin.username && pass_ok,
            cfg.auth.jwt_secret.clone(),
            cfg.auth.session_ttl_secs,
        )
    };
    if !ok {
        state.login_guard.record_failure(&guard_key);
        return Err(ApiError::InvalidCredentials);
    }
    state.login_guard.clear(&guard_key);
    let token = jwt::issue(&secret, &body.username, "admin", ttl)?;
    // 响应头回传真实用户名,供审计中间件覆盖 anonymous(响应头客户端不可伪造)。
    let mut resp = Json(json!({ "token": token })).into_response();
    if let Ok(v) = axum::http::HeaderValue::from_str(&body.username) {
        resp.headers_mut().insert(crate::audit::AUDIT_ACTOR_HEADER, v);
    }
    Ok(resp)
}

#[derive(Deserialize)]
pub struct ChangeAdminPassword {
    pub old_password: String,
    pub new_password: String,
}

/// POST /admin/api/auth/change-password —— 后台修改管理员密码。
/// 新口令以 argon2 哈希存 settings.admin.*,刷新内存 Config 即时生效;
/// env/config 中的明文口令此后仅作「哈希被清掉时」的兜底。操作经审计中间件留痕(不落请求体)。
pub async fn change_admin_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ChangeAdminPassword>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.new_password.len() < 8 {
        return Err(ApiError::BadRequest("新密码至少 8 位".into()));
    }
    // 旧密码校验:与登录同口径(哈希优先,否则 env/config 明文)。
    let (cur_hash, cur_pass) = {
        let cfg = state.config();
        (cfg.admin.password_hash.clone(), cfg.admin.password.clone())
    };
    let old_ok = match cur_hash.as_deref() {
        Some(hash) => crate::storage::verify_password(hash, &body.old_password).0,
        None => body.old_password == cur_pass,
    };
    if !old_ok {
        return Err(ApiError::InvalidCredentials);
    }
    let new_hash = crate::storage::hash_password(&body.new_password);
    storage::set_settings(
        &state.db,
        &[(crate::settings::K_ADMIN_PASSWORD_HASH.to_string(), new_hash)],
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 刷新内存 Config:重读 admin.* 覆盖当前快照。
    let kv = storage::load_settings(&state.db, crate::settings::ADMIN_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_admin_settings(&mut new_cfg, &kv);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

/// POST /admin/api/portal-sso —— 管理员一键切换门户:
/// 按管理员用户名查找同名门户用户;首次使用时自动创建独立门户账号,仍只签发 portal 令牌。
/// 不允许 admin 令牌直接访问门户 API,两种凭证的权限边界保持不变。
pub async fn portal_sso(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let cfg = state.config();
    let claims = jwt::from_headers(&cfg.auth.jwt_secret, &headers, "admin")?;
    let username = claims.sub.trim().to_string();
    let existing = storage::find_user_by_username(&state.db, &username)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (id, created) = match existing {
        Some((id, _)) => (id, false),
        None => {
            let active_group = storage::active_group_id(&state.db)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            let id = storage::admin_create_user(
                &state.db,
                &username,
                &storage::hash_password(&storage::gen_default_password()),
                None,
                None,
                cfg.defaults.signup_grant_tokens,
                active_group,
                "admin",
                None,
                None,
                None,
            )
            .await
            .map_err(|e| ApiError::Internal(format!("自动创建门户账号失败: {e}")))?;
            let limit = if cfg.defaults.concurrency_limit == 0 { u32::MAX } else { cfg.defaults.concurrency_limit };
            let us = Arc::new(crate::state::UserState::new(
                id,
                "admin",
                cfg.defaults.signup_grant_tokens,
                0,
                limit,
                0,
                1.0,
                active_group.unwrap_or(0),
                0,
            ));
            us.set_limits(cfg.defaults.rpm_limit, cfg.defaults.tpm_limit);
            state.users.insert(id, us);
            (id, true)
        }
    };
    let token = jwt::issue_portal_for_admin(
        &cfg.auth.jwt_secret.clone(),
        &id.to_string(),
        cfg.auth.session_ttl_secs,
    )?;
    Ok(Json(json!({
        "role": "user",
        "token": token,
        "username": username,
        "created": created,
    })))
}

/// GET /admin/overview —— 概览统计(累计)。
pub async fn overview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let tz = state.config().defaults.tz_offset_hours;
    let data = storage::overview(&state.db, tz)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(data))
}

#[derive(Deserialize)]
pub struct SeriesQuery {
    #[serde(default)]
    pub granularity: Option<String>,
}

#[derive(Deserialize)]
pub struct DaysQuery {
    #[serde(default)]
    pub days: Option<u32>,
}

/// GET /admin/overview/series?granularity=day|week|month —— 全站消耗趋势。
pub async fn overview_series(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<SeriesQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let tz = state.config().defaults.tz_offset_hours;
    let gran = q.granularity.as_deref().unwrap_or("day");
    // 默认窗口:日 30、周 12、月 12。
    let periods = match gran {
        "week" | "month" => 12,
        _ => 30,
    };
    let data = storage::global_series(&state.db, gran, periods, tz)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "granularity": gran, "data": data })))
}

/// GET /admin/users?page=&page_size=&q= —— 所有用户(余额取内存实时值,分页,支持关键字搜索)。
pub async fn list_users(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<UsersQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let (page, page_size, offset) = normalize_page(q.page, q.page_size);
    let (rows, total) = storage::list_users_page(&state.db, page_size as i64, offset as i64, q.q.as_deref())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let tz = state.config().defaults.tz_offset_hours;
    let used_map = storage::usage_by_user(&state.db, None).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    let today_map = storage::usage_by_user(&state.db, Some(storage::today_start(tz))).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    let month_map = storage::usage_by_user(&state.db, Some(storage::month_start(tz))).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    // 用户组名称映射(展示继承来源)。
    let group_names: std::collections::HashMap<i64, String> = storage::list_user_groups(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .into_iter()
        .filter_map(|g| {
            let id = g.get("id")?.as_i64()?;
            let name = g.get("name")?.as_str()?.to_string();
            Some((id, name))
        })
        .collect();
    let data: Vec<Value> = rows
        .iter()
        .map(|u| {
            let live = state.user(&u.id);
            let balance = live.as_ref().map(|x| x.balance()).unwrap_or(u.token_balance);
            // 套餐余量(未过期桶)与主余额分开返回：门户概览「余额」= 主余额+套餐余量，
            // 管理端列表同时给出 available_balance，避免两边都叫「余额」却口径不同。
            let plan_balance = live.as_ref().map(|x| x.available() - x.balance()).unwrap_or(0);
            let uid = u.id.to_string();
            let used = used_map.get(&uid).copied().unwrap_or(0);
            let today = today_map.get(&uid).copied().unwrap_or(0);
            // 内存哨兵 u32::MAX(不限)对外呈现为 0。
            let live_cl = live
                .as_ref()
                .map(|x| x.concurrency_limit.load(Ordering::Relaxed))
                .filter(|v| *v != u32::MAX)
                .map(|v| v as i64);
            let ug_name = u
                .user_group_id
                .and_then(|g| group_names.get(&g).cloned());
            json!({
                "id": u.id,
                "username": u.username,
                "display_name": u.display_name,
                "email": u.email,
                "phone": u.phone,
                "status": u.status,
                "balance": balance,
                "plan_balance": plan_balance,
                "available_balance": balance + plan_balance,
                "used": used,
                "today": today,
                "used_month": month_map.get(&uid).copied().unwrap_or(0),
                "granted": used + balance + plan_balance,
                "concurrency_limit": live_cl.or(u.concurrency_limit),
                // 原始显式值(未与运行时生效值合并):编辑表单回显用,null = 继承。
                // 若只有合并后的生效值,继承中的用户一打开编辑框就显示全局默认,
                // 保存任意字段都会把继承静默固化为显式值。
                "concurrency_limit_raw": u.concurrency_limit,
                "rpm_limit": u.rpm_limit,
                "tpm_limit": u.tpm_limit,
                "group_id": live.as_ref().map(|x| x.group()).unwrap_or(u.group_id.unwrap_or(0)),
                "user_group_id": u.user_group_id,
                "user_group_name": ug_name,
                "password_changed": u.password_changed,
                "initial_password": u.initial_password,
                "budget_daily_tokens": u.budget_daily_tokens,
                "budget_monthly_tokens": u.budget_monthly_tokens,
                "source": u.source,
                "created_at": u.created_at,
            })
        })
        .collect();
    Ok(Json(json!({
        "data": data,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

#[derive(Deserialize)]
pub struct CreateUser {
    pub username: String,
    /// 显示名(中文昵称):平台各处展示优先它,空则回退登录用户名。
    pub display_name: Option<String>,
    /// 可空:留空则自动生成 16 位默认密码(加密存档,创建后可查看/复制)。
    pub password: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub group_id: Option<i64>,
    pub user_group_id: Option<i64>,
    pub grant_tokens: Option<i64>,
    pub concurrency_limit: Option<i64>,
    pub rpm_limit: Option<i64>,
    pub tpm_limit: Option<i64>,
    pub budget_daily_tokens: Option<i64>,
    pub budget_monthly_tokens: Option<i64>,
}

/// POST /admin/users
pub async fn create_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<CreateUser>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.username.trim().is_empty() {
        return Err(ApiError::BadRequest("username required".into()));
    }
    // 用户名仅英文:字母开头,可含数字/下划线/中划线,2-32 位(中文姓名走 display_name)。
    {
        let u = body.username.trim();
        let ok = u.len() >= 2
            && u.len() <= 32
            && u.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !ok {
            return Err(ApiError::BadRequest(
                "用户名需为英文:字母开头,可含数字/下划线/中划线,长度 2-32;中文姓名请填 display_name".into(),
            ));
        }
    }
    // 密码可空:留空自动生成 16 位默认密码;手填则最低 8 位(与门户注册口径一致)。
    let initial_plain = match body.password.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => {
            if p.len() < 8 {
                return Err(ApiError::BadRequest("密码至少 8 位".into()));
            }
            p.to_string()
        }
        None => storage::gen_default_password(),
    };
    // 未传 user_group_id 时默认挂 default 用户组;显式传 0 仍可创建不挂组用户。
    let ugid = match body.user_group_id {
        Some(g) if g > 0 => Some(g),
        Some(_) => None,
        None => storage::default_user_group_id(&state.db)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?,
    };
    if let Some(g) = ugid {
        let exists = storage::user_group_exists(&state.db, g)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if !exists {
            return Err(ApiError::BadRequest("用户组不存在".into()));
        }
    }
    let (grant, default_limit, default_rpm, default_tpm) = {
        let cfg = state.config();
        (
            body.grant_tokens.unwrap_or(cfg.defaults.signup_grant_tokens),
            cfg.defaults.concurrency_limit,
            cfg.defaults.rpm_limit,
            cfg.defaults.tpm_limit,
        )
    };
    // 用户组作为限额下层的生效值(用户未显式设置时)。
    let ug = match ugid {
        Some(g) => storage::get_user_group(&state.db, g)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?,
        None => None,
    };
    let resolve_cl = |user_v: Option<i64>, group_v: Option<i64>| -> u32 {
        user_v
            .or(group_v)
            .map(|v| v.max(0) as u32)
            .unwrap_or(default_limit)
    };
    let cl = resolve_cl(body.concurrency_limit, ug.as_ref().and_then(|g| g.max_concurrency));
    let limit = if cl == 0 { u32::MAX } else { cl };
    let gid = match body.group_id {
        Some(g) if g > 0 => Some(g),
        Some(_) => None,
        None => storage::active_group_id(&state.db)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?,
    };
    let pwhash = storage::hash_password(&initial_plain);
    let email = body.email.as_deref().filter(|s| !s.is_empty());
    let phone = body.phone.as_deref().filter(|s| !s.is_empty());

    let id = storage::admin_create_user(
        &state.db,
        body.username.trim(),
        &pwhash,
        email,
        phone,
        grant,
        gid,
        "admin",
        ugid,
        Some(&initial_plain),
        body.display_name.as_deref(),
    )
    .await
    .map_err(|_| ApiError::BadRequest("用户名或手机号已存在".into()))?;
    if body.concurrency_limit.is_some()
        || body.rpm_limit.is_some()
        || body.tpm_limit.is_some()
        || body.budget_daily_tokens.is_some()
        || body.budget_monthly_tokens.is_some()
    {
        storage::update_user(
            &state.db,
            id,
            body.concurrency_limit,
            None,
            None,
            body.rpm_limit,
            body.tpm_limit,
            body.budget_daily_tokens,
            body.budget_monthly_tokens,
            ugid,
        )
        .await
        .ok();
    }
    let rpm = body
        .rpm_limit
        .or(ug.as_ref().and_then(|g| g.rpm_limit))
        .map(|v| v.max(0) as u32)
        .unwrap_or(default_rpm);
    let tpm = body
        .tpm_limit
        .or(ug.as_ref().and_then(|g| g.tpm_limit))
        .map(|v| v.max(0) as u32)
        .unwrap_or(default_tpm);
    // 监控展示名:显示名(中文昵称)优先,回退登录用户名。
    let display = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(body.username.trim());
    let us = Arc::new(UserState::new(id, display, grant, 0, limit, 0, 1.0, gid.unwrap_or(0), ugid.unwrap_or(0)));
    us.set_limits(rpm, tpm);
    us.set_budgets(
        body.budget_daily_tokens
            .or(ug.as_ref().and_then(|g| g.budget_daily))
            .unwrap_or(0)
            .max(0),
        body.budget_monthly_tokens
            .or(ug.as_ref().and_then(|g| g.budget_monthly))
            .unwrap_or(0)
            .max(0),
    );
    state.users.insert(id, us);
    Ok(Json(json!({ "id": id, "initial_password": initial_plain })))
}

/// GET /admin/users/:id
pub async fn get_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let u = storage::get_user(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest("user not found".into()))?;
    let balance = state.user(&id).map(|x| x.balance()).unwrap_or(u.token_balance);
    let live_cl = state
        .user(&id)
        .map(|x| x.concurrency_limit.load(Ordering::Relaxed))
        .filter(|v| *v != u32::MAX)
        .map(|v| v as i64);
    Ok(Json(json!({
        "id": u.id,
        "phone": u.phone,
        "status": u.status,
        "balance": balance,
        "used_total": u.token_used_total,
        "concurrency_limit": live_cl.or(u.concurrency_limit),
        // 同 list_users:编辑表单回显需原始显式值,null = 继承。
        "concurrency_limit_raw": u.concurrency_limit,
        "multiplier": u.bill_multiplier,
        "rpm_limit": u.rpm_limit,
        "tpm_limit": u.tpm_limit,
        "user_group_id": u.user_group_id,
        "password_changed": u.password_changed,
        "initial_password": u.initial_password,
        "created_at": u.created_at,
    })))
}

#[derive(Deserialize)]
pub struct PatchUser {
    pub concurrency_limit: Option<i64>,
    pub status: Option<i64>,
    pub add_tokens: Option<i64>,
    pub bill_multiplier: Option<f64>,
    pub group_id: Option<i64>,   // 绑定模型组(0 = 解绑)
    pub user_group_id: Option<i64>, // 用户组限额模板(0 = 解挂)
    pub rpm_limit: Option<i64>,
    pub tpm_limit: Option<i64>,
    pub budget_daily_tokens: Option<i64>,
    pub budget_monthly_tokens: Option<i64>,
    pub username: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub password: Option<String>, // 留空不改
    /// 显示名(中文昵称):传空串 = 清除,回退登录用户名。
    pub display_name: Option<String>,
}

/// PATCH /admin/users/:id —— 设并发/状态/增减额度(同步内存 + DB)。
pub async fn patch_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchUser>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;

    // 限额字段传负值(-1)= 清除该显式值,回落"继承用户组/全局默认"。
    let cleared_limits = [
        body.concurrency_limit,
        body.rpm_limit,
        body.tpm_limit,
        body.budget_daily_tokens,
        body.budget_monthly_tokens,
    ]
    .iter()
    .any(|v| v.map(|x| x < 0).unwrap_or(false));

    storage::update_user(
        &state.db,
        id,
        body.concurrency_limit,
        body.status,
        body.bill_multiplier,
        body.rpm_limit,
        body.tpm_limit,
        body.budget_daily_tokens,
        body.budget_monthly_tokens,
        body.user_group_id.filter(|g| *g > 0),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 用户组:0 = 解挂(NULL)。
    if body.user_group_id == Some(0) {
        storage::set_user_user_group(&state.db, id, None)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    // 用户组变更 / 限额被清除 时,按解析链重算内存限额(用户显式值 > 组值 > 全局默认)。
    if body.user_group_id.is_some() || cleared_limits {
        let gid = storage::get_user(&state.db, id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
            .and_then(|r| r.user_group_id);
        recompute_members(&state, vec![id], gid).await?;
    }
    if let Some(delta) = body.add_tokens {
        storage::add_tokens(&state.db, id, delta)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }

    if let Some(u) = state.user(&id) {
        // 负值 = 已清除(交由上面的 recompute_members 按解析链回填),此处只处理显式非负值。
        if let Some(cl) = body.concurrency_limit.filter(|v| *v >= 0) {
            // 0 = 显式不限(与解析链语义一致)。
            u.concurrency_limit
                .store(if cl == 0 { u32::MAX } else { cl as u32 }, Ordering::Relaxed);
        }
        if let Some(st) = body.status {
            u.status.store(st as u8, Ordering::Relaxed);
        }
        if let Some(delta) = body.add_tokens {
            u.token_balance.fetch_add(delta, Ordering::Relaxed);
        }
        if let Some(m) = body.bill_multiplier {
            u.set_bill_multiplier(m);
        }
        let rpm_in = body.rpm_limit.filter(|v| *v >= 0);
        let tpm_in = body.tpm_limit.filter(|v| *v >= 0);
        if rpm_in.is_some() || tpm_in.is_some() {
            let rpm = rpm_in.map(|v| v as u32).unwrap_or_else(|| u.rpm_limit.load(Ordering::Relaxed));
            let tpm = tpm_in.map(|v| v as u32).unwrap_or_else(|| u.tpm_limit.load(Ordering::Relaxed));
            u.set_limits(rpm, tpm);
        }
        let bd_in = body.budget_daily_tokens.filter(|v| *v >= 0);
        let bm_in = body.budget_monthly_tokens.filter(|v| *v >= 0);
        if bd_in.is_some() || bm_in.is_some() {
            let d = bd_in.unwrap_or_else(|| u.budget_daily.load(Ordering::Relaxed));
            let m = bm_in.unwrap_or_else(|| u.budget_monthly.load(Ordering::Relaxed));
            u.set_budgets(d, m);
        }
    }

    if let Some(gid) = body.group_id {
        let g = if gid > 0 { Some(gid) } else { None };
        storage::set_user_group(&state.db, id, g)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if let Some(u) = state.user(&id) {
            u.group_id.store(gid.max(0), Ordering::Relaxed);
        }
    }

    // 资料字段(用户名/邮箱/手机/密码,提供了才改)。
    if body.password.as_deref().map(|p| !p.is_empty() && p.len() < 8).unwrap_or(false) {
        return Err(ApiError::BadRequest("密码至少 8 位".into()));
    }
    let pwhash = body.password.as_deref().filter(|p| !p.is_empty()).map(storage::hash_password);
    if body.username.is_some()
        || body.email.is_some()
        || body.phone.is_some()
        || body.display_name.is_some()
        || pwhash.is_some()
    {
        storage::update_user_fields(
            &state.db,
            id,
            body.username.as_deref().map(|s| s.trim()),
            body.email.as_deref(),
            body.phone.as_deref(),
            pwhash.as_deref(),
            body.display_name.as_deref(),
        )
        .await
        .map_err(|_| ApiError::BadRequest("用户名或手机号已被占用".into()))?;
    }
    // 管理员手动指定密码 = 用户已知新密码,标记已改密(初始密码存档随之清空)。
    if pwhash.is_some() {
        storage::mark_password_changed(&state.db, id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/users/:id —— 删除用户(连同其 Key)。
pub async fn delete_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let hashes = storage::delete_user(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    for h in hashes {
        state.keys.remove(&h);
    }
    state.users.remove(&id);
    Ok(Json(json!({ "ok": true })))
}

// ---- 用户组(限额模板) ----

/// GET /admin/user-groups
pub async fn list_user_groups(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let cfg = state.config();
    let items = storage::list_user_groups(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": items,
        "defaults": {
            "concurrency_limit": cfg.defaults.concurrency_limit,
            "rpm_limit": cfg.defaults.rpm_limit,
            "tpm_limit": cfg.defaults.tpm_limit,
        }
    })))
}

#[derive(Deserialize)]
pub struct UserGroupBody {
    pub name: String,
    /// 全部可空:NULL=继承全局默认,0=显式不限。
    pub max_concurrency: Option<i64>,
    pub rpm_limit: Option<i64>,
    pub tpm_limit: Option<i64>,
    pub budget_daily_tokens: Option<i64>,
    pub budget_monthly_tokens: Option<i64>,
    /// 绑定的有序模型组 id 列表(下标即优先级,0=最高);None=不改动绑定。
    /// 非空绑定后,组内用户请求按两级寻址:先按此优先级选组,再在组内按该组负载策略分流。
    pub model_group_ids: Option<Vec<i64>>,
    /// 默认套餐 id(注册/入组自动发放);None=不改动。
    pub default_plan_id: Option<Option<String>>,
    /// 绑定的套餐 id 集合(该组用户可充值范围);None=不改动。
    pub plan_ids: Option<Vec<String>>,
}

/// 校验绑定的模型组 id 全部存在;通过则写库并重建内存路由图。
async fn apply_model_group_bindings(state: &AppState, user_group_id: i64, ids: &[i64]) -> Result<(), ApiError> {
    for gid in ids {
        if !state.routing.load().groups.contains_key(gid) {
            return Err(ApiError::BadRequest(format!("模型组不存在: {gid}")));
        }
    }
    storage::set_user_group_model_groups(&state.db, user_group_id, ids)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(state).await
}

/// 校验套餐存在;否则 400。
async fn plan_exists_or_err(state: &AppState, plan_id: &str) -> Result<(), ApiError> {
    let ok = storage::plan_exists(&state.db, plan_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !ok {
        return Err(ApiError::BadRequest(format!("套餐不存在: {plan_id}")));
    }
    Ok(())
}

// ---------- 套餐管理 ----------
#[derive(Deserialize)]
pub struct PlanBody {
    pub name: String,
    /// 套餐含 token 量(周期重置套餐 = 每周期额度)。
    pub token_quota: i64,
    /// 有效期(天)。
    pub validity_days: i64,
    /// 售价(分),付费功能预留。
    #[serde(default)]
    pub price_cents: i64,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// 额度重置周期:none | daily | weekly | monthly(默认 none = 一次性额度)。
    #[serde(default)]
    pub reset_period: String,
    /// 同一用户可获取该套餐的次数上限(0 = 不限;仅约束购买/充值类发放)。
    #[serde(default)]
    pub purchase_limit: i64,
    /// 购买后切换到的用户组(NULL = 不变)。
    #[serde(default)]
    pub upgrade_user_group_id: Option<i64>,
    /// 到期降级到的用户组(NULL = 不变)。
    #[serde(default)]
    pub downgrade_user_group_id: Option<i64>,
}

/// GET /admin/api/plans
pub async fn list_plans(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let plans = storage::list_plans(&state.db).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": plans })))
}

/// POST /admin/api/plans
pub async fn create_plan(State(state): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<PlanBody>) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("套餐名称不能为空".into()));
    }
    if body.token_quota <= 0 || body.validity_days <= 0 {
        return Err(ApiError::BadRequest("token 额度与有效期必须大于 0".into()));
    }
    let rp = body.reset_period.trim();
    let reset_period = if rp.is_empty() { "none" } else { rp };
    if !["none", "daily", "weekly", "monthly"].contains(&reset_period) {
        return Err(ApiError::BadRequest("重置周期仅支持 none / daily / weekly / monthly".into()));
    }
    if body.purchase_limit < 0 {
        return Err(ApiError::BadRequest("购买上限不能为负(0 = 不限)".into()));
    }
    let plan = storage::create_plan(&state.db, name, body.token_quota, body.validity_days, body.price_cents, body.description.trim(), reset_period, body.purchase_limit, body.upgrade_user_group_id.filter(|g| *g > 0), body.downgrade_user_group_id.filter(|g| *g > 0))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(plan))
}

/// PATCH /admin/api/plans/:id
pub async fn update_plan(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PlanBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("套餐名称不能为空".into()));
    }
    let rp = body.reset_period.trim();
    let reset_period = if rp.is_empty() { "none" } else { rp };
    if !["none", "daily", "weekly", "monthly"].contains(&reset_period) {
        return Err(ApiError::BadRequest("重置周期仅支持 none / daily / weekly / monthly".into()));
    }
    let ok = storage::update_plan(&state.db, &id, name, body.token_quota, body.validity_days, body.price_cents, body.description.trim(), body.enabled.unwrap_or(true), reset_period, body.purchase_limit, body.upgrade_user_group_id.filter(|g| *g > 0), body.downgrade_user_group_id.filter(|g| *g > 0))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !ok {
        return Err(ApiError::NotFound(format!("套餐不存在: {id}")));
    }
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/api/plans/:id —— 已发放的余量桶保留,存量用户不受影响。
pub async fn delete_plan(State(state): State<Arc<AppState>>, headers: HeaderMap, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::delete_plan(&state.db, &id).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

/// GET /admin/api/users/:id/plan-quota —— 用户当前套餐余量桶。
pub async fn list_user_plan_quota(State(state): State<Arc<AppState>>, headers: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let quotas = storage::list_user_plan_quota(&state.db, id).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": quotas })))
}

#[derive(Deserialize)]
pub struct GrantPlanBody {
    pub plan_id: String,
}

/// POST /admin/api/users/:id/plan-quota —— 给用户充值指定套餐(写入余量桶并同步内存)。
pub async fn grant_user_plan(State(state): State<Arc<AppState>>, headers: HeaderMap, Path(id): Path<Uuid>, Json(body): Json<GrantPlanBody>) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    plan_exists_or_err(&state, &body.plan_id).await?;
    let bucket = storage::grant_plan_quota(&state.db, id, &body.plan_id, "recharge", false)
        .await
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    // 同步内存:新桶追加(保持到期升序);套餐配置升级分组时一并切内存用户组。
    if let Some(u) = state.users.get(&id) {
        let mut buckets = u.buckets();
        buckets.push(crate::state::PlanBucket {
            id: bucket["id"].as_str().unwrap_or_default().to_string(),
            plan_id: body.plan_id.clone(),
            plan_name: bucket["plan_name"].as_str().unwrap_or_default().to_string(),
            remaining_tokens: bucket["remaining_tokens"].as_i64().unwrap_or(0),
            expires_at: bucket["expires_at"].as_i64().unwrap_or(0),
            plan_quota: bucket["plan_quota"].as_i64().unwrap_or(0),
            next_reset_at: bucket["next_reset_at"].as_i64().unwrap_or(0),
            period_secs: bucket["period_secs"].as_i64().unwrap_or(0),
            dirty: false,
        });
        buckets.sort_by_key(|b| b.expires_at);
        if let Some(gid) = bucket["upgraded_group_id"].as_i64() {
            u.user_group_id.store(gid, std::sync::atomic::Ordering::Relaxed);
        }
    }
    Ok(Json(bucket))
}

/// DELETE /admin/api/users/:id/plan-quota/:bucket —— 回收一个余量桶(库+内存)。
pub async fn revoke_user_plan_bucket(State(state): State<Arc<AppState>>, headers: HeaderMap, Path((id, bucket)): Path<(Uuid, String)>) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    sqlx::query("DELETE FROM user_plan_quota WHERE id = ? AND user_id = ?")
        .bind(&bucket)
        .bind(id.to_string())
        .execute(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if let Some(u) = state.users.get(&id) {
        u.buckets().retain(|b| b.id != bucket);
    }
    Ok(Json(json!({ "ok": true })))
}

/// POST /admin/user-groups
pub async fn create_user_group(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<UserGroupBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("用户组名称不能为空".into()));
    }
    let id = storage::create_user_group(
        &state.db,
        name,
        body.max_concurrency,
        body.rpm_limit,
        body.tpm_limit,
        body.budget_daily_tokens,
        body.budget_monthly_tokens,
    )
    .await
    .map_err(|_| ApiError::BadRequest("用户组名称已存在".into()))?;
    if let Some(ids) = &body.model_group_ids {
        apply_model_group_bindings(&state, id, ids).await?;
    }
    if let Some(pid) = &body.default_plan_id {
        if let Some(p) = pid {
            plan_exists_or_err(&state, p).await?;
        }
        storage::set_group_default_plan(&state.db, id, pid.as_deref())
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    if let Some(pids) = &body.plan_ids {
        for p in pids {
            plan_exists_or_err(&state, p).await?;
        }
        storage::set_user_group_plans(&state.db, id, pids)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    Ok(Json(json!({ "id": id })))
}

/// PATCH /admin/user-groups/:id
pub async fn update_user_group(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UserGroupBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("用户组名称不能为空".into()));
    }
    storage::update_user_group(
        &state.db,
        id,
        name,
        body.max_concurrency,
        body.rpm_limit,
        body.tpm_limit,
        body.budget_daily_tokens,
        body.budget_monthly_tokens,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    if let Some(ids) = &body.model_group_ids {
        apply_model_group_bindings(&state, id, ids).await?;
    }
    if let Some(pid) = &body.default_plan_id {
        if let Some(p) = pid {
            plan_exists_or_err(&state, p).await?;
        }
        storage::set_group_default_plan(&state.db, id, pid.as_deref())
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    if let Some(pids) = &body.plan_ids {
        for p in pids {
            plan_exists_or_err(&state, p).await?;
        }
        storage::set_user_group_plans(&state.db, id, pids)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    // 组限额变更 → 组内所有用户的内存限额按解析链重算。
    let members = current_group_members(&state, id).await?;
    recompute_members(&state, members, Some(id)).await?;
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/user-groups/:id
pub async fn delete_user_group(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    // 先取组员(删除后即解挂,查不到了)。
    let members = current_group_members(&state, id).await?;
    storage::delete_user_group(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 绑定已随组删除 → 重建路由图。
    rebuild_routing(&state).await?;
    // 组员已全部解挂 → 内存限额回落全局默认。
    recompute_members(&state, members, None).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn current_group_members(state: &Arc<AppState>, group_id: i64) -> Result<Vec<Uuid>, ApiError> {
    Ok(storage::list_user_group_members(&state.db, group_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .into_iter()
        .filter_map(|s| Uuid::parse_str(&s).ok())
        .collect())
}

/// 按「用户显式值 > 用户组值 > 全局默认」重算一批用户的内存限额。
/// group_id=None 表示用户已解挂(按无组重算)。
async fn recompute_members(
    state: &Arc<AppState>,
    members: Vec<Uuid>,
    group_id: Option<i64>,
) -> Result<(), ApiError> {
    let (dc, dr, dt) = {
        let cfg = state.config();
        (cfg.defaults.concurrency_limit, cfg.defaults.rpm_limit, cfg.defaults.tpm_limit)
    };
    let grp = match group_id {
        Some(g) => storage::get_user_group(&state.db, g)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?,
        None => None,
    };
    for uid in members {
        let Some(u) = state.user(&uid) else { continue };
        // 同步内存中的用户组归属(路由两级寻址第一级依赖它)。
        u.set_user_group(group_id.unwrap_or(0));
        let row = storage::get_user(&state.db, uid)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let Some(row) = row else { continue };
        let cl = row
            .concurrency_limit
            .or(grp.as_ref().and_then(|g| g.max_concurrency))
            .map(|v| v.max(0) as u32)
            .unwrap_or(dc);
        u.concurrency_limit.store(if cl == 0 { u32::MAX } else { cl }, Ordering::Relaxed);
        let rpm = row
            .rpm_limit
            .or(grp.as_ref().and_then(|g| g.rpm_limit))
            .map(|v| v.max(0) as u32)
            .unwrap_or(dr);
        let tpm = row
            .tpm_limit
            .or(grp.as_ref().and_then(|g| g.tpm_limit))
            .map(|v| v.max(0) as u32)
            .unwrap_or(dt);
        u.set_limits(rpm, tpm);
        u.set_budgets(
            row.budget_daily_tokens
                .or(grp.as_ref().and_then(|g| g.budget_daily))
                .unwrap_or(0)
                .max(0),
            row.budget_monthly_tokens
                .or(grp.as_ref().and_then(|g| g.budget_monthly))
                .unwrap_or(0)
                .max(0),
        );
    }
    Ok(())
}

/// POST /admin/users/:id/reset-password —— 管理员重置密码:生成 16 位新密码,
/// 置 password_changed=0(后台可再次查看),返回明文一次。
pub async fn reset_user_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let plain = storage::gen_default_password();
    let pwhash = storage::hash_password(&plain);
    storage::admin_reset_password(&state.db, id, &pwhash, &plain)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "initial_password": plain })))
}

/// GET /admin/users/:id/series?days= —— 该用户最近 N 天每日消耗(默认 30,7~90)。
pub async fn user_series(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<DaysQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let tz = state.config().defaults.tz_offset_hours;
    let days = q.days.unwrap_or(30).clamp(7, 90);
    let data = storage::user_daily_series(&state.db, id, days as i64, tz)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

/// GET /admin/users/:id/usage?page=&page_size=
pub async fn user_usage(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let (page, page_size, offset) = normalize_page(q.page, q.page_size);
    let (rows, total) = storage::usage_rows_page(&state.db, Some(id), page_size as i64, offset as i64, None, None, None, None)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": rows,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

/// GET /admin/usage?page=&page_size= —— 全局用量(支持 模型/状态/时间区间 多维筛选)。
#[derive(Deserialize)]
pub struct UsageQuery {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_size: Option<u32>,
    /// 精确模型名。
    #[serde(default)]
    pub model: Option<String>,
    /// true=仅成功(2xx/3xx),false=仅失败;缺省=全部。
    #[serde(default)]
    pub status: Option<bool>,
    /// Unix 秒区间(含边界)。
    #[serde(default)]
    pub start: Option<i64>,
    #[serde(default)]
    pub end: Option<i64>,
}

/// GET /admin/usage —— 全局用量明细。
pub async fn global_usage(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<UsageQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let (page, page_size, offset) = normalize_page(q.page, q.page_size);
    let (rows, total) = storage::usage_rows_page(
        &state.db,
        None,
        page_size as i64,
        offset as i64,
        q.model.as_deref(),
        q.status,
        q.start,
        q.end,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": rows,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

/// GET /admin/usage/breakdown —— 用量聚合:按供应商/用户/密钥三个维度的 top10(含费用)。
pub async fn usage_breakdown(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let data = storage::usage_breakdown(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(data))
}

// ---- 奖励任务(后台配置)----

/// GET /admin/reward-tasks —— 奖励任务列表(含未启用)。
pub async fn list_reward_tasks(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let data = storage::list_reward_tasks(&state.db, false)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

#[derive(Deserialize)]
pub struct RewardTaskBody {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub evidence_type: String, // screenshot | link | text | none
    #[serde(default)]
    pub variable: bool,
    #[serde(default)]
    pub reward_tokens: i64,
    #[serde(default)]
    pub reward_min: i64,
    #[serde(default)]
    pub reward_max: i64,
    #[serde(default)]
    pub link_url: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub sort: i64,
}

fn default_true() -> bool {
    true
}

/// 校验并规整任务字段。
fn validate_reward_task(b: &RewardTaskBody) -> Result<(), ApiError> {
    if b.title.trim().is_empty() {
        return Err(ApiError::BadRequest("标题不能为空".into()));
    }
    if !matches!(b.evidence_type.as_str(), "screenshot" | "link" | "text" | "none") {
        return Err(ApiError::BadRequest("evidence_type 必须为 screenshot|link|text|none".into()));
    }
    if b.variable {
        if b.reward_min < 0 || b.reward_max < b.reward_min {
            return Err(ApiError::BadRequest("区间额度需满足 0 <= 下限 <= 上限".into()));
        }
    } else if b.reward_tokens <= 0 {
        return Err(ApiError::BadRequest("固定额度需大于 0".into()));
    }
    Ok(())
}

fn opt_trim(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

/// POST /admin/reward-tasks —— 新建奖励任务。
pub async fn create_reward_task(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<RewardTaskBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    validate_reward_task(&body)?;
    let id = storage::create_reward_task(
        &state.db,
        body.title.trim(),
        opt_trim(&body.description),
        &body.evidence_type,
        body.variable,
        body.reward_tokens,
        body.reward_min,
        body.reward_max,
        opt_trim(&body.link_url),
        body.enabled,
        body.sort,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "id": id })))
}

/// PATCH /admin/reward-tasks/:id —— 更新奖励任务。
pub async fn update_reward_task(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<RewardTaskBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    validate_reward_task(&body)?;
    storage::update_reward_task(
        &state.db,
        id,
        body.title.trim(),
        opt_trim(&body.description),
        &body.evidence_type,
        body.variable,
        body.reward_tokens,
        body.reward_min,
        body.reward_max,
        opt_trim(&body.link_url),
        body.enabled,
        body.sort,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/reward-tasks/:id —— 删除奖励任务(不影响历史申领记录)。
pub async fn delete_reward_task(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::delete_reward_task(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

// ---- 奖励申领审核 ----

#[derive(Deserialize)]
pub struct RewardQuery {
    #[serde(default)]
    pub status: Option<String>, // pending | approved | rejected | all(默认全部)
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_size: Option<u32>,
}

/// GET /admin/rewards?status=&page=&page_size= —— 奖励申领列表(分页,保留 status 过滤)。
pub async fn list_rewards(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<RewardQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let status = match q.status.as_deref() {
        Some("pending") => Some(0),
        Some("approved") => Some(1),
        Some("rejected") => Some(2),
        _ => None,
    };
    let (page, page_size, offset) = normalize_page(q.page, q.page_size);
    let (data, total) = storage::list_reward_claims_page(&state.db, status, page_size as i64, offset as i64)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": data,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

#[derive(Deserialize)]
pub struct ReviewReward {
    pub approve: bool,
    #[serde(default)]
    pub note: Option<String>,
    /// 区间类任务通过时由管理员评定的入账额度(固定额度任务忽略此字段)。
    #[serde(default)]
    pub reward_tokens: Option<i64>,
}

/// POST /admin/rewards/:id/review —— 通过 / 驳回;通过则把奖励 token 入账(同步内存 + DB)。
pub async fn review_reward(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<ReviewReward>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;

    let claim = storage::get_reward_claim(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest("申领不存在".into()))?;
    if claim.status != 0 {
        return Err(ApiError::BadRequest("该申领已审核,不能重复操作".into()));
    }

    // 计算通过时入账/记录的额度:区间类任务由管理员在 [min,max] 内评定;固定类用申领时记录的额度。
    let (credit, store_tokens) = if body.approve {
        if claim.variable {
            let (lo, hi) = (claim.reward_min, claim.reward_max);
            let amt = body.reward_tokens.ok_or_else(|| ApiError::BadRequest("请填写入账额度".into()))?;
            if amt < lo || amt > hi {
                return Err(ApiError::BadRequest(format!("入账额度需在 {lo} ~ {hi} 之间")));
            }
            (amt, Some(amt))
        } else {
            (claim.reward_tokens, None)
        }
    } else {
        (0, None)
    };

    let new_status = if body.approve { 1 } else { 2 };
    let note = body.note.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let changed = storage::review_reward_claim(&state.db, id, new_status, note, store_tokens)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 并发下若已被他人审核,changed=0:不重复入账。
    if changed == 0 {
        return Err(ApiError::BadRequest("该申领已审核,不能重复操作".into()));
    }

    // 仅通过时入账。先写 DB,再同步内存余额。
    if body.approve {
        storage::add_tokens(&state.db, claim.user_id, credit)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if let Some(u) = state.user(&claim.user_id) {
            u.token_balance.fetch_add(credit, Ordering::Relaxed);
        }
    }
    Ok(Json(json!({ "ok": true, "approved": body.approve, "reward_tokens": credit })))
}

/// GET /admin/config —— 供应商与路由(供管理端展示)。
// ---- 上游供应商(Provider) ----

/// GET /admin/providers —— 列出上游供应商及模型数量(分页)。
pub async fn list_providers(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let page = q.get("page").and_then(|v| v.parse().ok());
    let page_size = q.get("page_size").and_then(|v| v.parse().ok());
    let (data, total) = storage::list_providers(&state.db, page, page_size, q.get("q").map(String::as_str))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let ps = page_size.unwrap_or(20);
    let pg = page.unwrap_or(1);
    let total_pages = if total == 0 { 1 } else { ((total as f64) / (ps as f64)).ceil() as u64 };
    Ok(Json(json!({
        "data": data,
        "page": pg,
        "page_size": ps,
        "total": total,
        "total_pages": total_pages,
    })))
}

/// GET /admin/providers/:name/models —— 列出指定供应商下的所有模型。
pub async fn list_provider_models(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let data = storage::list_models_by_provider(&state.db, &name)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

/// DELETE /admin/providers/:name —— 级联删除供应商及其所有模型和路由。
pub async fn delete_provider(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::delete_provider_cascade(&state.db, &name)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ProviderTestResultBody {
    /// 本供应商整批模型校验是否全部通过。
    pub ok: bool,
}

/// POST /admin/providers/:name/test-result —— 持久化最近一次批量校验结果,
/// 供列表「健康」徽标在无请求时展示(校验通过 = 健康)。
pub async fn save_provider_test_result(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<ProviderTestResultBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let hit = storage::set_provider_test_result(&state.db, &name, body.ok)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !hit {
        return Err(ApiError::NotFound(format!("供应商 {name} 不存在")));
    }
    Ok(Json(json!({ "ok": true })))
}

/// 并发字段三态:缺失=不改动 / null=继承全局 / 非负整数=设置上限(0=不限)。
fn deser_opt_concurrency<'de, D>(d: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<i64>::deserialize(d)?))
}

/// PUT /admin/providers/:name —— 更新供应商连接与并发配置。
#[derive(Deserialize)]
pub struct UpdateProvider {
    pub base_url: String,
    pub api_key: Option<String>,
    pub display_name: Option<String>,
    /// 自定义请求头(JSON 对象);None=不改,空/{}=清除,其余=覆盖。
    pub headers: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_concurrency")]
    pub max_concurrency: Option<Option<i64>>,
}

/// 校验供应商自定义请求头:None=None;空/{}=Some("")清除语义;合法 JSON 对象=Some(原文)。
fn validate_provider_headers(h: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(h) = h else { return Ok(None) };
    let t = h.trim();
    if t.is_empty() || t == "{}" {
        return Ok(Some(String::new()));
    }
    let parsed: serde_json::Value = serde_json::from_str(t)
        .map_err(|e| ApiError::BadRequest(format!("自定义请求头必须是合法 JSON 对象: {e}")))?;
    if !parsed.is_object() {
        return Err(ApiError::BadRequest(
            "自定义请求头必须是 JSON 对象,如 {\"x-opencode-session\":\"...\"}".into(),
        ));
    }
    Ok(Some(t.to_string()))
}

pub async fn update_provider(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<UpdateProvider>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.base_url.trim().is_empty() {
        return Err(ApiError::BadRequest("base_url required".into()));
    }
    if !valid_base_url(&body.base_url) {
        return Err(ApiError::BadRequest("base_url must be a valid http(s) URL".into()));
    }
    if body.max_concurrency.flatten().is_some_and(|v| v < 0) {
        return Err(ApiError::BadRequest("max_concurrency must be >= 0 or null".into()));
    }
    storage::update_provider(&state.db, &name, body.base_url.trim(), body.api_key.as_deref(), body.display_name.as_deref(), validate_provider_headers(body.headers.as_deref())?.as_deref(), body.max_concurrency)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /admin/providers/exists —— 按 base_url + api_key 查询供应商是否已存在及其已有模型名。
#[derive(Deserialize)]
pub struct ProviderExists {
    pub base_url: String,
    pub api_key: Option<String>,
}

pub async fn provider_exists(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ProviderExists>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let key = body.api_key.as_deref().filter(|k| !k.is_empty());
    let found = storage::find_provider_by_credentials(&state.db, body.base_url.trim(), key)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    match found {
        Some(name) => {
            let models = storage::list_model_names_by_provider(&state.db, &name)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            Ok(Json(json!({ "exists": true, "name": name, "models": models })))
        }
        None => Ok(Json(json!({ "exists": false }))),
    }
}

// ---- 模型(三方模型,自带上游连接)----

/// GET /admin/model-names —— 可用于对话示例的对外模型名（排除向量/语音/搜索/rerank 等）。
/// 管理端 API 文档的 curl / SDK 示例只会选这些名字，避免把 embedding 模型填进 chat 示例。
pub async fn list_model_names(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let routing = state.routing.load();
    let gids: Vec<i64> = routing.groups.keys().copied().collect();
    let mut names: Vec<String> = routing
        .model_cards_union(&gids)
        .into_iter()
        .filter(|c| {
            let tags = c.tags.join(" ").to_lowercase();
            !["语音", "搜索", "asr", "speech", "transcri", "tts", "search", "向量", "embedding", "rerank"]
                .iter()
                .any(|kw| tags.contains(kw))
        })
        .map(|c| c.name)
        .collect();
    names.sort();
    names.dedup();
    Ok(Json(json!({ "data": names })))
}

/// GET /admin/models
pub async fn list_models(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let data = storage::list_models(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

#[derive(Deserialize)]
pub struct AddModel {
    pub label: Option<String>,  // 备注/显示名
    pub kind: String,           // openai | anthropic
    pub base_url: String,
    pub api_key: Option<String>,
    /// 供应商自定义请求头(JSON 对象,仅创建新供应商时写入)
    pub headers: Option<String>,
    pub upstream_model: String, // 供应商上的真实模型名
    pub input_price: Option<f64>,  // 输入单价 $/1M tokens
    pub output_price: Option<f64>, // 输出单价 $/1M tokens
    pub display_name: Option<String>, // 供应商自定义显示名(新建时生效)
    /// 新建供应商时生效:NULL=继承全局,0=不限。
    pub max_concurrency: Option<i64>,
}

/// POST /admin/models —— 添加三方模型(自动建好它的上游连接)。
pub async fn add_model(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AddModel>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if !matches!(body.kind.as_str(), "openai" | "anthropic") {
        return Err(ApiError::BadRequest("kind must be openai|anthropic".into()));
    }
    if body.base_url.trim().is_empty() || body.upstream_model.trim().is_empty() {
        return Err(ApiError::BadRequest("base_url and upstream_model required".into()));
    }
    if !valid_base_url(&body.base_url) {
        return Err(ApiError::BadRequest("base_url must be a valid http(s) URL".into()));
    }
    if !price_ok(body.input_price) || !price_ok(body.output_price) {
        return Err(ApiError::BadRequest("prices must be finite and >= 0".into()));
    }
    if body.max_concurrency.is_some_and(|v| v < 0) {
        return Err(ApiError::BadRequest("max_concurrency must be >= 0 or null".into()));
    }
    // 按 base_url 复用已有 provider，不重复创建;新建时写入自定义显示名与请求头
    let (provider, _) = storage::find_or_create_provider_named(&state.db, &body.kind, &body.base_url, body.api_key.as_deref(), body.display_name.as_deref(), validate_provider_headers(body.headers.as_deref())?.as_deref(), body.max_concurrency)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let id = storage::add_model(&state.db, &provider, &body.upstream_model, body.label.as_deref(), body.input_price, body.output_price)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

#[derive(Deserialize)]
pub struct AddModelsBatch {
    pub kind: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub display_name: Option<String>, // 供应商自定义显示名(新建时生效)
    /// 供应商自定义请求头(JSON 对象,仅创建新供应商时写入)
    pub headers: Option<String>,
    /// 新建供应商时生效:NULL=继承全局,0=不限。
    pub max_concurrency: Option<i64>,
    pub models: Vec<AddModelBatchItem>,
}
#[derive(Deserialize)]
pub struct AddModelBatchItem {
    pub upstream_model: String,
    pub label: Option<String>,
    pub input_price: Option<f64>,  // 输入单价 $/1M tokens
    pub output_price: Option<f64>, // 输出单价 $/1M tokens
}

/// POST /admin/models/batch —— 批量添加同一供应商下的多个模型。
pub async fn add_models_batch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AddModelsBatch>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if !matches!(body.kind.as_str(), "openai" | "anthropic") {
        return Err(ApiError::BadRequest("kind must be openai|anthropic".into()));
    }
    // models 允许为空:先建供应商(空壳)再分批增量加模型,避免前端被迫塞一条占位模型。
    if body.base_url.trim().is_empty() {
        return Err(ApiError::BadRequest("base_url required".into()));
    }
    if !valid_base_url(&body.base_url) {
        return Err(ApiError::BadRequest("base_url must be a valid http(s) URL".into()));
    }
    if body.models.iter().any(|m| !price_ok(m.input_price) || !price_ok(m.output_price)) {
        return Err(ApiError::BadRequest("prices must be finite and >= 0".into()));
    }
    if body.max_concurrency.is_some_and(|v| v < 0) {
        return Err(ApiError::BadRequest("max_concurrency must be >= 0 or null".into()));
    }
    let (provider, provider_created) = storage::find_or_create_provider_named(&state.db, &body.kind, &body.base_url, body.api_key.as_deref(), body.display_name.as_deref(), validate_provider_headers(body.headers.as_deref())?.as_deref(), body.max_concurrency)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut added = 0usize;
    let mut skipped = 0usize;
    for m in &body.models {
        let (_, is_new) = storage::add_model_returning(&state.db, &provider, &m.upstream_model, m.label.as_deref(), m.input_price, m.output_price)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if is_new {
            added += 1;
        } else {
            skipped += 1;
        }
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "provider": provider, "provider_created": provider_created, "added": added, "skipped": skipped })))
}

/// POST /admin/providers/:name/models/batch —— 向指定供应商批量添加模型(仅加模型,不改动供应商本身)。
/// 用于编辑对话框的"获取模型列表→增量添加"。
#[derive(Deserialize)]
pub struct AddModelsToProviderReq {
    pub models: Vec<AddModelBatchItem>,
}

pub async fn add_models_to_provider_batch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<AddModelsToProviderReq>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.models.is_empty() {
        return Err(ApiError::BadRequest("at least one model required".into()));
    }
    if body.models.iter().any(|m| !price_ok(m.input_price) || !price_ok(m.output_price)) {
        return Err(ApiError::BadRequest("prices must be finite and >= 0".into()));
    }
    let exists = storage::provider_name_exists(&state.db, &name)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !exists {
        return Err(ApiError::BadRequest("provider not found".into()));
    }
    let mut added = 0usize;
    let mut skipped = 0usize;
    for m in &body.models {
        let (_, is_new) = storage::add_model_returning(&state.db, &name, &m.upstream_model, m.label.as_deref(), m.input_price, m.output_price)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if is_new { added += 1; } else { skipped += 1; }
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "added": added, "skipped": skipped })))
}

/// 向上游发最小 chat 请求探测连通性/密钥/模型名,返回 (成功, 延迟ms, 失败原因)。
/// 供单模型测试与供应商级一键测试共用。
async fn probe_upstream(
    http: &reqwest::Client,
    kind: ProviderKind,
    base_url: &str,
    api_key: Option<String>,
    upstream: &str,
    extra_headers: &[(String, String)],
) -> (bool, u64, Option<String>) {
    let key = api_key.filter(|k| !k.is_empty());
    let body = json!({ "model": upstream, "max_tokens": 1, "messages": [{ "role": "user", "content": "ping" }] });
    let started = std::time::Instant::now();
    let mut req = match kind {
        ProviderKind::Openai => {
            let mut rb = http.post(format!("{}/chat/completions", base_url.trim_end_matches('/')));
            if let Some(k) = &key { rb = rb.bearer_auth(k); }
            rb
        }
        ProviderKind::Anthropic => {
            let mut rb = http
                .post(format!("{}/messages", base_url.trim_end_matches('/')))
                .header("anthropic-version", "2023-06-01");
            if let Some(k) = &key { rb = rb.header("x-api-key", k); }
            rb
        }
    };
    // 供应商自定义请求头(如 x-opencode-session)。
    for (k, v) in extra_headers {
        req = req.header(k, v);
    }
    req = req.json(&body);

    let resp = req
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await;
    let latency = started.elapsed().as_millis() as u64;

    match resp {
        Ok(r) if r.status().is_success() => (true, latency, None),
        Ok(r) => {
            let code = r.status().as_u16();
            let body = r.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(200).collect();
            (false, latency, Some(format!("HTTP {code}: {snippet}")))
        }
        Err(e) => (false, latency, Some(e.to_string())),
    }
}

/// 按模型能力选择探测方式:向量走 embeddings;语音/搜索仅验证上游连通性,避免误报 chat 404。
async fn probe_model_capability(
    http: &reqwest::Client,
    kind: ProviderKind,
    base_url: &str,
    api_key: Option<String>,
    upstream: &str,
    extra_headers: &[(String, String)],
    tags: Option<&str>,
) -> (bool, u64, Option<String>, &'static str, bool) {
    let capability = format!("{} {}", tags.unwrap_or(""), upstream).to_ascii_lowercase();
    let is_embedding = capability.contains("向量") || capability.contains("embedding") || capability.contains("embed");
    let unsupported = !is_embedding && ["语音", "搜索", "tts", "asr", "whisper", "speech", "transcri", "search"]
        .iter().any(|k| capability.contains(k));
    if !is_embedding && !unsupported {
        let (ok, latency, err) = probe_upstream(http, kind, base_url, api_key, upstream, extra_headers).await;
        return (ok, latency, err, "chat", true);
    }
    let base = base_url.trim_end_matches('/');
    let key = api_key.filter(|k| !k.is_empty());
    let started = std::time::Instant::now();
    let mut req = if is_embedding && kind == ProviderKind::Openai {
        let mut rb = http.post(format!("{base}/embeddings"));
        if let Some(k) = &key { rb = rb.bearer_auth(k); }
        rb.json(&json!({ "model": upstream, "input": "ping" }))
    } else {
        let mut rb = http.get(format!("{base}/models"));
        if let Some(k) = &key {
            rb = if kind == ProviderKind::Anthropic { rb.header("x-api-key", k) } else { rb.bearer_auth(k) };
        }
        rb
    };
    for (k, v) in extra_headers { req = req.header(k, v); }
    let probe_kind = if is_embedding { "embeddings" } else { "connectivity" };
    let forward_supported = is_embedding;
    match req.timeout(std::time::Duration::from_secs(20)).send().await {
        Ok(r) if r.status().is_success() => {
            let note = if unsupported { Some("上游连接正常;该类型暂不经网关转发".to_string()) } else { None };
            (true, started.elapsed().as_millis() as u64, note, probe_kind, forward_supported)
        }
        Ok(r) => {
            let code = r.status().as_u16();
            let body = r.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(200).collect();
            (false, started.elapsed().as_millis() as u64, Some(format!("HTTP {code}: {snippet}")), probe_kind, forward_supported)
        }
        Err(e) => (false, started.elapsed().as_millis() as u64, Some(e.to_string()), probe_kind, forward_supported),
    }
}

/// POST /admin/models/:id/test —— 按模型能力校验连通性/密钥/模型名。
pub async fn test_model(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let (kind, base_url, api_key, upstream, extra_headers, tags) = {
        let routing = state.routing.load();
        let m = routing.models.get(&id).ok_or_else(|| ApiError::BadRequest("model not found".into()))?;
        let p = routing.providers.get(&m.provider).ok_or_else(|| ApiError::BadRequest("provider missing".into()))?;
        (p.kind, p.base_url.clone(), p.api_key.clone(), m.upstream_model.clone(), p.headers.clone(), m.tags.clone())
    };

    let (ok, latency, message, probe_kind, forward_supported) = probe_model_capability(
        &state.http, kind, &base_url, api_key, &upstream, &extra_headers, tags.as_deref(),
    ).await;
    Ok(Json(json!({
        "ok": ok,
        "latency_ms": latency,
        "error": if ok { Value::Null } else { json!(message) },
        "note": if ok { json!(message) } else { Value::Null },
        "probe_kind": probe_kind,
        "forward_supported": forward_supported,
    })))
}

#[derive(Deserialize)]
pub struct FetchModelListReq {
    pub kind: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub provider: Option<String>, // 编辑场景:未填 key 时回退用该供应商存储的 key
}

/// POST /admin/models/fetch-list —— 从上游拉取可用模型列表(OpenAI 兼容 /models 端点)。
pub async fn fetch_model_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<FetchModelListReq>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let base = body.base_url.trim().trim_end_matches('/');
    let url = format!("{}/models", base);
    // key 优先用请求携带的;未携带且指定了供应商时回退用存储的 key(编辑对话框免重输)。
    let mut key = body.api_key.clone().filter(|k| !k.is_empty());
    if key.is_none() {
        if let Some(pn) = body.provider.as_deref().filter(|s| !s.is_empty()) {
            key = storage::provider_api_key(&state.db, pn)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
    }
    let mut req = state.http.get(&url);
    if let Some(k) = key.as_deref() {
        if body.kind == "anthropic" {
            req = req.header("x-api-key", k);
        } else {
            req = req.bearer_auth(k);
        }
    }
    let resp = req.timeout(std::time::Duration::from_secs(15)).send().await;
    match resp {
        Ok(r) if r.status().is_success() => {
            let val: Value = r.json().await.unwrap_or_default();
            // 兼容 OpenAI 格式: { "data": [{ "id": "gpt-4o", ... }] }
            let models = val.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default();
            let names: Vec<String> = models.iter().filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(String::from)).collect();
            Ok(Json(json!({ "ok": true, "models": names })))
        }
        Ok(r) => {
            let code = r.status().as_u16();
            let text = r.text().await.unwrap_or_default();
            let snippet: String = text.chars().take(300).collect();
            Ok(Json(json!({ "ok": false, "error": format!("HTTP {code}: {snippet}") })))
        }
        Err(e) => Ok(Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

/// 价格字段三态:缺失=不改动 / null=清除定价 / 数字=设置单价($/1M tokens)。
fn deser_opt_f64<'de, D>(d: D) -> Result<Option<Option<f64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<f64>::deserialize(d)?))
}

/// 上下文长度三态:缺失=不改动 / null=清除 / 数字=设置(tokens)。
fn deser_opt_i64<'de, D>(d: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<i64>::deserialize(d)?))
}

/// 标签三态:缺失=不改动 / null=清除 / 字符串=设置(逗号分隔)。
fn deser_opt_string<'de, D>(d: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(d)?))
}

#[derive(Deserialize)]
pub struct UpdateModel {
    pub kind: String,
    pub base_url: String,
    pub api_key: Option<String>, // 留空=保持原密钥
    pub upstream_model: String,
    pub label: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_f64")]
    pub input_price: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deser_opt_f64")]
    pub output_price: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deser_opt_i64")]
    pub context_length: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    pub tags: Option<Option<String>>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    pub description: Option<Option<String>>,
}

/// PATCH /admin/models/:id —— 编辑模型。
pub async fn update_model(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateModel>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if !matches!(body.kind.as_str(), "openai" | "anthropic") {
        return Err(ApiError::BadRequest("kind must be openai|anthropic".into()));
    }
    if body.base_url.trim().is_empty() || body.upstream_model.trim().is_empty() {
        return Err(ApiError::BadRequest("base_url and upstream_model required".into()));
    }
    if !valid_base_url(&body.base_url) {
        return Err(ApiError::BadRequest("base_url must be a valid http(s) URL".into()));
    }
    if !price_ok(body.input_price.flatten()) || !price_ok(body.output_price.flatten()) {
        return Err(ApiError::BadRequest("prices must be finite and >= 0".into()));
    }
    if let Some(Some(v)) = body.context_length {
        if v < 0 {
            return Err(ApiError::BadRequest("context_length must be >= 0".into()));
        }
    }
    storage::update_model(&state.db, id, &body.kind, &body.base_url, body.api_key.as_deref(), &body.upstream_model, body.label.as_deref(), body.input_price, body.output_price, body.context_length, body.tags.as_ref().map(|o| o.as_deref()), body.description.as_ref().map(|o| o.as_deref()))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/models/:id
pub async fn delete_model(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::delete_model_cascade(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct BatchDeleteModels {
    pub ids: Vec<i64>,
}

/// POST /admin/models/batch-delete —— 批量删除模型(级联删除路由,被删空的供应商一并删除)。
pub async fn delete_models_batch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<BatchDeleteModels>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.ids.is_empty() {
        return Err(ApiError::BadRequest("ids required".into()));
    }
    let mut deleted = 0usize;
    for id in &body.ids {
        if storage::delete_model_cascade(&state.db, *id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
        {
            deleted += 1;
        }
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}

// ---- 模型组 ----

/// GET /admin/groups
pub async fn list_groups(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let data = storage::list_groups(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

#[derive(Deserialize)]
pub struct AddGroup {
    pub name: String,
    #[serde(default)]
    pub max_concurrency: i64,
}

/// POST /admin/groups
pub async fn add_group(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AddGroup>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.name.trim().is_empty() {
        return Err(ApiError::BadRequest("name required".into()));
    }
    if body.max_concurrency < 0 {
        return Err(ApiError::BadRequest("max_concurrency must be >= 0".into()));
    }
    let id = storage::add_group(&state.db, body.name.trim(), body.max_concurrency)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

/// POST /admin/groups/:id/activate —— 设为激活(默认)组,新用户注册默认绑定。
pub async fn activate_group(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::set_active_group(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct SetGroupStrategy {
    pub strategy: String,
}

#[derive(Deserialize)]
pub struct RenameGroup {
    pub name: String,
    /// None=保持原值;0=不限。
    pub max_concurrency: Option<i64>,
}

/// PATCH /admin/groups/:id —— 重命名模型组。
pub async fn rename_group(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<RenameGroup>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.name.trim().is_empty() {
        return Err(ApiError::BadRequest("name required".into()));
    }
    if body.max_concurrency.is_some_and(|v| v < 0) {
        return Err(ApiError::BadRequest("max_concurrency must be >= 0".into()));
    }
    let ok = storage::rename_group(&state.db, id, body.name.trim(), body.max_concurrency)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !ok {
        return Err(ApiError::BadRequest("组名已存在".into()));
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /admin/groups/:id/strategy —— 设置该组的负载策略。
pub async fn set_group_strategy(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<SetGroupStrategy>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let strategy = crate::routing::strategy_from_str(&body.strategy);
    storage::set_group_strategy(&state.db, id, strategy.as_str())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "strategy": strategy.as_str() })))
}

/// DELETE /admin/groups/:id
pub async fn delete_group(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    // 事务级联:删路由+时段规则,并解绑该组用户(group_id=0)。
    let unbound = storage::delete_group(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "unbound_users": unbound })))
}

// ---- 高峰/低谷时段规则 ----

/// GET /admin/groups/:id/time-rules
pub async fn list_time_rules(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let data = storage::list_time_rules(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

#[derive(Deserialize)]
pub struct TimeRuleBody {
    pub name: String,
    #[serde(default = "time_rule_default_weekdays")]
    pub weekdays: String,
    pub start_time: String,
    pub end_time: String,
    #[serde(default = "time_rule_default_one")]
    pub multiplier: f64,
    #[serde(default)]
    pub weight_map: Option<String>,
    #[serde(default = "time_rule_default_true")]
    pub active: bool,
}

fn time_rule_default_weekdays() -> String { "0-6".to_string() }
fn time_rule_default_one() -> f64 { 1.0 }
fn time_rule_default_true() -> bool { true }

/// POST /admin/groups/:id/time-rules
pub async fn add_time_rule(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<TimeRuleBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let input = storage::TimeRuleInput {
        group_id: id,
        name: body.name.trim().to_string(),
        weekdays: body.weekdays,
        start_time: body.start_time,
        end_time: body.end_time,
        multiplier: body.multiplier,
        weight_map: body.weight_map,
        active: body.active,
    };
    if input.name.is_empty() {
        return Err(ApiError::BadRequest("name required".into()));
    }
    let nid = storage::add_time_rule(&state.db, &input)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "id": nid })))
}

/// PUT /admin/groups/:id/time-rules/:rule_id
pub async fn update_time_rule(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, rule_id)): Path<(i64, i64)>,
    Json(body): Json<TimeRuleBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let input = storage::TimeRuleInput {
        group_id: id,
        name: body.name.trim().to_string(),
        weekdays: body.weekdays,
        start_time: body.start_time,
        end_time: body.end_time,
        multiplier: body.multiplier,
        weight_map: body.weight_map,
        active: body.active,
    };
    if input.name.is_empty() {
        return Err(ApiError::BadRequest("name required".into()));
    }
    storage::update_time_rule(&state.db, rule_id, &input)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/groups/:id/time-rules/:rule_id
pub async fn delete_time_rule(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((_id, rule_id)): Path<(i64, i64)>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::delete_time_rule(&state.db, rule_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

// ---- 组内路由(对外模型名 -> 模型)----

/// GET /admin/groups/:id/routes
pub async fn list_routes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let data = storage::list_routes(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

#[derive(Deserialize)]
pub struct AddRoute {
    pub public_name: String,
    pub model_id: i64,
    /// 优先级档位(数值越大越优先;缺省 0)。同档内才按组策略分流。
    #[serde(default)]
    pub priority: Option<i64>,
    pub weight: Option<i64>,
    pub multiplier: Option<f64>,
    /// 路由级语义缓存 opt-in(缺省 false,与全局开关/确定性判定 AND)。
    #[serde(default)]
    pub cache: Option<bool>,
}

/// POST /admin/groups/:id/routes —— 对外模型名 -> 指定模型。
pub async fn add_route(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(group_id): Path<i64>,
    Json(body): Json<AddRoute>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.public_name.trim().is_empty() {
        return Err(ApiError::BadRequest("public_name required".into()));
    }
    if storage::route_exists(&state.db, group_id, body.public_name.trim(), body.model_id).await
        .map_err(|e| ApiError::Internal(e.to_string()))? {
        return Err(ApiError::BadRequest(format!("路由已存在:{}(模型 #{})，请勿重复添加", body.public_name.trim(), body.model_id)));
    }
    let id = storage::add_route(
        &state.db,
        group_id,
        body.public_name.trim(),
        body.model_id,
        body.priority.unwrap_or(0).max(0),
        body.weight.unwrap_or(100),
        body.multiplier.unwrap_or(1.0),
        body.cache.unwrap_or(false),
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

#[derive(Deserialize)]
pub struct AddRoutesBatch {
    pub routes: Vec<AddRoute>,
    /// 批量默认语义缓存开关(单条 route 的 cache 优先)。
    #[serde(default)]
    pub cache: Option<bool>,
}

/// POST /admin/groups/:id/routes/batch —— 批量添加路由。
pub async fn add_routes_batch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(group_id): Path<i64>,
    Json(body): Json<AddRoutesBatch>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    // 先整体防重校验(库内已有 + 批内互重),全部通过后再逐条插入,避免部分成功的中间态。
    let mut seen: Vec<(String, i64)> = Vec::new();
    for r in &body.routes {
        let pn = r.public_name.trim();
        if pn.is_empty() { continue; }
        if seen.contains(&(pn.to_string(), r.model_id))
            || storage::route_exists(&state.db, group_id, pn, r.model_id).await
                .map_err(|e| ApiError::Internal(e.to_string()))? {
            return Err(ApiError::BadRequest(format!("路由已存在:{pn}(模型 #{})，请勿重复添加", r.model_id)));
        }
        seen.push((pn.to_string(), r.model_id));
    }
    let mut ids = Vec::new();
    for r in &body.routes {
        if r.public_name.trim().is_empty() { continue; }
        let id = storage::add_route(&state.db, group_id, r.public_name.trim(), r.model_id, r.priority.unwrap_or(0).max(0), r.weight.unwrap_or(100), r.multiplier.unwrap_or(1.0), r.cache.or(body.cache).unwrap_or(false))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        ids.push(id);
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "ids": ids })))
}

/// PATCH /admin/routes/:id 请求体:全字段可选,缺省=不改动(真部分更新,防止全量提交覆盖未带字段)。
#[derive(Deserialize)]
pub struct PatchRoute {
    #[serde(default)]
    pub public_name: Option<String>,
    #[serde(default)]
    pub model_id: Option<i64>,
    /// 优先级档位(缺省=不改动)。
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub weight: Option<i64>,
    #[serde(default)]
    pub multiplier: Option<f64>,
    /// 路由级语义缓存 opt-in(缺省=不改动)。
    #[serde(default)]
    pub cache: Option<bool>,
}

/// PATCH /admin/routes/:id —— 编辑组内路由(真部分更新:缺省字段不改动;前端全量提交天然兼容)。
pub async fn update_route(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<PatchRoute>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let public_name = body.public_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if body.public_name.is_some() && public_name.is_none() {
        return Err(ApiError::BadRequest("public_name cannot be empty".into()));
    }
    if let Some(p) = body.priority {
        if p < 0 {
            return Err(ApiError::BadRequest("priority must be >= 0".into()));
        }
    }
    if let Some(w) = body.weight {
        if w < 0 {
            return Err(ApiError::BadRequest("weight must be >= 0".into()));
        }
    }
    if let Some(m) = body.multiplier {
        if !m.is_finite() || m < 0.0 {
            return Err(ApiError::BadRequest("multiplier must be a finite number >= 0".into()));
        }
    }
    if body.public_name.is_none() && body.model_id.is_none() && body.priority.is_none() && body.weight.is_none() && body.multiplier.is_none() && body.cache.is_none() {
        return Err(ApiError::BadRequest("at least one field required".into()));
    }
    storage::patch_route(&state.db, id, public_name, body.model_id, body.priority, body.weight, body.multiplier, body.cache)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/routes/:id
pub async fn delete_route(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::delete_route(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct BatchRoutesBody {
    pub ids: Vec<i64>,
    #[serde(default)]
    pub weight: Option<i64>,
    #[serde(default)]
    pub multiplier: Option<f64>,
}

/// POST /admin/routes/batch-delete —— 批量删除组内路由。
pub async fn batch_delete_routes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<BatchRoutesBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    for id in &body.ids {
        storage::delete_route(&state.db, *id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "deleted": body.ids.len() })))
}

/// POST /admin/routes/batch-update —— 批量改权重/倍率(至少给一个字段)。
pub async fn batch_update_routes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<BatchRoutesBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.weight.is_none() && body.multiplier.is_none() {
        return Err(ApiError::BadRequest("weight or multiplier required".into()));
    }
    for id in &body.ids {
        storage::update_route_fields(&state.db, *id, body.weight, body.multiplier)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "updated": body.ids.len() })))
}

// ---- 模型组导入/导出 ----

/// 组装单组导出 payload:组配置 + 路由(附 kind/base_url/upstream_model 三元组) + 时段规则,绝不含 api_key。
async fn group_export_payload(state: &AppState, group: &Value) -> Result<Value, ApiError> {
    let id = group.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
    let routes = storage::list_routes_export(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rules = storage::list_time_rules(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(json!({
        "name": group.get("name").cloned().unwrap_or(json!("")),
        "strategy": group.get("strategy").cloned().unwrap_or(json!("weighted_random")),
        "routes": routes,
        "time_rules": rules.iter().map(|r| json!({
            "name": r.get("name"), "weekdays": r.get("weekdays"),
            "start_time": r.get("start_time"), "end_time": r.get("end_time"),
            "multiplier": r.get("multiplier"), "weight_map": r.get("weight_map"),
            "active": r.get("active"),
        })).collect::<Vec<_>>(),
    }))
}

/// GET /admin/groups/export —— 全量导出所有模型组。
pub async fn groups_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let groups = storage::list_groups(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut out = Vec::with_capacity(groups.len());
    for g in &groups {
        out.push(group_export_payload(&state, g).await?);
    }
    Ok(Json(json!({ "version": 1, "exported_at": storage::now_iso(), "groups": out })))
}

/// GET /admin/groups/:id/export —— 单组导出。
pub async fn group_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let groups = storage::list_groups(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let g = groups
        .iter()
        .find(|g| g.get("id").and_then(|v| v.as_i64()) == Some(id))
        .ok_or_else(|| ApiError::BadRequest(format!("group {id} not found")))?;
    let payload = group_export_payload(&state, g).await?;
    Ok(Json(json!({ "version": 1, "exported_at": storage::now_iso(), "groups": [payload] })))
}

#[derive(Deserialize)]
pub struct ImportRoute {
    pub public_name: String,
    pub kind: String,
    pub base_url: String,
    pub upstream_model: String,
    /// 优先级档位(缺省 0,兼容旧导出 JSON)。
    #[serde(default)]
    pub priority: i64,
    #[serde(default = "import_default_weight")]
    pub weight: i64,
    #[serde(default = "import_default_multiplier")]
    pub multiplier: f64,
    /// 路由级语义缓存 opt-in(缺省 false,兼容旧导出 JSON)。
    #[serde(default)]
    pub cache: Option<bool>,
}

fn import_default_weight() -> i64 { 100 }
fn import_default_multiplier() -> f64 { 1.0 }

#[derive(Deserialize)]
pub struct ImportGroupBody {
    pub name: String,
    #[serde(default)]
    pub strategy: Option<String>,
    #[serde(default)]
    pub routes: Vec<ImportRoute>,
    #[serde(default)]
    pub time_rules: Vec<TimeRuleBody>,
}

#[derive(Deserialize)]
pub struct ImportBody {
    #[serde(default)]
    pub groups: Vec<ImportGroupBody>,
}

struct ResolvedGroup {
    name: String,
    strategy: String,
    routes: Vec<(String, i64, i64, i64, f64, bool)>,
    rules: Vec<storage::TimeRuleInput>,
    missing: Vec<Value>,
    action: &'static str,
    existing_routes: usize,
}

/// preview/import 共用:把 (kind, base_url, upstream_model) 解析为本库 model_id;
/// 找不到模型的路由跳过并记入 missing(不阻断整组导入),空组名直接报错。
async fn resolve_import(state: &AppState, body: &ImportBody) -> Result<Vec<ResolvedGroup>, ApiError> {
    let mut out = Vec::new();
    for g in &body.groups {
        let name = g.name.trim().to_string();
        if name.is_empty() {
            return Err(ApiError::BadRequest("group name required".into()));
        }
        let strategy = crate::routing::strategy_from_str(
            g.strategy.as_deref().unwrap_or("weighted_random"),
        )
        .as_str()
        .to_string();
        let mut routes = Vec::new();
        let mut missing = Vec::new();
        for r in &g.routes {
            let pn = r.public_name.trim().to_string();
            if pn.is_empty() { continue; }
            let model_id = storage::find_model_by_target(&state.db, &r.kind, &r.base_url, &r.upstream_model)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            match model_id {
                Some(mid) => routes.push((pn, mid, r.priority.max(0), r.weight, r.multiplier, r.cache.unwrap_or(false))),
                None => missing.push(json!({
                    "public_name": pn, "kind": r.kind,
                    "base_url": r.base_url, "upstream_model": r.upstream_model,
                })),
            }
        }
        let rules = g.time_rules.iter().map(|t| storage::TimeRuleInput {
            group_id: 0,
            name: t.name.clone(),
            weekdays: t.weekdays.clone(),
            start_time: t.start_time.clone(),
            end_time: t.end_time.clone(),
            multiplier: t.multiplier,
            weight_map: t.weight_map.clone(),
            active: t.active,
        }).collect();
        let existing_id = storage::find_group_by_name(&state.db, &name)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let (action, existing_routes) = match existing_id {
            Some(gid) => {
                let n = storage::list_routes(&state.db, gid)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?
                    .len();
                ("overwrite", n)
            }
            None => ("create", 0),
        };
        out.push(ResolvedGroup {
            name, strategy, routes, rules, missing, action, existing_routes,
        });
    }
    Ok(out)
}

/// POST /admin/groups/import/preview —— 干跑:返回每组动作(新建/覆盖)、缺失模型与汇总,不落库。
pub async fn preview_import(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ImportBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let resolved = resolve_import(&state, &body).await?;
    let (mut creates, mut overwrites, mut routes_n, mut rules_n, mut skipped) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut data = Vec::with_capacity(resolved.len());
    for g in &resolved {
        creates += (g.action == "create") as usize;
        overwrites += (g.action == "overwrite") as usize;
        routes_n += g.routes.len();
        rules_n += g.rules.len();
        skipped += g.missing.len();
        data.push(json!({
            "name": g.name, "action": g.action, "existing_routes": g.existing_routes,
            "routes": g.routes.len(), "time_rules": g.rules.len(), "missing_models": g.missing,
        }));
    }
    Ok(Json(json!({
        "data": data,
        "summary": {
            "groups": resolved.len(), "create": creates, "overwrite": overwrites,
            "routes": routes_n, "time_rules": rules_n, "skipped_routes": skipped,
        },
    })))
}

/// POST /admin/groups/import —— 执行导入(按组名 upsert,同名整组覆盖)。
pub async fn groups_import(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ImportBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let resolved = resolve_import(&state, &body).await?;
    let mut imported = Vec::with_capacity(resolved.len());
    for g in &resolved {
        let (id, overwritten) = storage::import_group(&state.db, &g.name, &g.strategy, &g.routes, &g.rules)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        imported.push(json!({
            "id": id, "name": g.name,
            "action": if overwritten { "overwrite" } else { "create" },
            "routes": g.routes.len(), "time_rules": g.rules.len(), "skipped_routes": g.missing.len(),
        }));
    }
    rebuild_routing(&state).await?;
    Ok(Json(json!({ "ok": true, "imported": imported })))
}

// ---- 系统配置:failover ----

/// GET /admin/settings/fallback -- 回显 failover 配置(DB 优先,否则配置文件值)。
pub async fn get_fallback_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::FALLBACK_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cfg = state.config();
    let fallback_enabled = kv
        .get(crate::settings::K_FB_ENABLED)
        .and_then(|v| v.parse::<bool>().ok())
        .unwrap_or(cfg.defaults.fallback_enabled);
    let max_retries = kv
        .get(crate::settings::K_FB_MAX_RETRIES)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(cfg.defaults.max_retries);
    Ok(Json(json!({
        "fallback_enabled": fallback_enabled,
        "max_retries": max_retries,
    })))
}

#[derive(Deserialize)]
pub struct FallbackSettingsBody {
    /// failover 总开关:关闭后仅尝试首个候选。
    pub fallback_enabled: bool,
    /// 最多尝试的候选数(含首个;0 = 不限)。
    #[serde(default)]
    pub max_retries: u32,
}

/// 校验 max_retries 合理范围(防误填超大值打挂上游)。
fn validate_fallback(b: &FallbackSettingsBody) -> Result<(), ApiError> {
    if b.max_retries > 100 {
        return Err(ApiError::BadRequest("max_retries 不能超过 100".into()));
    }
    Ok(())
}

/// POST /admin/settings/fallback -- 保存 failover 配置,刷新内存 Config。
pub async fn save_fallback_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<FallbackSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    validate_fallback(&body)?;

    let items: Vec<(String, String)> = vec![
        (crate::settings::K_FB_ENABLED.to_string(), body.fallback_enabled.to_string()),
        (crate::settings::K_FB_MAX_RETRIES.to_string(), body.max_retries.to_string()),
    ];
    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // 重建内存 Config:从 DB 重读 fallback.* 覆盖当前快照,store() 刷新。
    let kv = storage::load_settings(&state.db, crate::settings::FALLBACK_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_fallback_settings(&mut new_cfg, &kv);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

// ---- 系统配置:上游熔断 ----

/// GET /admin/settings/breaker -- 回显熔断配置(DB 优先,否则配置文件值)。
pub async fn get_breaker_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::BREAKER_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let d = &state.config().defaults;
    let fails = kv
        .get(crate::settings::K_BR_FAILS)
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|n| (1..=50).contains(n))
        .unwrap_or(d.breaker_fail_threshold);
    let window = kv
        .get(crate::settings::K_BR_WINDOW)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| (1..=3600).contains(n))
        .unwrap_or(d.breaker_open_window_secs);
    let probe = kv
        .get(crate::settings::K_BR_PROBE)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| (1..=3600).contains(n))
        .unwrap_or(d.breaker_probe_window_secs);
    Ok(Json(json!({
        "fail_threshold": fails,
        "open_window_secs": window,
        "probe_window_secs": probe,
    })))
}

#[derive(Deserialize)]
pub struct BreakerSettingsBody {
    /// 连续 N 次 Unavailable 级失败后熔断(1-50)。
    pub fail_threshold: u8,
    /// 熔断窗时长(秒,1-3600):窗内跳过该上游,窗后半开探活。
    pub open_window_secs: u64,
    /// 半开探活在飞超时(秒,1-3600)。
    pub probe_window_secs: u64,
}

/// POST /admin/settings/breaker -- 保存熔断配置,刷新内存 Config(下一次请求即生效)。
pub async fn save_breaker_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<BreakerSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if !(1..=50).contains(&body.fail_threshold) {
        return Err(ApiError::BadRequest("熔断阈值须在 1-50 之间".into()));
    }
    for (v, name) in [
        (body.open_window_secs, "熔断窗时长"),
        (body.probe_window_secs, "探活超时"),
    ] {
        if !(1..=3600).contains(&v) {
            return Err(ApiError::BadRequest(format!("{}须在 1-3600 秒之间", name)));
        }
    }
    let items: Vec<(String, String)> = vec![
        (crate::settings::K_BR_FAILS.to_string(), body.fail_threshold.to_string()),
        (crate::settings::K_BR_WINDOW.to_string(), body.open_window_secs.to_string()),
        (crate::settings::K_BR_PROBE.to_string(), body.probe_window_secs.to_string()),
    ];
    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let kv = storage::load_settings(&state.db, crate::settings::BREAKER_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_breaker_settings(&mut new_cfg, &kv);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

// ---- 系统配置:语义缓存 ----

/// GET /admin/settings/cache -- 回显语义缓存配置(DB 优先,否则配置文件值)。
pub async fn get_cache_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::CACHE_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cfg = state.config();
    let cs = &cfg.cache_semantic;
    let enabled = kv
        .get(crate::settings::K_CACHE_ENABLED)
        .and_then(|v| v.parse::<bool>().ok())
        .unwrap_or(cs.enabled);
    let ttl_secs = kv
        .get(crate::settings::K_CACHE_TTL)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(cs.ttl_secs);
    let similarity_threshold = kv
        .get(crate::settings::K_CACHE_THRESHOLD)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(cs.similarity_threshold);
    let multi_turn_max = kv
        .get(crate::settings::K_CACHE_MULTI_TURN)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(cs.multi_turn_max);
    let billing_ratio = kv
        .get(crate::settings::K_CACHE_BILLING)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(cs.billing_ratio);
    Ok(Json(json!({
        "enabled": enabled,
        "ttl_secs": ttl_secs,
        "similarity_threshold": similarity_threshold,
        "multi_turn_max": multi_turn_max,
        "billing_ratio": billing_ratio,
    })))
}

#[derive(Deserialize)]
pub struct CacheSettingsBody {
    /// 缓存总开关:关闭后不命中也不写入。
    pub enabled: bool,
    /// 条目 TTL(秒)。
    pub ttl_secs: u64,
    /// 语义相似度阈值(L2 embedding 预留,L1 仅存储与展示)。
    pub similarity_threshold: f64,
    /// 消息条数超过该值的多轮对话跳过缓存。
    pub multi_turn_max: usize,
    /// 命中计费折扣率(0.0=命中不扣费,1.0=照常计费)。
    pub billing_ratio: f64,
}

/// 校验缓存配置合理范围。
fn validate_cache(b: &CacheSettingsBody) -> Result<(), ApiError> {
    if b.ttl_secs == 0 || b.ttl_secs > 604_800 {
        return Err(ApiError::BadRequest("TTL 需在 1~604800 秒(7 天)之间".into()));
    }
    if !(0.5..=0.95).contains(&b.similarity_threshold) {
        return Err(ApiError::BadRequest("相似度阈值需在 0.5~0.95 之间".into()));
    }
    if b.multi_turn_max == 0 || b.multi_turn_max > 100 {
        return Err(ApiError::BadRequest("多轮阈值需在 1~100 之间".into()));
    }
    if !(0.0..=1.0).contains(&b.billing_ratio) {
        return Err(ApiError::BadRequest("命中计费折扣率需在 0.0~1.0 之间".into()));
    }
    Ok(())
}

/// POST /admin/settings/cache -- 保存语义缓存配置,刷新内存 Config。
pub async fn save_cache_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<CacheSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    validate_cache(&body)?;

    let items: Vec<(String, String)> = vec![
        (crate::settings::K_CACHE_ENABLED.to_string(), body.enabled.to_string()),
        (crate::settings::K_CACHE_TTL.to_string(), body.ttl_secs.to_string()),
        (crate::settings::K_CACHE_THRESHOLD.to_string(), body.similarity_threshold.to_string()),
        (crate::settings::K_CACHE_MULTI_TURN.to_string(), body.multi_turn_max.to_string()),
        (crate::settings::K_CACHE_BILLING.to_string(), body.billing_ratio.to_string()),
    ];
    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // 重建内存 Config:从 DB 重读 cache.* 覆盖当前快照,store() 刷新。
    let kv = storage::load_settings(&state.db, crate::settings::CACHE_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_cache_settings(&mut new_cfg, &kv);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

// ---- 系统配置:日志 ----

/// GET /admin/settings/logging -- 回显日志配置(DB 优先,否则配置文件值)。
pub async fn get_logging_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::LOG_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cfg = state.config();
    let lc = &cfg.logging;
    let body_preview_max_bytes = kv
        .get(crate::settings::K_LOG_PREVIEW)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(lc.body_preview_max_bytes);
    let retention_days = kv
        .get(crate::settings::K_LOG_RETENTION)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(lc.retention_days);
    let store = kv
        .get(crate::settings::K_LOG_STORE)
        .cloned()
        .unwrap_or_else(|| lc.store.clone());
    let elasticsearch_url = kv
        .get(crate::settings::K_LOG_ES_URL)
        .cloned()
        .unwrap_or_else(|| lc.elasticsearch_url.clone());
    let elasticsearch_index_prefix = kv
        .get(crate::settings::K_LOG_ES_INDEX_PREFIX)
        .cloned()
        .unwrap_or_else(|| lc.elasticsearch_index_prefix.clone());
    let elasticsearch_username = kv
        .get(crate::settings::K_LOG_ES_USERNAME)
        .cloned()
        .unwrap_or_else(|| lc.elasticsearch_username.clone());
    let has_password = crate::settings::has_logging_es_password(&kv)
        || !lc.elasticsearch_password.is_empty();
    Ok(Json(json!({
        "body_preview_max_bytes": body_preview_max_bytes,
        "retention_days": retention_days,
        "store": store,
        "elasticsearch_url": elasticsearch_url,
        "elasticsearch_index_prefix": elasticsearch_index_prefix,
        "elasticsearch_username": elasticsearch_username,
        "has_password": has_password,
    })))
}

#[derive(Deserialize)]
pub struct TestEsBody {
    #[serde(default)]
    pub elasticsearch_url: Option<String>,
    #[serde(default)]
    pub elasticsearch_index_prefix: Option<String>,
    #[serde(default)]
    pub elasticsearch_username: Option<String>,
    /// 明文密码;缺省 = 使用已存密码。
    #[serde(default)]
    pub elasticsearch_password: Option<String>,
}

/// POST /admin/settings/logging/test-es -- 测试 Elasticsearch 连通性。
/// 缺省字段回退「DB 已存 > 内存 Config」的当前生效配置;密码仅用于本次请求,不回传。
pub async fn test_es_connection(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TestEsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::LOG_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cfg = state.config();
    let lc = &cfg.logging;
    let pick = |body_v: &Option<String>, key: &str, fallback: &str| -> String {
        body_v
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| kv.get(key).cloned())
            .unwrap_or_else(|| fallback.to_string())
    };
    let url = pick(&body.elasticsearch_url, crate::settings::K_LOG_ES_URL, &lc.elasticsearch_url);
    if url.trim().is_empty() {
        return Err(ApiError::BadRequest("未填写 Elasticsearch 连接地址".into()));
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(ApiError::BadRequest(
            "Elasticsearch 地址需以 http:// 或 https:// 开头".into(),
        ));
    }
    let prefix = pick(
        &body.elasticsearch_index_prefix,
        crate::settings::K_LOG_ES_INDEX_PREFIX,
        &lc.elasticsearch_index_prefix,
    );
    let prefix = if prefix.trim().is_empty() {
        "relay-logs".to_string()
    } else {
        prefix
    };
    let username = pick(
        &body.elasticsearch_username,
        crate::settings::K_LOG_ES_USERNAME,
        &lc.elasticsearch_username,
    );
    let password = match body.elasticsearch_password.as_deref() {
        Some(pw) if !pw.is_empty() => pw.to_string(),
        _ => {
            let secret = cfg.auth.jwt_secret.clone();
            let stored = kv
                .get(crate::settings::K_LOG_ES_PASSWORD_ENC)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            if let Some(enc) = stored {
                crate::settings::decrypt(&secret, enc)
                    .map_err(|e| ApiError::Internal(format!("读取已存密码失败: {e}")))?
            } else {
                lc.elasticsearch_password.clone()
            }
        }
    };

    let started = std::time::Instant::now();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut req = client.get(format!("{}/_cluster/health", url.trim_end_matches('/')));
    if !username.is_empty() {
        req = req.basic_auth(&username, Some(&password));
    }
    let _latency_ms = started.elapsed().as_millis() as u64;
    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            let latency_ms = started.elapsed().as_millis() as u64;
            if status.is_success() {
                let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                Ok(Json(json!({
                    "ok": true,
                    "latency_ms": latency_ms,
                    "cluster_name": v["cluster_name"].as_str().unwrap_or(""),
                    "health": v["status"].as_str().unwrap_or(""),
                    "index_prefix": prefix,
                })))
            } else {
                let short: String = text.chars().take(200).collect();
                Ok(Json(json!({
                    "ok": false,
                    "latency_ms": latency_ms,
                    "error": format!("HTTP {status}: {short}"),
                })))
            }
        }
        Err(e) => {
            let latency_ms = started.elapsed().as_millis() as u64;
            Ok(Json(json!({ "ok": false, "latency_ms": latency_ms, "error": e.to_string() })))
        }
    }
}

#[derive(Deserialize)]
pub struct LoggingSettingsBody {
    /// 请求/响应体预览采集上限(字节);0=不采集。
    pub body_preview_max_bytes: usize,
    /// 日志保留天数;0=永久保留。
    pub retention_days: u32,
    /// 存储后端:"sqlite" | "elasticsearch"(切换后需重启生效)。
    #[serde(default)]
    pub store: Option<String>,
    #[serde(default)]
    pub elasticsearch_url: Option<String>,
    #[serde(default)]
    pub elasticsearch_index_prefix: Option<String>,
    #[serde(default)]
    pub elasticsearch_username: Option<String>,
    /// 明文密码;None=不改,Some("")=清除。
    #[serde(default)]
    pub elasticsearch_password: Option<String>,
}

/// 校验日志配置合理范围。
fn validate_logging(b: &LoggingSettingsBody) -> Result<(), ApiError> {
    if b.body_preview_max_bytes > 1_048_576 {
        return Err(ApiError::BadRequest("预览上限需在 0~1048576 字节(1MB)之间".into()));
    }
    if b.retention_days > 365 {
        return Err(ApiError::BadRequest("保留天数需在 0~365 之间(0=永久)".into()));
    }
    if let Some(s) = &b.store {
        let s = s.trim();
        if !s.is_empty() && s != "sqlite" && s != "elasticsearch" {
            return Err(ApiError::BadRequest("store 仅支持 sqlite | elasticsearch".into()));
        }
    }
    if let Some(u) = &b.elasticsearch_url {
        let u = u.trim();
        if !u.is_empty() && !u.starts_with("http://") && !u.starts_with("https://") {
            return Err(ApiError::BadRequest("Elasticsearch 地址需以 http:// 或 https:// 开头".into()));
        }
    }
    Ok(())
}

/// POST /admin/settings/logging -- 保存日志配置,刷新内存 Config。
/// 注意:store/ES 连接信息在启动时构建存储后端,保存后需重启服务才切换后端。
pub async fn save_logging_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<LoggingSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    validate_logging(&body)?;

    let mut items: Vec<(String, String)> = vec![
        (crate::settings::K_LOG_PREVIEW.to_string(), body.body_preview_max_bytes.to_string()),
        (crate::settings::K_LOG_RETENTION.to_string(), body.retention_days.to_string()),
    ];
    if let Some(s) = &body.store {
        let s = s.trim();
        if !s.is_empty() {
            items.push((crate::settings::K_LOG_STORE.to_string(), s.to_lowercase()));
        }
    }
    if let Some(v) = &body.elasticsearch_url {
        items.push((crate::settings::K_LOG_ES_URL.to_string(), v.trim().to_string()));
    }
    if let Some(v) = &body.elasticsearch_index_prefix {
        items.push((crate::settings::K_LOG_ES_INDEX_PREFIX.to_string(), v.trim().to_string()));
    }
    if let Some(v) = &body.elasticsearch_username {
        items.push((crate::settings::K_LOG_ES_USERNAME.to_string(), v.trim().to_string()));
    }
    if let Some(pw) = &body.elasticsearch_password {
        if pw.is_empty() {
            items.push((crate::settings::K_LOG_ES_PASSWORD_ENC.to_string(), String::new()));
        } else {
            let secret = state.config().auth.jwt_secret.clone();
            let enc = crate::settings::encrypt(&secret, pw)
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            items.push((crate::settings::K_LOG_ES_PASSWORD_ENC.to_string(), enc));
        }
    }
    // 对抗校验:按「本次提交 + 库中已有」合并出最终生效的 store/url,
    // store=elasticsearch 而连接地址为空会导致重启后日志后端构建失败,这里提前拦截。
    let existing = storage::load_settings(&state.db, crate::settings::LOG_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let pick = |key: &str| -> Option<String> {
        items
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| existing.get(key).cloned())
    };
    let final_store = pick(crate::settings::K_LOG_STORE)
        .unwrap_or_else(|| "sqlite".into());
    let final_url = pick(crate::settings::K_LOG_ES_URL).unwrap_or_default();
    if final_store == "elasticsearch" && final_url.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "切换到 Elasticsearch 需先填写连接地址".into(),
        ));
    }

    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // 重建内存 Config:从 DB 重读 logging.* 覆盖当前快照,store() 刷新。
    let kv = storage::load_settings(&state.db, crate::settings::LOG_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let secret = state.config().auth.jwt_secret.clone();
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_logging_settings(&mut new_cfg, &kv, &secret);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

// ---- 系统配置:全局默认限额 ----

/// GET /admin/settings/defaults -- 回显全局默认限额(用户/用户组未配置时生效)。
pub async fn get_defaults_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::DEFAULTS_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let d = &state.config().defaults;
    let concurrency_limit = kv
        .get(crate::settings::K_DEF_CONCURRENCY)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(d.concurrency_limit);
    let rpm_limit = kv
        .get(crate::settings::K_DEF_RPM)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(d.rpm_limit);
    let tpm_limit = kv
        .get(crate::settings::K_DEF_TPM)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(d.tpm_limit);
    Ok(Json(json!({
        "concurrency_limit": concurrency_limit,
        "rpm_limit": rpm_limit,
        "tpm_limit": tpm_limit,
    })))
}

#[derive(Deserialize)]
pub struct DefaultsSettingsBody {
    /// 默认并发上限(0 = 不限)。
    pub concurrency_limit: u32,
    /// 默认 RPM(0 = 不限)。
    pub rpm_limit: u32,
    /// 默认 TPM(0 = 不限)。
    pub tpm_limit: u32,
}

/// POST /admin/settings/defaults -- 保存全局默认限额,刷新内存 Config,
/// 并对所有限额继承全局默认的在线用户即时重算。
pub async fn save_defaults_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<DefaultsSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.concurrency_limit > 10_000 || body.rpm_limit > 1_000_000 || body.tpm_limit > 100_000_000 {
        return Err(ApiError::BadRequest("限额数值超出合理范围".into()));
    }

    let items: Vec<(String, String)> = vec![
        (crate::settings::K_DEF_CONCURRENCY.to_string(), body.concurrency_limit.to_string()),
        (crate::settings::K_DEF_RPM.to_string(), body.rpm_limit.to_string()),
        (crate::settings::K_DEF_TPM.to_string(), body.tpm_limit.to_string()),
    ];
    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // 重建内存 Config:从 DB 重读 defaults.* 覆盖当前快照,store() 刷新。
    let kv = storage::load_settings(&state.db, crate::settings::DEFAULTS_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_defaults_settings(&mut new_cfg, &kv);
    state.config.store(Arc::new(new_cfg));

    // 全量重算在线用户限额:显式值/用户组值优先,只有落到全局默认的才被本次修改影响。
    let uids: Vec<Uuid> = state.users.iter().map(|e| *e.key()).collect();
    for uid in uids {
        let gid = state.user(&uid).map(|u| u.user_group()).unwrap_or(0);
        let group_id = if gid == 0 { None } else { Some(gid) };
        let _ = recompute_members(&state, vec![uid], group_id).await;
    }
    Ok(Json(json!({ "ok": true })))
}

// ---- 系统配置:计费显示 ----

/// GET /admin/settings/billing -- 回显费用显示币种配置。
pub async fn get_billing_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::BILLING_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let d = &state.config().defaults;
    let currency = kv
        .get(crate::settings::K_BILLING_CURRENCY)
        .cloned()
        .unwrap_or_else(|| d.currency.clone());
    let cny_rate = kv
        .get(crate::settings::K_BILLING_CNY_RATE)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(d.cny_rate);
    Ok(Json(json!({ "currency": currency, "cny_rate": cny_rate })))
}

#[derive(Deserialize)]
pub struct BillingSettingsBody {
    /// "usd" | "cny"。
    pub currency: String,
    /// 美元→人民币展示汇率(cny 时生效,> 0)。
    pub cny_rate: f64,
}

/// POST /admin/settings/billing -- 保存币种配置,刷新内存 Config。
pub async fn save_billing_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<BillingSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let currency = body.currency.trim().to_lowercase();
    if currency != "usd" && currency != "cny" {
        return Err(ApiError::BadRequest("currency 仅支持 usd | cny".into()));
    }
    if !(body.cny_rate > 0.0 && body.cny_rate < 1000.0) {
        return Err(ApiError::BadRequest("汇率需在 0~1000 之间".into()));
    }

    let items: Vec<(String, String)> = vec![
        (crate::settings::K_BILLING_CURRENCY.to_string(), currency),
        (crate::settings::K_BILLING_CNY_RATE.to_string(), body.cny_rate.to_string()),
    ];
    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let kv = storage::load_settings(&state.db, crate::settings::BILLING_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_billing_settings(&mut new_cfg, &kv);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

/// GET /admin/cache/stats -- 缓存统计快照(命中率/节省 tokens/条数/趋势)。
pub async fn cache_stats(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    Ok(Json(state.semantic_cache.stats_snapshot()))
}

#[derive(Deserialize)]
pub struct CacheHitsQuery {
    pub limit: Option<u32>,
}

/// GET /admin/cache/hits?limit=50 -- 最近命中记录(新→旧)。
pub async fn cache_hits(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<CacheHitsQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200) as usize;
    let hits = state.semantic_cache.recent_hits(limit);
    Ok(Json(json!({ "hits": hits })))
}

/// POST /admin/cache/clear -- 清空缓存与统计(含 L2 向量表)。
pub async fn cache_clear(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    state.semantic_cache.clear();
    // L2 语义向量与缓存条目同生命周期,一并清理。
    if let Err(e) = crate::storage::clear_cache_vectors(&state.db).await {
        tracing::warn!("清理 L2 向量失败(不影响缓存清空): {e}");
    }
    Ok(Json(json!({ "ok": true })))
}

// ---- 系统配置:门户 ----

/// GET /admin/settings/portal -- 回显门户配置。
pub async fn get_portal_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::PORTAL_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rewards_enabled = kv
        .get(crate::settings::K_PORTAL_REWARDS_ENABLED)
        .map(|v| v == "true")
        .unwrap_or(false);
    let registration_enabled = kv
        .get(crate::settings::K_PORTAL_REGISTRATION_ENABLED)
        .map(|v| v == "true")
        .unwrap_or(false);
    // 手机号注册开关:缺省 false(还需总注册开关开启)。
    let phone_register_enabled = kv
        .get(crate::settings::K_PORTAL_PHONE_REGISTER)
        .map(|v| v == "true")
        .unwrap_or(false)
        && registration_enabled;
    // 门户 Key 审批开关:缺省 false。
    let key_approval_required = kv
        .get(crate::settings::K_PORTAL_KEY_APPROVAL)
        .map(|v| v == "true")
        .unwrap_or(false);
    Ok(Json(json!({
        "rewards_enabled": rewards_enabled,
        "registration_enabled": registration_enabled,
        "phone_register_enabled": phone_register_enabled,
        "key_approval_required": key_approval_required,
    })))
}

#[derive(Deserialize)]
pub struct PortalSettingsBody {
    pub rewards_enabled: bool,
    #[serde(default)]
    pub registration_enabled: bool,
    #[serde(default)]
    pub phone_register_enabled: bool,
    #[serde(default)]
    pub key_approval_required: bool,
}

// ---- 管理员专属 API Key ----

/// GET /admin/api/admin-keys
pub async fn list_admin_keys(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let items = storage::list_admin_keys(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": items })))
}

#[derive(Deserialize)]
pub struct AdminKeyBody {
    pub name: String,
}

/// POST /admin/api/admin-keys —— 创建管理密钥,明文仅此一次返回。
pub async fn create_admin_key(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AdminKeyBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("请填写密钥备注名".into()));
    }
    let count = storage::count_admin_keys(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if count as usize >= storage::ADMIN_KEY_CAP {
        return Err(ApiError::BadRequest(format!("管理密钥最多 {} 把,请先吊销不用的密钥", storage::ADMIN_KEY_CAP)));
    }
    let (id, plain, prefix) = storage::create_admin_key(&state.db, name)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "id": id, "key": plain, "key_prefix": prefix })))
}

/// DELETE /admin/api/admin-keys/:id —— 吊销,即时失效。
pub async fn revoke_admin_key(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    storage::revoke_admin_key(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /admin/settings/portal -- 保存门户配置。
pub async fn save_portal_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PortalSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.registration_enabled {
        let cfg = state.config();
        if !cfg.email.enabled() && !cfg.server.dev_mode {
            return Err(ApiError::BadRequest("开启公开注册前请先配置并测试 SMTP 邮箱服务".into()));
        }
    }
    if body.phone_register_enabled && !body.registration_enabled {
        return Err(ApiError::BadRequest("开启手机号注册前请先开启公开注册".into()));
    }
    storage::set_setting(&state.db, crate::settings::K_PORTAL_REWARDS_ENABLED, &body.rewards_enabled.to_string())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    storage::set_setting(&state.db, crate::settings::K_PORTAL_REGISTRATION_ENABLED, &body.registration_enabled.to_string())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    storage::set_setting(&state.db, crate::settings::K_PORTAL_PHONE_REGISTER, &body.phone_register_enabled.to_string())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    storage::set_setting(&state.db, crate::settings::K_PORTAL_KEY_APPROVAL, &body.key_approval_required.to_string())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

// ---- 分级密钥管控:门户用户 API Key 的范围配置/审批/吊销(仅管理员可操作) ----

/// GET /admin/api/keys 的查询参数(分页 + 状态/属主过滤)。
#[derive(Deserialize)]
pub struct KeysQuery {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_size: Option<u32>,
    /// 全部 | enabled(启用) | pending(待审批) | revoked(已吊销)。
    #[serde(default)]
    pub status: Option<String>,
    /// 属主用户名/手机号模糊搜索。
    #[serde(default)]
    pub kw: Option<String>,
}

/// GET /admin/api/keys —— 用户 Key 分页列表(明文/哈希不回显,仅返回脱敏形态)。
pub async fn list_all_keys(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<KeysQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let status = match q.status.as_deref() {
        Some("enabled") | Some("0") => Some(0i64),
        Some("pending") | Some("1") => Some(1),
        Some("revoked") | Some("2") => Some(2),
        _ => None,
    };
    let (page, page_size, offset) = normalize_page(q.page, q.page_size);
    let (items, total) = storage::list_all_keys_page(&state.db, status, q.kw.as_deref(), page_size as i64, offset as i64)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": items,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

#[derive(Deserialize)]
pub struct PatchKeyBody {
    /// 模型白名单;None=不改,Some(空数组)=不限,Some(列表)=仅允许列表内模型。
    pub allowed_models: Option<Vec<String>>,
    /// 审批动作;None=不改。
    pub approved: Option<bool>,
}

/// PATCH /admin/api/keys/:id —— 配置范围 / 审批(同步内存,生效即时)。
pub async fn patch_key(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PatchKeyBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if let Some(models) = &body.allowed_models {
        let trimmed: Vec<String> = models.iter().map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect();
        let hit = storage::set_key_scope(&state.db, &id, Some(&trimmed))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let Some((hash, status)) = hit else {
            return Err(ApiError::BadRequest("key not found".into()));
        };
        // 同步内存:已启用的 Key 原地更新范围;待审批的不在内存(等效失效)。
        if status == 0 {
            if let Some((kid, uid, allowed)) = storage::get_key_by_hash_for_memory(&state.db, &hash)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?
            {
                state.keys.insert(hash, KeyEntry { id: kid, user_id: uid, allowed_models: allowed });
            }
        } else {
            // 拿不到 hash 对应的启用态 → 从内存移除兜底(理论不可达)。
        }
    }
    if let Some(approved) = body.approved {
        let status: i64 = if approved { 0 } else { 1 };
        let hash = storage::set_key_status(&state.db, &id, status)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        match hash {
            Some(h) if status == 0 => {
                // 审批通过 → 热插入内存(范围按库内最新值)。
                if let Some((kid, uid, allowed)) = storage::get_key_by_hash_for_memory(&state.db, &h)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?
                {
                    state.keys.insert(h, KeyEntry { id: kid, user_id: uid, allowed_models: allowed });
                }
            }
            Some(h) => {
                // 撤销审批/设为待审 → 从内存移除,立即失效。
                state.keys.remove(&h);
            }
            None => return Err(ApiError::BadRequest("key not found".into())),
        }
    }
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /admin/api/keys/:id —— 管理员吊销用户 Key:硬删除(密钥行移除,即时且不可恢复)。
pub async fn revoke_key_admin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if let Some(h) = storage::delete_key_by_id(&state.db, &id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        state.keys.remove(&h);
    }
    Ok(Json(json!({ "ok": true })))
}

// ---- 系统配置:短信网关(手机号注册验证码通道) ----

/// GET /admin/settings/sms -- 回显短信网关配置(headers 不回显明文,仅返回 has_headers)。
pub async fn get_sms_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let gateway = crate::sms::load_gateway(&state.db).await;
    Ok(Json(json!({
        "gateway_url": gateway.url,
        "gateway_method": gateway.method,
        "gateway_body": gateway.body_template,
        "has_headers": !gateway.headers_json.trim().is_empty(),
        "dev": gateway.is_dev(),
    })))
}

#[derive(Deserialize)]
pub struct SmsSettingsBody {
    pub gateway_url: String,
    /// GET | POST,默认 POST。
    #[serde(default)]
    pub gateway_method: Option<String>,
    /// 请求头 JSON 字符串;缺省(未携带)= 保持已存值,空串或 {} = 清除自定义头。
    #[serde(default)]
    pub gateway_headers: Option<String>,
    pub gateway_body: String,
}

/// PUT /admin/settings/sms -- 保存短信网关配置(headers 加密入库)。
pub async fn save_sms_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SmsSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let url = body.gateway_url.trim().to_string();
    if !url.is_empty() && !valid_base_url(&url) {
        return Err(ApiError::BadRequest("网关地址必须是合法的 http(s) URL".into()));
    }
    let method = match body.gateway_method.as_deref().unwrap_or("POST").trim().to_uppercase().as_str() {
        "GET" => "GET".to_string(),
        _ => "POST".to_string(),
    };
    if !url.is_empty() && body.gateway_body.trim().is_empty() {
        return Err(ApiError::BadRequest("已配置网关时,请求体模板不能为空(需含 {phone} 与 {code} 占位符)".into()));
    }
    if !url.is_empty() && (!body.gateway_body.contains("{phone}") || !body.gateway_body.contains("{code}")) {
        return Err(ApiError::BadRequest("请求体模板必须包含 {phone} 与 {code} 占位符".into()));
    }
    storage::set_setting(&state.db, crate::settings::K_SMS_GATEWAY_URL, &url)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    storage::set_setting(&state.db, crate::settings::K_SMS_GATEWAY_METHOD, &method)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    storage::set_setting(&state.db, crate::settings::K_SMS_BODY_TEMPLATE, body.gateway_body.trim())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    match body.gateway_headers.as_deref().map(str::trim) {
        // 填 "{}" 或清空 = 清除自定义请求头(入库空串 = 无自定义头)。
        Some("") | Some("{}") => {
            storage::set_setting(&state.db, crate::settings::K_SMS_HEADERS_ENC, "")
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
        Some(h) => {
            // 合法性预检:必须是 JSON 对象,避免线上才报错。
            let parsed: Value = serde_json::from_str(h)
                .map_err(|_| ApiError::BadRequest("请求头必须是合法的 JSON 对象,如 {\"Authorization\":\"APPCODE xxx\"}(填 {} 清除)".into()))?;
            if !matches!(parsed, Value::Object(_)) {
                return Err(ApiError::BadRequest("请求头必须是合法的 JSON 对象,如 {\"Authorization\":\"APPCODE xxx\"}(填 {} 清除)".into()));
            }
            let secret = storage::field_secret();
            let enc = if secret.is_empty() {
                h.to_string() // 测试态降级明文
            } else {
                crate::settings::encrypt(&secret, h).map_err(|e| ApiError::Internal(e.to_string()))?
            };
            storage::set_setting(&state.db, crate::settings::K_SMS_HEADERS_ENC, &enc)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
        None => {
            // 未携带该字段 = 保持已存配置不变(前端仅在有改动时携带)。
        }
    }
    Ok(Json(json!({ "ok": true, "dev": url.is_empty() })))
}

#[derive(Deserialize)]
pub struct SmsTestBody {
    pub phone: String,
}

/// POST /admin/settings/sms/test -- 向指定手机号发一条测试短信(真实下发)。
pub async fn test_sms_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SmsTestBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let phone = body.phone.trim();
    if !(phone.len() == 11 && phone.starts_with('1') && phone.chars().skip(1).all(|c| c.is_ascii_digit())) {
        return Err(ApiError::BadRequest("请填写正确的 11 位手机号".into()));
    }
    let gateway = crate::sms::load_gateway(&state.db).await;
    let result = crate::sms::test_gateway(&state.http, &gateway, phone).await;
    match result {
        Ok(v) => Ok(Json(v)),
        Err(e) => Err(ApiError::BadRequest(e)),
    }
}

// ---- 系统配置:embedding(L2 语义缓存供应商) ----

/// GET /admin/settings/embedding -- 回显 embedding 配置(api_key 不回显,仅返回 has_key)。
pub async fn get_embedding_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::EMB_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cfg = state.config();
    let ec = &cfg.embedding;
    // DB 有则取 DB,否则取配置文件值(回显当前生效配置)。
    let enabled = kv
        .get(crate::settings::K_EMB_ENABLED)
        .and_then(|v| v.parse::<bool>().ok())
        .unwrap_or(ec.enabled);
    let base_url = kv
        .get(crate::settings::K_EMB_BASE_URL)
        .cloned()
        .unwrap_or_else(|| ec.base_url.clone());
    let model = kv
        .get(crate::settings::K_EMB_MODEL)
        .cloned()
        .unwrap_or_else(|| ec.model.clone());
    let has_key = crate::settings::has_embedding_key(&kv) || !ec.api_key.is_empty();
    Ok(Json(json!({
        "enabled": enabled,
        "base_url": base_url,
        "model": model,
        "has_key": has_key,
    })))
}

#[derive(Deserialize)]
pub struct EmbeddingSettingsBody {
    /// L2 语义层总开关。
    pub enabled: bool,
    /// OpenAI 兼容接口基础地址,如 https://api.openai.com/v1。
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    /// api_key;留空=保持不变。
    #[serde(default)]
    pub api_key: Option<String>,
}

/// 校验 embedding 配置:开启时 base_url 与 model 必填,base_url 需为 http(s)。
fn validate_embedding(b: &EmbeddingSettingsBody) -> Result<(), ApiError> {
    if b.enabled {
        if b.base_url.trim().is_empty() {
            return Err(ApiError::BadRequest("开启语义缓存需填写 base_url".into()));
        }
        if b.model.trim().is_empty() {
            return Err(ApiError::BadRequest("开启语义缓存需填写 embedding 模型名".into()));
        }
    }
    if !b.base_url.trim().is_empty()
        && !b.base_url.trim().starts_with("http://")
        && !b.base_url.trim().starts_with("https://")
    {
        return Err(ApiError::BadRequest("base_url 需以 http:// 或 https:// 开头".into()));
    }
    Ok(())
}

/// POST /admin/settings/embedding -- 保存 embedding 配置(api_key 加密入库),刷新内存 Config。
pub async fn save_embedding_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<EmbeddingSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    validate_embedding(&body)?;

    let secret = state.config().auth.jwt_secret.clone();
    let mut items: Vec<(String, String)> = vec![
        (crate::settings::K_EMB_ENABLED.to_string(), body.enabled.to_string()),
        (
            crate::settings::K_EMB_BASE_URL.to_string(),
            body.base_url.trim().trim_end_matches('/').to_string(),
        ),
        (crate::settings::K_EMB_MODEL.to_string(), body.model.trim().to_string()),
    ];
    // api_key 非空才写(加密);留空=保持原值。
    if let Some(k) = body.api_key.as_deref().filter(|s| !s.is_empty()) {
        let enc = crate::settings::encrypt(&secret, k)
            .map_err(|e| ApiError::Internal(format!("加密失败: {e}")))?;
        items.push((crate::settings::K_EMB_API_KEY_ENC.to_string(), enc));
    }

    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // 重建内存 Config:从 DB 重读 embedding.* 覆盖当前快照,store() 刷新。
    let kv = storage::load_settings(&state.db, crate::settings::EMB_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_embedding_settings(&mut new_cfg, &kv, &secret);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct TestEmbeddingBody {
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    /// api_key;留空时若库里有则用库里的(支持「不改 key 只测当前配置」)。
    #[serde(default)]
    pub api_key: Option<String>,
    /// 测试文本;默认用一句中文验证中文向量化。
    #[serde(default)]
    pub test_text: Option<String>,
}

/// POST /admin/settings/embedding/test -- 用表单配置调一次 embeddings 接口,不落库。
pub async fn test_embedding(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TestEmbeddingBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.base_url.trim().is_empty() {
        return Err(ApiError::BadRequest("base_url 不能为空".into()));
    }
    if body.model.trim().is_empty() {
        return Err(ApiError::BadRequest("model 不能为空".into()));
    }

    // api_key 留空时回退库里已存的(解密),便于「不改 key 只测连通」。
    let api_key = match body.api_key.as_deref().filter(|s| !s.is_empty()) {
        Some(k) => k.to_string(),
        None => {
            let kv = storage::load_settings(&state.db, crate::settings::EMB_PREFIX)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            let secret = state.config().auth.jwt_secret.clone();
            kv.get(crate::settings::K_EMB_API_KEY_ENC)
                .and_then(|enc| crate::settings::decrypt(&secret, enc).ok())
                .unwrap_or_default()
        }
    };

    let text = body
        .test_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("这是一条语义缓存连通性测试文本");
    let base_url = body.base_url.trim().trim_end_matches('/');
    match crate::embedding::embed(&state.http, base_url, &api_key, body.model.trim(), text).await {
        Ok(vec) => Ok(Json(json!({ "ok": true, "dim": vec.len() }))),
        Err(e) => Ok(Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

// ---- 系统配置:邮箱 ----

/// 语义化版本比较:latest 是否严格大于 current(仅比较数字段,忽略 v 前缀与后缀)。
fn version_newer(latest: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split('.')
            .map(|x| x.trim().parse().unwrap_or(0))
            .collect()
    };
    let (l, c) = (parse(latest), parse(current));
    for i in 0..3 {
        let li = l.get(i).copied().unwrap_or(0);
        let ci = c.get(i).copied().unwrap_or(0);
        if li != ci {
            return li > ci;
        }
    }
    false
}

/// GET /admin/version/check —— 检查更新:比对 GitHub 最新 Release 与当前版本。
/// 离线/网络受限时不报错,返回 has_update=false 并附说明。
pub async fn version_check(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let current = env!("CARGO_PKG_VERSION");
    let repo =
        std::env::var("RELAY_UPDATE_REPO").unwrap_or_else(|_| "stoneaigc/Relay".to_string());
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .user_agent("relay-upgrade-check")
        .build()
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let resp = client
        .get(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .send()
        .await;
    let Ok(resp) = resp else {
        return Ok(Json(json!({
            "current": current, "latest": Value::Null, "has_update": false,
            "error": "无法连接 GitHub(离线或网络受限),请手动检查 Releases 页面",
        })));
    };
    if !resp.status().is_success() {
        return Ok(Json(json!({
            "current": current, "latest": Value::Null, "has_update": false,
            "error": format!("GitHub 返回 {}", resp.status().as_u16()),
        })));
    }
    let j: Value = resp.json().await.unwrap_or(Value::Null);
    let tag = j["tag_name"].as_str().unwrap_or("").trim().to_string();
    let latest = tag.trim_start_matches('v').to_string();
    let release_url = j["html_url"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://github.com/{repo}/releases"));
    Ok(Json(json!({
        "current": current,
        "latest": if latest.is_empty() { Value::Null } else { json!(latest) },
        "has_update": !latest.is_empty() && version_newer(&latest, current),
        "release_url": release_url,
    })))
}

/// GET /admin/settings/email -- 回显邮箱配置(授权码不回显,仅返回 has_password)。
pub async fn get_email_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::EMAIL_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let cfg = state.config();
    // DB 有则取 DB,否则取配置文件值(回显当前生效配置)。
    let host = kv.get(crate::settings::K_HOST).cloned().unwrap_or(cfg.email.smtp_host.clone());
    let port = kv
        .get(crate::settings::K_PORT)
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(cfg.email.smtp_port);
    let username = kv.get(crate::settings::K_USER).cloned().unwrap_or(cfg.email.username.clone());
    let from = kv.get(crate::settings::K_FROM).cloned().unwrap_or(cfg.email.from.clone());
    let has_password = crate::settings::has_email_password(&kv);
    Ok(Json(json!({
        "smtp_host": host,
        "smtp_port": port,
        "username": username,
        "from": from,
        "has_password": has_password,
        "enabled": !host.is_empty(),
    })))
}

#[derive(Deserialize)]
pub struct EmailSettingsBody {
    pub smtp_host: String,
    pub smtp_port: u16,
    #[serde(default)]
    pub username: String,
    /// 授权码;留空=保持不变。
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub from: String,
}

/// 校验端口合法。
fn validate_email(b: &EmailSettingsBody) -> Result<(), ApiError> {
    if b.smtp_port == 0 {
        return Err(ApiError::BadRequest("smtp_port 不能为 0".into()));
    }
    // host 允许为空(=关闭 SMTP,走 dev 模式);非空时不额外校验格式。
    Ok(())
}

/// POST /admin/settings/email -- 保存邮箱配置(授权码加密入库),刷新内存 Config。
pub async fn save_email_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<EmailSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    validate_email(&body)?;

    let secret = state.config().auth.jwt_secret.clone();
    let mut items: Vec<(String, String)> = vec![
        (crate::settings::K_HOST.to_string(), body.smtp_host.clone()),
        (crate::settings::K_PORT.to_string(), body.smtp_port.to_string()),
        (crate::settings::K_USER.to_string(), body.username.clone()),
        (crate::settings::K_FROM.to_string(), body.from.clone()),
    ];
    // 密码非空才写(加密);留空=保持原值。
    if let Some(pw) = body.password.as_deref().filter(|s| !s.is_empty()) {
        let enc = crate::settings::encrypt(&secret, pw)
            .map_err(|e| ApiError::Internal(format!("加密失败: {e}")))?;
        items.push((crate::settings::K_PASS_ENC.to_string(), enc));
    }

    storage::set_settings(&state.db, &items)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    // 重建内存 Config:从 DB 重读 email.* 覆盖当前快照,store() 刷新。
    let kv = storage::load_settings(&state.db, crate::settings::EMAIL_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_email_settings(&mut new_cfg, &kv, &secret);
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({ "ok": true })))
}

/// GET /admin/settings/github-oauth -- GitHub OAuth App 配置(Client Secret 不回显)。
pub async fn get_github_oauth_settings(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let kv = storage::load_settings(&state.db, crate::settings::GITHUB_OAUTH_PREFIX).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    let cfg = state.config().github_oauth.clone();
    Ok(Json(json!({
        "enabled": cfg.enabled,
        "client_id": cfg.client_id,
        "redirect_uri": cfg.redirect_uri,
        "has_secret": crate::settings::has_github_client_secret(&kv) || !cfg.client_secret.is_empty(),
        "ready": cfg.ready(),
    })))
}

#[derive(Deserialize)]
pub struct GithubOAuthSettingsBody {
    pub enabled: bool,
    #[serde(default)]
    pub client_id: String,
    /// 留空 = 保持已有 Secret;填写则加密覆盖。
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub redirect_uri: String,
}

/// POST /admin/settings/github-oauth -- 保存并即时热更新 Config;Secret 加密入库且不返回。
pub async fn save_github_oauth_settings(State(state): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<GithubOAuthSettingsBody>) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let client_id = body.client_id.trim().to_string();
    let redirect_uri = body.redirect_uri.trim().to_string();
    let new_secret = body.client_secret.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if body.enabled {
        if client_id.is_empty() { return Err(ApiError::BadRequest("启用 GitHub 登录前请填写 Client ID".into())); }
        if new_secret.is_none() && state.config().github_oauth.client_secret.is_empty() { return Err(ApiError::BadRequest("启用 GitHub 登录前请填写 Client Secret".into())); }
        let u = url::Url::parse(&redirect_uri).map_err(|_| ApiError::BadRequest("回调地址不是合法 URL".into()))?;
        if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() || u.fragment().is_some() {
            return Err(ApiError::BadRequest("回调地址必须是 http/https URL 且不能带 # 片段".into()));
        }
    }
    let secret_key = state.config().auth.jwt_secret.clone();
    let mut items = vec![
        (crate::settings::K_GO_ENABLED.to_string(), body.enabled.to_string()),
        (crate::settings::K_GO_CLIENT_ID.to_string(), client_id),
        (crate::settings::K_GO_REDIRECT_URI.to_string(), redirect_uri),
    ];
    if let Some(s) = new_secret {
        let enc = crate::settings::encrypt(&secret_key, s).map_err(|e| ApiError::Internal(format!("加密失败: {e}")))?;
        items.push((crate::settings::K_GO_CLIENT_SECRET_ENC.to_string(), enc));
    }
    storage::set_settings(&state.db, &items).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    let kv = storage::load_settings(&state.db, crate::settings::GITHUB_OAUTH_PREFIX).await.map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut new_cfg = (**state.config()).clone();
    crate::settings::apply_github_oauth_settings(&mut new_cfg, &kv, &secret_key);
    let ready = new_cfg.github_oauth.ready();
    state.config.store(Arc::new(new_cfg));
    Ok(Json(json!({"ok": true, "ready": ready})))
}

#[derive(Deserialize)]
pub struct TestEmailBody {
    pub smtp_host: String,
    pub smtp_port: u16,
    #[serde(default)]
    pub username: String,
    /// 授权码;留空时若库里有则用库里的(支持「不改密码只测当前配置」)。
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub from: String,
    pub test_to: String,
}

/// POST /admin/settings/email/test -- 用表单配置发一封测试邮件,不落库。
pub async fn test_email_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TestEmailBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.test_to.trim().is_empty() || !body.test_to.contains('@') {
        return Err(ApiError::BadRequest("test_to 邮箱格式不正确".into()));
    }
    if body.smtp_host.trim().is_empty() {
        return Err(ApiError::BadRequest("smtp_host 不能为空".into()));
    }

    let secret = state.config().auth.jwt_secret.clone();
    let kv = storage::load_settings(&state.db, crate::settings::EMAIL_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let base = state.config().email.clone();
    let email_cfg = crate::settings::email_config_from_kv(
        &base,
        &kv,
        &secret,
        body.password.as_deref(),
    );
    // 表单字段覆盖(测试用请求体里的最新值,而非库里)。
    let email_cfg = EmailConfig {
        smtp_host: body.smtp_host.clone(),
        smtp_port: body.smtp_port,
        username: body.username.clone(),
        from: body.from.clone(),
        password: email_cfg.password,
    };

    let code: String = {
        use rand::Rng;
        format!("{:06}", rand::thread_rng().gen_range(0..1_000_000))
    };
    match crate::email::send_code(&email_cfg, body.test_to.trim(), &code).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(e) => Ok(Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

// ============================================================
// 供应商健康总览(模型页徽标数据源)
// ============================================================

#[derive(Deserialize)]
pub struct HealthQuery {
    #[serde(default)]
    pub range_secs: Option<u64>,
}

/// GET /admin/providers/health?range_secs=3600 —— 供应商健康状态(内存指标+熔断快照,重启后从零累积)。
pub async fn providers_health(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<HealthQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    Ok(Json(state.provider_health(q.range_secs).await))
}

// ============================================================
// 上游治理仪表盘(熔断器状态 + 并发槽占用)
// ============================================================

/// GET /admin/upstreams —— 上游运行时状态(熔断器 + 并发槽占用率)。
/// 熔断中的上游会排在最前,方便管理后台一眼看出故障点。
pub async fn list_upstreams(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    Ok(Json(state.list_upstream_status().await))
}

/// POST /admin/upstreams/reset —— 手动清除 **所有** 上游的熔断器状态。
/// 场景:人工修复了上游故障后,不想等 30s 自动恢复。
pub async fn reset_all_breakers(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let mut cleared = 0u64;
    // 遍历所有已有熔断器,清零
    let keys: Vec<crate::state::UpstreamKey> = state
        .upstream_breakers
        .iter()
        .map(|e| e.key().clone())
        .collect();
    for k in &keys {
        if let Some(br) = state.upstream_breakers.get(k) {
            br.value().lock().await.record_success();
            cleared += 1;
        }
    }
    Ok(Json(json!({ "ok": true, "cleared": cleared })))
}

/// POST /admin/upstreams/reset/:id —— 手动清除 **单个** 上游的熔断器状态。
/// `:id` = 「kind|base_url|key_fingerprint」三段竖线分隔,其中 key_fingerprint 可以为空。
/// 之所以不直接用索引,是因为管理后台可以直接用前端拿到的 items[i] 拼这个 id。
pub async fn reset_one_breaker(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    // id 格式: kind|base_url|fp  (fp 可以为空)
    let parts: Vec<&str> = id.splitn(3, '|').collect();
    let (Some(kind_s), Some(base_url), fp) = (parts.get(0), parts.get(1), parts.get(2)) else {
        return Err(ApiError::BadRequest("id 格式: kind|base_url|key_fingerprint".into()));
    };
    let kind = match kind_s.to_lowercase().as_str() {
        "openai" => ProviderKind::Openai,
        "anthropic" => ProviderKind::Anthropic,
        _ => return Err(ApiError::BadRequest(format!("未知 kind:{}", kind_s))),
    };
    let fp = fp.copied().unwrap_or("");
    let key = crate::state::UpstreamKey::from_fingerprint(kind, base_url.to_string(), fp);
    let matched = match state.upstream_breakers.get(&key) {
        Some(br) => {
            br.value().lock().await.record_success();
            true
        }
        None => false,
    };
    Ok(Json(json!({ "ok": true, "matched": matched })))
}

#[derive(Deserialize)]
pub struct AuditQuery {
    #[serde(default)]
    pub limit: Option<usize>,
}

/// GET /admin/api/audit/failures?limit=50 —— 最近的路由失败审计(ring buffer,倒序输出)。
/// 默认 50 条,最大 200 条(后端强制 clamp)。
pub async fn list_failure_audit(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    Ok(Json(state.list_failures(q.limit).await))
}

#[derive(Deserialize)]
pub struct RequestLogsQuery {
    /// 检索关键字(request_id / 模型名)。空 = 最近全部。
    #[serde(default)]
    pub q: Option<String>,
    /// 按用户 ID 精确过滤。空 = 全部用户。
    #[serde(default)]
    pub user: Option<String>,
    /// 按对外模型名精确过滤。空 = 全部模型。
    #[serde(default)]
    pub model: Option<String>,
    /// 状态筛选:true=只看失败,false=只看成功,缺省=全部。
    #[serde(default)]
    pub failed: Option<bool>,
    /// 精确状态码过滤,逗号分隔(如 "200,405,503");空 = 不过滤。
    #[serde(default)]
    pub status: Option<String>,
    /// 时间范围(小时):只看最近 N 小时,缺省=全部。
    #[serde(default)]
    pub hours: Option<u64>,
    /// 自定义时间窗起(unix 秒);与 hours 互斥,同时给时 hours 优先。
    #[serde(default)]
    pub from_ts: Option<i64>,
    /// 自定义时间窗止(unix 秒,含)。
    #[serde(default)]
    pub to_ts: Option<i64>,
    #[serde(default)]
    pub page: Option<u32>,
    /// 每页条数,默认 50,最大 200。
    #[serde(default)]
    pub page_size: Option<u32>,
}

/// GET /admin/api/request-logs?q=&page=&page_size= —— 最近请求链路日志(倒序,分页)。
/// 记录每次请求的候选顺序、权重、实际选中、failover 链与 tokens。
pub async fn list_request_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<RequestLogsQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let keyword = q.q.as_deref().unwrap_or("");
    let user = q.user.as_deref().unwrap_or("");
    let model = q.model.as_deref().unwrap_or("");
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * page_size;
    let statuses: Vec<i64> = q
        .status
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    let filter = crate::reqlog::LogFilter {
        q: keyword.to_string(),
        user: user.to_string(),
        model: model.to_string(),
        failed: q.failed,
        statuses,
        hours: q.hours,
        from_ts: q.from_ts,
        to_ts: q.to_ts,
    };
    let logs = state
        .request_log
        .recent(&filter, page_size, offset)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let total = state
        .request_log
        .count(&filter)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": logs,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

// ======================== 调用趋势聚合 ========================

#[derive(Deserialize)]
pub struct UsageTrendQuery {
    /// 时间范围(小时):24 = 近 24 小时、168 = 近 7 天、720 = 近 30 天。
    #[serde(default)]
    pub hours: Option<u64>,
    /// 自定义时间窗起(unix 秒);与 hours 同时给时 hours 优先。
    #[serde(default)]
    pub from_ts: Option<i64>,
    /// 自定义时间窗止(unix 秒,含);缺省 = 当前时刻。
    #[serde(default)]
    pub to_ts: Option<i64>,
    /// 分桶秒数覆盖;缺省自适应:窗口 ≤48h 按小时分桶,>48h 按天分桶。
    #[serde(default)]
    pub bucket_secs: Option<i64>,
    /// 本地时区偏移秒(如 UTC+8 = 28800),天级分桶按本地零点切。
    #[serde(default)]
    pub tz_offset_secs: Option<i64>,
}

/// GET /admin/api/usage/trend?hours=168 —— 调用趋势聚合(按时间分桶)。
/// 数据源为请求日志表(全量历史),区别于内存指标接口(仅 48h 滚动窗口)。
/// 返回连续补零后的完整序列,前端可直接喂给 ECharts。
pub async fn usage_trend(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<UsageTrendQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let now = crate::storage::now_secs();
    let (from_ts, to_ts) = if let Some(h) = q.hours {
        let h = h.max(1).min(366 * 24) as i64;
        (now - h * 3600, now)
    } else {
        let to = q.to_ts.unwrap_or(now).min(now);
        let from = q.from_ts.unwrap_or(to - 86400).min(to);
        (from, to)
    };
    let span = (to_ts - from_ts).max(60);
    let bucket_secs = q
        .bucket_secs
        .unwrap_or(if span <= 48 * 3600 { 3600 } else { 86400 })
        .clamp(300, 366 * 86400);
    let tz = q.tz_offset_secs.unwrap_or(0);
    let raw = state
        .request_log
        .trend(from_ts, to_ts, bucket_secs, tz)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 补零:从对齐后的起点逐桶铺满到终点,保证图表 x 轴连续。
    let mut by_ts: std::collections::HashMap<i64, crate::reqlog::TrendPoint> = raw
        .into_iter()
        .map(|p| (p.ts, p))
        .collect();
    let mut points = Vec::new();
    let start = crate::reqlog::align_bucket(from_ts, bucket_secs, tz);
    let mut t = start;
    while t <= to_ts {
        match by_ts.remove(&t) {
            Some(p) => points.push(p),
            None => points.push(crate::reqlog::TrendPoint {
                ts: t,
                requests: 0,
                success: 0,
                failed: 0,
                input_tokens: 0,
                output_tokens: 0,
            }),
        }
        t += bucket_secs;
    }
    Ok(Json(json!({
        "from_ts": from_ts,
        "to_ts": to_ts,
        "bucket_secs": bucket_secs,
        "tz_offset_secs": tz,
        "points": points,
    })))
}

// ======================== 支付对接(预留扩展点) ========================

#[derive(Deserialize)]
pub struct PaymentOrderBody {
    pub user_id: String,
    /// 充值到套餐时为 Some(plan_id);充主余额时 None。
    #[serde(default)]
    pub plan_id: Option<String>,
    /// 购买的 token 数。
    #[serde(default)]
    pub tokens: i64,
    /// 应付金额(分)。
    pub amount_cents: i64,
    #[serde(default)]
    pub remark: String,
}

/// POST /admin/api/payments/orders —— 创建充值支付单(预留扩展点)。
/// 当前未接入真实渠道:统一回 501 语义的明确错误;接入后由 PaymentProvider
/// 返回订单号与拉起支付凭据,套餐/余额到账逻辑在渠道回调确认后执行。
pub async fn create_payment_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<PaymentOrderBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    if body.user_id.trim().is_empty() {
        return Err(ApiError::BadRequest("user_id 不能为空".into()));
    }
    if body.amount_cents <= 0 {
        return Err(ApiError::BadRequest("amount_cents 必须为正数(单位:分)".into()));
    }
    let cfg = state.config.load().payment.clone();
    let p = crate::payment::provider(&cfg);
    if !cfg.enabled || crate::payment::normalize_provider(&cfg.provider) == "none" {
        return Err(ApiError::NotImplemented("支付渠道未启用".into()));
    }
    let plan_id = body.plan_id.clone();

    // ---- 顺序很关键:先生成单号、先落库,最后才调渠道 ----
    // 渠道一旦建好购买入口就无法撤销,而回调只认这个号。旧顺序(先调渠道、拿到号再落库)
    // 在"落库失败"时会留下"用户已付款、本地查不到订单"的盲区,只能人工翻日志补单;
    // 官方参考实现同样是 first persist, then call the provider。
    let order_id = crate::payment::new_order_id();
    let row = storage::PaymentOrderRow {
        id: order_id.clone(),
        provider: p.name().to_string(),
        user_id: body.user_id.trim().to_string(),
        plan_id: plan_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        tokens: body.tokens,
        amount_cents: body.amount_cents,
        status: "pending".to_string(),
        trade_no: None,
        created_at: storage::now_secs(),
        paid_at: None,
    };
    storage::create_payment_order(&state.db, &row)
        .await
        .map_err(|e| ApiError::Internal(format!("支付订单落库失败: {e}")))?;

    let mut order = match p
        .create_order(crate::payment::PaymentOrderRequest {
            order_id: order_id.clone(),
            user_id: body.user_id.trim().to_string(),
            plan_id: body.plan_id,
            tokens: body.tokens,
            amount_cents: body.amount_cents,
            remark: body.remark,
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            // 渠道没建成:把占位记录收成终态。否则它会一直 pending,被
            // latest_pending_payment_order 当成"待发货订单"匹配给别的回调。
            if let Err(mark) = storage::mark_payment_order_failed(&state.db, &order_id, None).await {
                tracing::warn!("[payment] 下单失败后把订单置 failed 也失败 id={order_id}: {mark}");
            }
            return Err(ApiError::NotImplemented(e.to_string()));
        }
    };
    // 以本地号为准:渠道实现若返回了不一致的号,前端拿到的号会和库里对不上,
    // 回调也就永远匹配不到这条订单。
    order.order_id = order_id;

    Ok(Json(serde_json::to_value(order).unwrap_or_else(|_| json!({}))))
}

/// 支付订单查询参数。
#[derive(Deserialize)]
pub struct PaymentOrdersQuery {
    /// 按状态过滤:pending(等待重投) / paid(已发货) / failed(待人工处理)。
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// GET /admin/api/payments/orders?status=&limit= —— 支付订单列表(倒序)。
///
/// 这个入口主要不是给"看流水"用的,而是给**对账兜底**用的:`pending`(发货失败等重投)
/// 与 `failed`(业务性失败)两种状态都意味着**用户已经付过钱却没拿到额度**。
/// 没有列表可查,这类单子只能等用户来投诉才会被发现。
pub async fn list_payment_orders(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<PaymentOrdersQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let rows = storage::list_payment_orders(&state.db, q.status.as_deref(), limit)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let data: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id, "provider": r.provider, "user_id": r.user_id, "plan_id": r.plan_id,
                "tokens": r.tokens, "amount_cents": r.amount_cents, "status": r.status,
                "trade_no": r.trade_no, "created_at": r.created_at, "paid_at": r.paid_at,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data, "total": data.len() })))
}

/// 碳基圈回调注册请求体。`url` 省略时回落到 `[payment] notify_url`。
#[derive(Deserialize)]
pub struct OpcpayWebhookBody {
    pub url: Option<String>,
    pub enabled: Option<bool>,
}

/// GET /admin/api/payments/opcpay/webhook —— 查询碳基圈回调注册状态。
///
/// 用来排查"本地配了 notify_url,但服务端压根没登记"这类静默故障:
/// 该通道只往已注册的地址推送,配置写错不会有任何报错,只会收不到回调。
pub async fn get_opcpay_webhook(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let cfg = state.config.load().payment.clone();
    let api_key = cfg
        .read_opcpay_api_key()
        .map_err(|e| ApiError::BadRequest(format!("未配置碳基圈 API 密钥: {e}")))?;
    let resp = state
        .http
        .get(format!("{}/webhook", cfg.opcpay_api_base()))
        .header("Authorization", format!("Bearer {api_key}"))
        .send()
        .await
        .map_err(|e| ApiError::Internal(format!("查询碳基圈回调配置失败: {e}")))?;
    let text = resp.text().await.unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    Ok(Json(v))
}

/// POST /admin/api/payments/opcpay/webhook —— 注册或停用回调地址。
///
/// 返回的 `secret` 是验签密钥,**仅此一次**;必须立刻写入
/// `RELAY_PAYMENT__OPCPAY_WEBHOOK_SECRET` 并重启,否则收得到回调也验不了签。
pub async fn save_opcpay_webhook(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<OpcpayWebhookBody>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let cfg = state.config.load().payment.clone();
    let api_key = cfg
        .read_opcpay_api_key()
        .map_err(|e| ApiError::BadRequest(format!("未配置碳基圈 API 密钥: {e}")))?;
    // 优先级:请求体 > 官网地址推导出的回调路径 > notify_url。
    // 境外部署时只要填了 opcpay_site_url,这里就能直接算出全站唯一的合规回调地址,
    // 不必手工拼字符串——拼错一个端口就会拿到 400 INVALID_WEBHOOK_URL。
    let url = body
        .url
        .filter(|u| !u.trim().is_empty())
        .or_else(|| cfg.opcpay_webhook_url())
        .or_else(|| {
            let u = cfg.notify_url.trim().to_string();
            (!u.is_empty()).then_some(u)
        })
        .ok_or_else(|| {
            ApiError::BadRequest(
                "请提供回调地址,或在 [payment] 中配置 opcpay_site_url / notify_url".into(),
            )
        })?;
    // 本地先按服务端规则校验一遍:HTTPS、443、同域、无私网地址、无账号/参数/片段。
    cfg.validate_opcpay_public_url(&url)
        .map_err(|e| ApiError::BadRequest(format!("回调地址不合规: {e}")))?;
    let enabled = body.enabled.unwrap_or(true);
    let resp = state
        .http
        .put(format!("{}/webhook", cfg.opcpay_api_base()))
        .header("Authorization", format!("Bearer {api_key}"))
        .json(&json!({ "url": url, "enabled": enabled }))
        .send()
        .await
        .map_err(|e| ApiError::Internal(format!("注册碳基圈回调失败: {e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    if !status.is_success() {
        return Err(ApiError::BadRequest(format!(
            "碳基圈拒绝该回调地址({status}): {}",
            v.get("error").and_then(|e| e.as_str()).unwrap_or(&text)
        )));
    }
    // secret 只在保存时返回一次,这里必须让运维看见,否则会永久丢失。
    if v.get("secret").and_then(|s| s.as_str()).is_some() {
        tracing::warn!(
            "[payment] 碳基圈回调已注册 url={url};返回了通知签名密钥,请立即写入 \
             RELAY_PAYMENT__OPCPAY_WEBHOOK_SECRET 并重启服务"
        );
    }
    Ok(Json(v))
}

/// GET /admin/api/payments/opcpay/readiness —— 一人付接入自检(预留入口)。
///
/// 用途:上线前把 `[payment].provider` 切到 opcpay、填好凭证之后,先跑这一遍,
/// 用渠道自己的 `/capabilities` + `/product` 跟本地套餐映射对账,确认三件事:
///
/// 1. 项目收费状态是否已经 `ENABLED`(控制台审核没过时,用户点支付不会有钱进来);
/// 2. 每个启用套餐映射的 `sku_id` 在渠道侧是否真实存在;
/// 3. 本地 `price_cents` 与渠道档位价格是否一致 —— 该通道金额由档位决定、
///    回调又不回传金额,价格错位事后无法纠正,只能在下单前拦住。
///
/// 这是**只读**接口:不建单、不动钱,凭证没填或渠道未启用时返回 `ready=false`
/// 加明确的待办说明,而不是报错 —— 它本来就设计成"填完了点一下看行不行"。
pub async fn opcpay_readiness(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let cfg = state.config.load().payment.clone();
    let active = cfg.enabled && crate::payment::normalize_provider(&cfg.provider) == "opcpay";

    // 预留状态:未启用或没填凭证都算"还没开通",照常 200 返回待办,让前端能展示。
    let api_key = match cfg.read_opcpay_api_key() {
        Ok(k) => k,
        Err(e) => {
            let mut reasons = vec![format!("未配置 API 密钥({e})")];
            if !active {
                reasons.push("当前 [payment].provider 不是 opcpay,或 enabled=false".into());
            }
            return Ok(Json(json!({
                "provider_active": active,
                "ready": false,
                "blockers": reasons,
            })));
        }
    };

    let http = state.http.clone();
    let base = cfg.opcpay_api_base();
    // 两个只读 GET 并发拉,免得自检要等两轮 RTT。
    let fetch = |path: &'static str| {
        let http = http.clone();
        let base = base.clone();
        let key = api_key.clone();
        async move {
            let resp = http
                .get(format!("{base}{path}"))
                .header("Authorization", format!("Bearer {key}"))
                .send()
                .await
                .map_err(|e| anyhow::anyhow!("请求 {path} 失败: {e}"))?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
            if !status.is_success() {
                anyhow::bail!(
                    "{path} 返回 {status}: {}",
                    v.get("error").and_then(|e| e.as_str()).unwrap_or(&text)
                );
            }
            Ok::<Value, anyhow::Error>(v)
        }
    };
    let (caps, product) = tokio::join!(fetch("/capabilities"), fetch("/product"));
    // 凭证无效/网络不通时直接说清是哪个接口挂了,别让人对着空结论猜。
    let caps = caps.map_err(|e| ApiError::BadRequest(format!("读取渠道能力失败: {e}")))?;
    let product = product.map_err(|e| ApiError::BadRequest(format!("读取渠道套餐失败: {e}")))?;

    let plans = storage::list_plans(&state.db)
        .await
        .map_err(|e| ApiError::Internal(format!("读取本地套餐失败: {e}")))?;
    let local: Vec<crate::payment::opcpay::LocalPlan> = plans
        .iter()
        .filter_map(|p| {
            Some(crate::payment::opcpay::LocalPlan {
                id: p.get("id")?.as_str()?.to_string(),
                name: p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                enabled: p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                price_cents: p.get("price_cents").and_then(|v| v.as_i64()).unwrap_or(0),
            })
        })
        .collect();

    let readiness = crate::payment::opcpay::assess_readiness(&caps, &product, &local, &cfg);
    let mut out = serde_json::to_value(&readiness)
        .map_err(|e| ApiError::Internal(format!("自检结果序列化失败: {e}")))?;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("provider_active".into(), json!(active));
        obj.insert("api_base".into(), json!(base));
    }
    Ok(Json(out))
}


///
/// 完整链路:**验签 → 定位订单 → 核对金额 → 幂等闸门 → 发货**。少了中间任何一步都会出事故:
/// 不核对金额,则"下单 199 元、实付 1 分"也能发货;不过幂等闸门,则渠道的重复投递
/// (支付宝 25 小时内最多 8 次)会把一笔付款重复发放成多份额度。
pub async fn payment_notify(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(provider): axum::extract::Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Json<Value>, ApiError> {
    let cfg = state.config.load().payment.clone();
    // 两边都归一化后再比:配置里写 yirenfu、回调路径走 opcpay 也应视为同一渠道,
    // 否则合法回调会被当成"渠道未启用"拒收,表现为用户付了钱却不到账。
    if !cfg.enabled
        || crate::payment::normalize_provider(&cfg.provider)
            != crate::payment::normalize_provider(&provider)
    {
        return Err(ApiError::NotImplemented(format!(
            "支付渠道 `{provider}` 未接入或未启用"
        )));
    }
    let p = crate::payment::provider(&cfg);
    let res = p
        .verify_notify(&headers, &body)
        .await
        .map_err(|e| ApiError::BadRequest(format!("回调验签失败: {e}")))?;

    tracing::info!(
        "[payment] 收到 {provider} 回调 order_id={} paid={} trade_no={:?}",
        res.order_id, res.paid, res.trade_no
    );

    // 未确认支付(如待付款/已关闭/退款):应答成功但不发货,让渠道停止重投。
    if !res.paid {
        return Ok(Json(json!({
            "ok": true, "order_id": res.order_id, "paid": false, "credited": false
        })));
    }

    // 定位订单。一人付这类"以用户为主体"的回调可能不带单号,退化为按用户找最近待支付单。
    let mut order = if !res.order_id.is_empty() {
        storage::get_payment_order(&state.db, &res.order_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
    } else {
        None
    };
    if order.is_none() {
        if let Some(uid) = res.channel_user_id.as_deref() {
            order = storage::latest_pending_payment_order(&state.db, uid)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
    }
    let Some(order) = order else {
        // 查不到时返回错误而不是 200:下单落库与回调之间理论上存在竞态,
        // 让渠道重投远比直接丢弃一笔已付款安全。
        tracing::warn!(
            "[payment] 回调查不到待发货订单,等待重投: order_id={} user={:?}",
            res.order_id, res.channel_user_id
        );
        return Err(ApiError::BadRequest(format!(
            "找不到待发货的支付订单({}),将等待渠道重投", res.order_id
        )));
    };

    // 金额核对。验签只证明"消息确实来自渠道",不证明金额没被动过。
    if let Some(paid_cents) = res.paid_amount_cents {
        if paid_cents != order.amount_cents {
            tracing::error!(
                "[payment] 回调金额与订单不符,拒绝发货: order_id={} 订单={} 回调={}",
                order.id, order.amount_cents, paid_cents
            );
            let _ = storage::mark_payment_order_failed(&state.db, &order.id, res.trade_no.as_deref())
                .await;
            return Err(ApiError::BadRequest(format!(
                "回调金额({paid_cents} 分)与订单金额({} 分)不一致,已拒绝发货",
                order.amount_cents
            )));
        }
    }

    // 幂等闸门:并发或重复投递下,只有抢到 pending -> paid 迁移的那个请求才发货。
    let first = storage::mark_payment_order_paid(&state.db, &order.id, res.trade_no.as_deref())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !first {
        tracing::info!("[payment] 订单 {} 已发货过,本次回调跳过", order.id);
        return Ok(Json(json!({
            "ok": true, "order_id": order.id, "paid": true, "credited": false, "duplicate": true
        })));
    }

    // 发货。
    let user_id = Uuid::parse_str(&order.user_id).map_err(|_| {
        ApiError::Internal(format!("订单 {} 的 user_id 非法: {}", order.id, order.user_id))
    })?;
    match credit_payment_order(&state, &order, &user_id).await {
        Ok(detail) => {
            tracing::info!("[payment] 订单 {} 发货成功: {detail}", order.id);
            Ok(Json(json!({ "ok": true, "order_id": order.id, "paid": true, "credited": true })))
        }
        Err(e) => {
            let msg = e.to_string();
            if is_permanent_credit_failure(&msg) {
                // 业务性失败(套餐下架、超出购买上限):重投也必然失败,置终态留待人工处理。
                let _ = storage::mark_payment_order_failed(
                    &state.db, &order.id, res.trade_no.as_deref(),
                ).await;
                tracing::error!(
                    "[payment] 订单 {} 发货失败(业务性,已置终态待人工处理): {msg}", order.id
                );
                return Err(ApiError::BadRequest(format!("发货失败: {msg}")));
            }
            // 临时故障:退回 pending 并回 5xx,让渠道重投时重新发货,避免"已付款未到账"。
            let _ = storage::revert_payment_order_to_pending(&state.db, &order.id).await;
            tracing::error!("[payment] 订单 {} 发货失败(已退回 pending 等待重投): {msg}", order.id);
            Err(ApiError::Internal(format!("发货失败,已安排重试: {msg}")))
        }
    }
}

/// 按订单内容发货:充值到套餐时发放额度桶,充主余额时累加 `token_balance`。
///
/// 三处调用点共用同一套发货逻辑:管理端手动发放、渠道异步回调、门户主动确认
/// (爱猹收这类没有回调的渠道)。发货口径必须唯一,否则会出现"回调发了、手动确认
/// 又发一份"这类重复发放。
pub(crate) async fn credit_payment_order(
    state: &Arc<AppState>,
    order: &storage::PaymentOrderRow,
    user_id: &Uuid,
) -> anyhow::Result<String> {
    match order.plan_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(plan_id) => {
            // enforce_limit=true:回调发货同样要受购买上限约束,不能因为走了支付就绕过。
            let bucket =
                storage::grant_plan_quota(&state.db, *user_id, plan_id, "payment", true).await?;
            // 同步内存(与管理端手动发放 grant_user_plan 完全一致的写法)。
            if let Some(u) = state.users.get(user_id) {
                let mut buckets = u.buckets();
                buckets.push(crate::state::PlanBucket {
                    id: bucket["id"].as_str().unwrap_or_default().to_string(),
                    plan_id: plan_id.to_string(),
                    plan_name: bucket["plan_name"].as_str().unwrap_or_default().to_string(),
                    remaining_tokens: bucket["remaining_tokens"].as_i64().unwrap_or(0),
                    expires_at: bucket["expires_at"].as_i64().unwrap_or(0),
                    plan_quota: bucket["plan_quota"].as_i64().unwrap_or(0),
                    next_reset_at: bucket["next_reset_at"].as_i64().unwrap_or(0),
                    period_secs: bucket["period_secs"].as_i64().unwrap_or(0),
                    dirty: false,
                });
                buckets.sort_by_key(|b| b.expires_at);
                if let Some(gid) = bucket["upgraded_group_id"].as_i64() {
                    u.user_group_id.store(gid, Ordering::Relaxed);
                }
            }
            Ok(format!(
                "套餐 {plan_id} 已发放 {} tokens",
                bucket["remaining_tokens"].as_i64().unwrap_or(0)
            ))
        }
        None => {
            storage::add_tokens(&state.db, *user_id, order.tokens).await?;
            if let Some(u) = state.user(user_id) {
                u.token_balance.fetch_add(order.tokens, Ordering::Relaxed);
            }
            Ok(format!("主余额已充值 {} tokens", order.tokens))
        }
    }
}

/// 判断发货失败是否属于"重投也没用"的业务性失败。
///
/// 区分这两类的意义:临时故障(数据库抖一下)必须退回待支付等重试,否则用户付了钱拿不到额度;
/// 而业务性失败若也退回重试,会白白耗尽渠道的重投次数(支付宝 25 小时内 8 次),
/// 最终无声无息地丢单。后者置终态并打 error,交给人工对账更合适。
pub(crate) fn is_permanent_credit_failure(msg: &str) -> bool {
    msg.contains("套餐已停用")
        || msg.contains("套餐不存在")
        || msg.contains("plan not found")
        || msg.contains("购买上限")
}

// ======================== 管理操作审计 ========================

#[derive(Deserialize)]
pub struct AuditLogsQuery {
    #[serde(default)]
    pub page: Option<u32>,
    /// 每页条数,默认 50,最大 200。
    #[serde(default)]
    pub page_size: Option<u32>,
}

/// GET /admin/api/audit-logs?page=&page_size= —— 管理操作审计(倒序,分页)。
/// 记录 admin 面所有变更请求(POST/PUT/PATCH/DELETE):操作者/方法/路径/状态/IP/耗时。
pub async fn list_audit_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<AuditLogsQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * page_size;
    let logs = state
        .audit_log
        .recent(page_size, offset)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let total = state
        .audit_log
        .count()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": logs,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

// ======================== 接口指标仪表盘 ========================

#[derive(Deserialize)]
pub struct MetricsQuery {
    /// 时间窗口秒数:0 = 全量(最多 48h 分钟桶)。默认 3600 = 最近 1 小时。
    /// 可选值:300 / 900 / 1800 / 3600 / 14400 / 43200 / 86400 / 0
    #[serde(default)]
    pub range_secs: Option<u64>,
    /// 上游排行榜 TopN,默认 20。
    #[serde(default)]
    pub top_n: Option<usize>,
}

/// GET /admin/api/metrics?range_secs=3600&top_n=20 —— 接口指标汇总(大盘 + TopN 上游 + 时序)。
/// 一次请求返回所有 dashboard 数据,减少前端往返。
pub async fn metrics_dashboard(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<MetricsQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    Ok(Json(
        state
            .query_metrics(q.range_secs, q.top_n)
            .await,
    ))
}

/// GET /admin/api/metrics/overview?range_secs=3600 —— 只取汇总(KPI + top upstream 简要)。
pub async fn metrics_overview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<MetricsQuery>,
) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let full = state.query_metrics(q.range_secs, q.top_n).await;
    // 去掉 series,前端首次刷盘时用
    let mut out = full;
    if let Some(obj) = out.as_object_mut() {
        obj.remove("series");
        obj.remove("upstream_series");
    }
    Ok(Json(out))
}

/// GET /admin/api/metrics/realtime —— 实时状态条(前端 5s 轮询):
/// 在途并发(内存求和) + 近 5 分钟 QPS/成功率/token 吞吐/延迟分位(内存滚动窗口)。
pub async fn metrics_realtime(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    admin_guard(&state, &headers)?;
    let m = state.query_metrics(Some(300), None).await;
    let s = m.get("summary").cloned().unwrap_or(json!({}));
    let num = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let int = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
    // 在途并发 = 所有用户 in_flight 之和(含流式进行中的请求)。
    let mut active: u64 = 0;
    let mut waiting: u64 = 0;
    let mut active_users: Vec<Value> = Vec::new();
    for u in state.users.iter() {
        let inflight = u.value().in_flight.load(Ordering::Relaxed) as u64;
        let w = u.value().waiting.load(Ordering::Relaxed) as u64;
        active += inflight;
        waiting += w;
        if inflight > 0 || w > 0 {
            let limit = u.value().concurrency_limit.load(Ordering::Relaxed);
            // 显示名解析:显示名(中文昵称)优先,回退登录用户名(内存里的 username 已按此规则加载)。
            // PATCH 改名后内存态滞后,这里对活跃用户(通常个位数)补查 DB 校正。
            let live_name = storage::user_display_name(&state.db, &u.value().id)
                .await
                .unwrap_or_else(|| u.value().username.clone());
            active_users.push(json!({
                "id": u.value().id,
                "username": live_name,
                "in_flight": inflight,
                "limit": if limit == u32::MAX { 0 } else { limit },
                "waiting": w,
            }));
        }
    }
    active_users.sort_by(|a, b| {
        b["in_flight"].as_u64().unwrap_or(0).cmp(&a["in_flight"].as_u64().unwrap_or(0))
            .then(b["waiting"].as_u64().unwrap_or(0).cmp(&a["waiting"].as_u64().unwrap_or(0)))
    });
    let tps = num(&s, "tpm") / 60.0;
    Ok(Json(json!({
        "ts": crate::storage::now_secs(),
        "active": active,
        "requests_5m": int(&s, "requests"),
        "success_rate": num(&s, "success_rate"),
        "qps": num(&s, "rps"),
        "tokens_per_sec": tps,
        "tpm": num(&s, "tpm"),
        "avg_ms": num(&s, "avg_ms"),
        "p95_ms": num(&s, "p95_ms"),
        "queue": { "waiting": waiting },
        "users": active_users,
    })))
}

/// GET /metrics —— Prometheus exposition 文本导出(内存滚动 48h 窗口)。
/// 鉴权:管理端 JWT(与 /admin/api 一致),或 `Bearer <metrics.export_token>`(供 Prometheus 抓取器使用;未配置该令牌则仅 JWT 可访问)。
pub async fn metrics_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    if admin_guard(&state, &headers).is_err() {
        let token_ok = {
            let cfg = state.config();
            let want = cfg.metrics.export_token.clone();
            !want.is_empty()
                && headers
                    .get(axum::http::header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.strip_prefix("Bearer "))
                    .map(|t| t == want)
                    .unwrap_or(false)
        };
        if !token_ok {
            return Err(ApiError::Unauthorized);
        }
    }
    let snap = state.export_snapshot().await;
    let body = render_prometheus(&snap);
    Ok((
        [(axum::http::header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        body,
    )
        .into_response())
}

/// Prometheus label 值转义(反斜杠 / 双引号 / 换行)。
fn escape_label(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

/// 数值输出:非有限数(如 NaN/缺失)统一输出 0,保证 exposition 格式合法。
fn prom_num(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x}"),
        _ => "0".to_string(),
    }
}

/// 把 export_snapshot 渲染为 Prometheus exposition 文本(手写,零新依赖)。
fn render_prometheus(snap: &Value) -> String {
    let mut out = String::with_capacity(4096);
    let f64_at = |v: &Value, k: &str| -> Option<f64> { v.get(k).and_then(|x| x.as_f64()) };
    let window = snap.get("window_secs").and_then(|v| v.as_u64()).unwrap_or(0);
    let empty = json!({});
    let g = snap.get("global").unwrap_or(&empty);
    let providers = snap
        .get("providers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    // ---- 窗口说明 ----
    out.push_str("# HELP relay_metrics_window_secs 指标聚合窗口长度(秒),内存滚动窗口,重启后从零累积。\n");
    out.push_str("# TYPE relay_metrics_window_secs gauge\n");
    out.push_str(&format!("relay_metrics_window_secs {window}\n"));

    // ---- 全局请求(按结果分类)----
    out.push_str("# HELP relay_upstream_requests_total 数据面请求数(按范围与结果分类;窗口滑动导致数值非单调)。\n");
    out.push_str("# TYPE relay_upstream_requests_total counter\n");
    for status in ["success", "fail_unavailable", "fail_other"] {
        out.push_str(&format!(
            "relay_upstream_requests_total{{scope=\"global\",status=\"{status}\"}} {}\n",
            prom_num(f64_at(g, status))
        ));
    }

    // ---- per-provider 请求 ----
    for p in &providers {
        let name = p.get("provider").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let lb = format!("provider=\"{}\"", escape_label(name));
        for status in ["success", "fail_unavailable", "fail_other"] {
            out.push_str(&format!(
                "relay_upstream_requests_total{{{lb},status=\"{status}\"}} {}\n",
                prom_num(f64_at(p, status))
            ));
        }
    }

    // ---- per-provider 延迟(summary:分位 + sum/count,sum 由 avg×count 反推)----
    out.push_str("# HELP relay_upstream_request_duration_ms 上游成功请求延迟(毫秒)。\n");
    out.push_str("# TYPE relay_upstream_request_duration_ms summary\n");
    for p in &providers {
        let name = p.get("provider").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let lb = format!("provider=\"{}\"", escape_label(name));
        for (q, key) in [("0.95", "p95_ms"), ("0.99", "p99_ms")] {
            out.push_str(&format!(
                "relay_upstream_request_duration_ms{{{lb},quantile=\"{q}\"}} {}\n",
                prom_num(f64_at(p, key))
            ));
        }
        let success = f64_at(p, "success").unwrap_or(0.0);
        let sum = f64_at(p, "avg_ms").unwrap_or(0.0) * success;
        out.push_str(&format!(
            "relay_upstream_request_duration_ms_sum{{{lb}}} {}\n",
            prom_num(Some(sum))
        ));
        out.push_str(&format!(
            "relay_upstream_request_duration_ms_count{{{lb}}} {}\n",
            prom_num(Some(success))
        ));
    }

    // ---- per-provider 成功率 / 熔断 ----
    out.push_str("# HELP relay_upstream_success_ratio 上游请求成功率(窗口内 success/requests)。\n");
    out.push_str("# TYPE relay_upstream_success_ratio gauge\n");
    for p in &providers {
        let name = p.get("provider").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let lb = format!("provider=\"{}\"", escape_label(name));
        out.push_str(&format!(
            "relay_upstream_success_ratio{{{lb}}} {}\n",
            prom_num(f64_at(p, "success_rate"))
        ));
    }
    out.push_str("# HELP relay_upstream_breaker_state 上游熔断器状态(1=熔断中,0=正常)。\n");
    out.push_str("# TYPE relay_upstream_breaker_state gauge\n");
    out.push_str("# HELP relay_upstream_breaker_fail_count 上游熔断器当前窗口失败计数。\n");
    out.push_str("# TYPE relay_upstream_breaker_fail_count gauge\n");
    for p in &providers {
        let name = p.get("provider").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let lb = format!("provider=\"{}\"", escape_label(name));
        let breaker = p.get("breaker").unwrap_or(&empty);
        let broken = breaker.get("is_broken").and_then(|v| v.as_bool()).unwrap_or(false);
        let fails = f64_at(breaker, "fail_count").unwrap_or(0.0);
        out.push_str(&format!(
            "relay_upstream_breaker_state{{{lb}}} {}\n",
            if broken { 1 } else { 0 }
        ));
        out.push_str(&format!(
            "relay_upstream_breaker_fail_count{{{lb}}} {}\n",
            prom_num(Some(fails))
        ));
    }

    // ---- 全局 tokens ----
    out.push_str("# HELP relay_tokens_input_total 输入 token 总量(窗口内,含失败请求已消耗部分)。\n");
    out.push_str("# TYPE relay_tokens_input_total counter\n");
    out.push_str(&format!("relay_tokens_input_total {}\n", prom_num(f64_at(g, "input_tokens"))));
    out.push_str("# HELP relay_tokens_output_total 输出 token 总量(窗口内)。\n");
    out.push_str("# TYPE relay_tokens_output_total counter\n");
    out.push_str(&format!("relay_tokens_output_total {}\n", prom_num(f64_at(g, "output_tokens"))));

    // ---- 语义缓存 ----
    out.push_str("# HELP relay_cache_requests_total 语义缓存请求数(命中/未命中)。\n");
    out.push_str("# TYPE relay_cache_requests_total counter\n");
    let cache = snap.get("cache").unwrap_or(&empty);
    let hits = f64_at(cache, "hits").unwrap_or(0.0);
    let misses = f64_at(cache, "misses").unwrap_or(0.0);
    out.push_str(&format!("relay_cache_requests_total{{result=\"hit\"}} {}\n", prom_num(Some(hits))));
    out.push_str(&format!("relay_cache_requests_total{{result=\"miss\"}} {}\n", prom_num(Some(misses))));

    // ---- 用户 ----
    out.push_str("# HELP relay_users_total 内存中活跃用户会话数(进程重启后重建)。\n");
    out.push_str("# TYPE relay_users_total gauge\n");
    let users = f64_at(snap, "users").unwrap_or(0.0);
    out.push_str(&format!("relay_users_total {}\n", prom_num(Some(users))));

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- valid_base_url ----

    #[test]
    fn valid_base_url_accepts_http_https() {
        assert!(valid_base_url("https://api.deepseek.com/v1"));
        assert!(valid_base_url("http://127.0.0.1:18901/v1"));
        assert!(valid_base_url("  https://sh.fit2cloud.cn:8443/gateway/v1  "));
    }

    #[test]
    fn valid_base_url_rejects_garbage_and_non_http_schemes() {
        assert!(!valid_base_url("not a url!!"));
        assert!(!valid_base_url(""));
        assert!(!valid_base_url("ftp://files.example.com"));
        assert!(!valid_base_url("api.deepseek.com/v1"));
    }

    // ---- normalize_page ----

    #[test]
    fn normalize_page_defaults() {
        let (page, size, offset) = normalize_page(None, None);
        assert_eq!(page, 1);
        assert_eq!(size, 20);
        assert_eq!(offset, 0);
    }

    #[test]
    fn normalize_page_clamps_low() {
        let (page, size, offset) = normalize_page(Some(0), Some(0));
        assert_eq!(page, 1);   // 0 → 1
        assert_eq!(size, 1);   // 0 → clamp(1,100) = 1
        assert_eq!(offset, 0);
    }

    #[test]
    fn normalize_page_clamps_high() {
        let (_, size, _) = normalize_page(None, Some(999));
        assert_eq!(size, 100); // 超上限 clamp 到 100
    }

    #[test]
    fn normalize_page_offset_calc() {
        let (_, _, offset) = normalize_page(Some(3), Some(10));
        assert_eq!(offset, 20); // (3-1)*10 = 20
    }

    #[test]
    fn normalize_page_large_page_saturates_instead_of_overflowing() {
        // page=u32::MAX 时 (page-1)*100 会溢出；必须饱和而非 panic/回绕。
        let (page, size, offset) = normalize_page(Some(u32::MAX), Some(100));
        assert_eq!(page, u32::MAX);
        assert_eq!(size, 100);
        assert_eq!(offset, u32::MAX);
    }

    // ---- total_pages ----

    #[test]
    fn total_pages_empty() {
        assert_eq!(total_pages(0, 20), 0);
        assert_eq!(total_pages(-1, 20), 0);
    }

    #[test]
    fn total_pages_exact_division() {
        assert_eq!(total_pages(20, 20), 1);
        assert_eq!(total_pages(40, 20), 2);
    }

    #[test]
    fn total_pages_remainder() {
        assert_eq!(total_pages(21, 20), 2);
        assert_eq!(total_pages(1, 20), 1);
        assert_eq!(total_pages(19, 20), 1);
    }

    #[test]
    fn total_pages_single_item() {
        assert_eq!(total_pages(1, 10), 1);
    }
}
