use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::{AppState, KeyEntry, UserState};
use crate::admin::{UsageQuery, normalize_page, total_pages};
use crate::{jwt, storage};

/// 校验门户会话,返回 user_id。
fn portal_user(state: &AppState, headers: &HeaderMap) -> Result<Uuid, ApiError> {
    portal_session(state, headers).map(|(uid, _)| uid)
}

/// 校验门户会话,同时返回已验签的声明供读取服务端签发的角色。
fn portal_session(state: &AppState, headers: &HeaderMap) -> Result<(Uuid, jwt::Claims), ApiError> {
    let cfg = state.config();
    let claims = jwt::from_headers(&cfg.auth.jwt_secret, headers, "portal")?;
    let uid = Uuid::parse_str(&claims.sub).map_err(|_| ApiError::Unauthorized)?;
    Ok((uid, claims))
}

fn now_secs() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

#[derive(Deserialize)]
pub struct SendCode {
    pub email: String,
}

/// POST /portal/auth/email/send_code —— 发送注册验证码到邮箱。
pub async fn send_email_code(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(body): Json<SendCode>,
) -> Result<Json<Value>, ApiError> {
    let email = body.email.trim().to_lowercase();
    if !email.contains('@') || email.len() < 3 {
        return Err(ApiError::BadRequest("邮箱格式不正确".into()));
    }
    // 防轰炸:IP 与邮箱双标识,每次发码均计数(发码消耗资源,成功也不清零)。
    let ip_key = format!("code:{}", addr.ip());
    let email_key = format!("codee:{email}");
    for k in [&ip_key, &email_key] {
        if let Some(secs) = state.login_guard.locked_for(k) {
            return Err(ApiError::TooManyAttempts(format!(
                "请求过于频繁,请 {secs} 秒后再试"
            )));
        }
    }
    state.login_guard.record_failure(&ip_key);
    state.login_guard.record_failure(&email_key);
    // 限频:60 秒内不重复发。缓存值为 "{发送时刻}:{code哈希}"。
    let code_key = format!("email_code:{email}");
    if let Some(v) = state.cache.get(&code_key).await.map_err(|e| ApiError::Internal(e.to_string()))? {
        let sent_at = v.split_once(':').and_then(|(t, _)| t.parse::<i64>().ok()).unwrap_or(0);
        if now_secs() - sent_at < 60 {
            return Err(ApiError::BadRequest("请求过于频繁,请稍后再试".into()));
        }
    }

    let code: String = {
        use rand::Rng;
        format!("{:06}", rand::thread_rng().gen_range(0..1_000_000))
    };
    let val = format!("{}:{}", now_secs(), storage::hash_key(&code));
    state
        .cache
        .set_ex(&code_key, &val, 300)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let cfg_email = state.config().email.clone();
    if cfg_email.enabled() {
        crate::email::send_code(&cfg_email, &email, &code)
            .await
            .map_err(|e| ApiError::Internal(format!("邮件发送失败: {e}")))?;
        Ok(Json(json!({ "sent": true })))
    } else {
        // 未配置 SMTP:开发模式,把验证码打到日志(并在响应里返回,方便联调)。
        tracing::warn!("[DEV] 邮箱验证码 {email}: {code}");
        Ok(Json(json!({ "sent": false, "dev_code": code })))
    }
}

#[derive(Deserialize)]
pub struct SendPhoneCode {
    pub phone: String,
}

/// 校验大陆手机号格式。
fn valid_phone(p: &str) -> bool {
    p.len() == 11 && p.starts_with('1') && p.chars().skip(1).all(|c| c.is_ascii_digit())
}

/// POST /portal/auth/phone/send_code —— 发送手机号注册验证码(经短信网关)。
/// 未配置 sms.gateway_url 时为开发模式:验证码随响应回显并打日志。
pub async fn send_phone_code(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(body): Json<SendPhoneCode>,
) -> Result<Json<Value>, ApiError> {
    // 开关:后台「设置→门户」可关(关闭后前端隐藏手机号注册,接口一并拒绝)。
    let kv = storage::load_settings(&state.db, crate::settings::PORTAL_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if kv.get(crate::settings::K_PORTAL_PHONE_REGISTER).map(|v| v != "true").unwrap_or(false) {
        return Err(ApiError::BadRequest("手机号注册未开放".into()));
    }
    let phone = body.phone.trim().to_string();
    if !valid_phone(&phone) {
        return Err(ApiError::BadRequest("手机号格式不正确".into()));
    }
    // 防轰炸:IP 与手机号双标识(发码消耗资源,成功也不清零;上限 5 次/15 分钟)。
    let ip_key = format!("code:{}", addr.ip());
    let phone_key = format!("codep:{phone}");
    for k in [&ip_key, &phone_key] {
        if let Some(secs) = state.login_guard.locked_for(k) {
            return Err(ApiError::TooManyAttempts(format!(
                "请求过于频繁,请 {secs} 秒后再试"
            )));
        }
    }
    state.login_guard.record_failure(&ip_key);
    state.login_guard.record_failure(&phone_key);
    // 限频:60 秒内不重复发。缓存值 "{发送时刻}:{code哈希}"。
    let code_key = format!("phone_code:{phone}");
    if let Some(v) = state.cache.get(&code_key).await.map_err(|e| ApiError::Internal(e.to_string()))? {
        let sent_at = v.split_once(':').and_then(|(t, _)| t.parse::<i64>().ok()).unwrap_or(0);
        if now_secs() - sent_at < 60 {
            return Err(ApiError::BadRequest("请求过于频繁,请稍后再试".into()));
        }
    }
    let code: String = {
        use rand::Rng;
        format!("{:06}", rand::thread_rng().gen_range(0..1_000_000))
    };
    let val = format!("{}:{}", now_secs(), storage::hash_key(&code));
    state
        .cache
        .set_ex(&code_key, &val, 300)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let gateway = crate::sms::load_gateway(&state.db).await;
    if gateway.is_dev() {
        // 开发模式:验证码打日志并随响应回显(与邮箱开发模式一致),本地联调可用。
        tracing::warn!("[DEV] 手机验证码 {phone}: {code}");
        Ok(Json(json!({ "sent": false, "dev_code": code })))
    } else {
        crate::sms::send(&state.http, &gateway, &phone, &code)
            .await
            .map_err(ApiError::BadRequest)?;
        Ok(Json(json!({ "sent": true })))
    }
}

#[derive(Deserialize)]
pub struct Register {
    /// 注册渠道:"email"(默认,兼容旧请求)| "phone"。
    #[serde(default)]
    pub kind: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub code: String,
    pub password: String,
}

/// 校验验证码并消费(通用:邮箱/手机号共用 cache 键规则 "{kind}_code:{id}")。
async fn verify_code(state: &AppState, kind: &str, id: &str, code: &str) -> Result<(), ApiError> {
    let code_key = format!("{kind}_code:{id}");
    match state.cache.get(&code_key).await.map_err(|e| ApiError::Internal(e.to_string()))? {
        Some(v) if v.split_once(':').map(|(_, h)| h) == Some(storage::hash_key(code).as_str()) => {
            let _ = state.cache.del(&code_key).await;
            Ok(())
        }
        _ => Err(ApiError::BadRequest("验证码错误或已过期".into())),
    }
}

/// POST /portal/auth/register —— 双渠道注册(邮箱验证码 / 手机短信验证码),返回会话 JWT。
pub async fn register(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Register>,
) -> Result<Json<Value>, ApiError> {
    if body.password.len() < 8 {
        return Err(ApiError::BadRequest("密码至少 8 位".into()));
    }
    let kind = body.kind.as_deref().unwrap_or("email");
    let pwhash = storage::hash_password(&body.password);
    // 新用户默认挂 default 用户组(P4-2);不存在则 NULL(回落全局默认)。
    let default_ug = storage::default_user_group_id(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (grant, limit, rpm, tpm, secret, ttl) = {
        let cfg = state.config();
        (cfg.defaults.signup_grant_tokens, cfg.defaults.concurrency_limit, cfg.defaults.rpm_limit, cfg.defaults.tpm_limit, cfg.auth.jwt_secret.clone(), cfg.auth.session_ttl_secs)
    };
    // 运行时限额必须立即走「用户组 > 全局」解析链,不能只在 DB 记录组归属。
    let default_group = match default_ug {
        Some(gid) => storage::get_user_group(&state.db, gid)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?,
        None => None,
    };
    let effective_cl = default_group.as_ref().and_then(|g| g.max_concurrency).unwrap_or(limit as i64).max(0) as u32;
    let effective_cl = if effective_cl == 0 { u32::MAX } else { effective_cl };
    let effective_rpm = default_group.as_ref().and_then(|g| g.rpm_limit).unwrap_or(rpm as i64).max(0) as u32;
    let effective_tpm = default_group.as_ref().and_then(|g| g.tpm_limit).unwrap_or(tpm as i64).max(0) as u32;
    // 注册默认绑定到激活(默认)模型组;无激活组则不绑定。
    let active_group = storage::active_group_id(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (id, display) = match kind {
        "phone" => {
            let phone = body.phone.as_deref().map(str::trim).unwrap_or_default();
            if !valid_phone(phone) {
                return Err(ApiError::BadRequest("手机号格式不正确".into()));
            }
            let kv = storage::load_settings(&state.db, crate::settings::PORTAL_PREFIX)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            if kv.get(crate::settings::K_PORTAL_PHONE_REGISTER).map(|v| v != "true").unwrap_or(false) {
                return Err(ApiError::BadRequest("手机号注册未开放".into()));
            }
            verify_code(&state, "phone", phone, &body.code).await?;
            let id = storage::admin_create_user(
                &state.db,
                phone,
                &pwhash,
                None,
                Some(phone),
                grant,
                active_group,
                "phone",
                default_ug,
                None,
                None,
            )
            .await
            .map_err(|_| ApiError::BadRequest("该手机号已注册".into()))?;
            (id, phone.to_string())
        }
        _ => {
            let email = body.email.as_deref().map(str::trim).unwrap_or_default().to_lowercase();
            if !email.contains('@') || email.len() < 3 {
                return Err(ApiError::BadRequest("邮箱格式不正确".into()));
            }
            // kind 传 "email":verify_code 内部拼 "{kind}_code:{id}" → 与发码写入的
            // "email_code:{email}" 对齐(此前误传 "email_code" 导致查 email_code_code: 永不相等,注册必然失败)。
            verify_code(&state, "email", &email, &body.code).await?;
            let id = storage::admin_create_user(
                &state.db,
                &email,
                &pwhash,
                Some(&email),
                None,
                grant,
                active_group,
                "email",
                default_ug,
                None,
                None,
            )
            .await
            .map_err(|_| ApiError::BadRequest("该邮箱已注册".into()))?;
            (id, email)
        }
    };
    let us = Arc::new(UserState::new(id, &display, grant, 0, effective_cl, 0, 1.0, active_group.unwrap_or(0), default_ug.unwrap_or(0)));
    us.set_limits(effective_rpm, effective_tpm);
    us.set_budgets(
        default_group.as_ref().and_then(|g| g.budget_daily).unwrap_or(0).max(0),
        default_group.as_ref().and_then(|g| g.budget_monthly).unwrap_or(0).max(0),
    );
    // 默认套餐发放:所属用户组配置了 default_plan_id 时,注册即写入余量桶并同步内存。
    if let Some(plan_id) = default_group.as_ref().and_then(|g| g.default_plan_id.clone()) {
        match storage::grant_plan_quota(&state.db, id, &plan_id, "grant", false).await {
            Ok(bucket) => {
                us.buckets().push(crate::state::PlanBucket {
                    id: bucket["id"].as_str().unwrap_or_default().to_string(),
                    plan_id,
                    plan_name: bucket["plan_name"].as_str().unwrap_or_default().to_string(),
                    remaining_tokens: bucket["remaining_tokens"].as_i64().unwrap_or(0),
                    expires_at: bucket["expires_at"].as_i64().unwrap_or(0),
                    plan_quota: bucket["plan_quota"].as_i64().unwrap_or(0),
                    next_reset_at: bucket["next_reset_at"].as_i64().unwrap_or(0),
                    period_secs: bucket["period_secs"].as_i64().unwrap_or(0),
                    dirty: false,
                });
            }
            Err(e) => tracing::warn!("register default plan grant failed for {id}: {e}"),
        }
    }
    state.users.insert(id, us);
    let token = jwt::issue(&secret, &id.to_string(), "portal", ttl)?;
    Ok(Json(json!({ "token": token, "user": { "id": id, "account": display } })))
}

#[derive(Deserialize)]
pub struct ResetPassword {
    pub email: String,
    pub code: String,
    pub password: String,
}

/// POST /portal/auth/reset_password —— 邮箱验证码重置密码(忘记密码)。
pub async fn reset_password(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ResetPassword>,
) -> Result<Json<Value>, ApiError> {
    let email = body.email.trim().to_lowercase();
    if !email.contains('@') || email.len() < 3 {
        return Err(ApiError::BadRequest("邮箱格式不正确".into()));
    }
    if body.password.len() < 8 {
        return Err(ApiError::BadRequest("密码至少 8 位".into()));
    }
    // 校验验证码(复用注册的邮箱验证码机制;值格式 "{发送时刻}:{code哈希}")。
    let code_key = format!("email_code:{email}");
    match state.cache.get(&code_key).await.map_err(|e| ApiError::Internal(e.to_string()))? {
        Some(v) if v.split_once(':').map(|(_, h)| h) == Some(storage::hash_key(&body.code).as_str()) => {
            let _ = state.cache.del(&code_key).await;
        }
        _ => return Err(ApiError::BadRequest("验证码错误或已过期".into())),
    }
    let id = storage::find_user_by_email(&state.db, &email)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest("该邮箱未注册".into()))?;
    let pwhash = storage::hash_password(&body.password);
    storage::update_user_fields(&state.db, id, None, None, None, Some(&pwhash), None)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 自助重置 = 用户已知新密码,标记已改密(管理员端不再展示初始密码)。
    storage::mark_password_changed(&state.db, id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let (secret, ttl) = {
        let cfg = state.config();
        (cfg.auth.jwt_secret.clone(), cfg.auth.session_ttl_secs)
    };
    let token = jwt::issue(&secret, &id.to_string(), "portal", ttl)?;
    Ok(Json(json!({ "token": token, "user": { "id": id } })))
}

#[derive(Deserialize)]
pub struct ChangePassword {
    pub old_password: String,
    pub new_password: String,
}

/// POST /portal/auth/change_password —— 已登录用户自助修改密码。
pub async fn change_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ChangePassword>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    if body.new_password.len() < 8 {
        return Err(ApiError::BadRequest("新密码至少 8 位".into()));
    }
    // 旧密码校验(与登录同口径;无哈希账号视为校验失败)。
    let Some(stored) = storage::get_user_password_hash(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    else {
        return Err(ApiError::BadRequest("该账号未设置密码".into()));
    };
    let (ok, _legacy) = storage::verify_password(&stored, &body.old_password);
    if !ok {
        return Err(ApiError::InvalidCredentials);
    }
    let new_hash = storage::hash_password(&body.new_password);
    storage::update_user_fields(&state.db, uid, None, None, None, Some(&new_hash), None)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 自助改密后管理员端不再展示初始密码。
    storage::mark_password_changed(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct PwLogin {
    pub username: String,
    pub password: String,
}

/// POST /portal/auth/login —— 用户名 + 密码登录(管理端创建的用户)。
pub async fn password_login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(body): Json<PwLogin>,
) -> Result<Json<Value>, ApiError> {
    // 防爆破:IP 与用户名双标识,5 次失败锁 15 分钟(用户名不存在也计数,防枚举)。
    let ip_key = format!("pw:{}", addr.ip());
    let user_key = format!("pwu:{}", body.username.trim().to_lowercase());
    for k in [&ip_key, &user_key] {
        if let Some(secs) = state.login_guard.locked_for(k) {
            return Err(ApiError::TooManyAttempts(format!(
                "失败次数过多,请 {secs} 秒后再试"
            )));
        }
    }
    let fail = |state: &AppState| {
        state.login_guard.record_failure(&ip_key);
        state.login_guard.record_failure(&user_key);
    };
    let (secret, ttl) = {
        let cfg = state.config();
        (cfg.auth.jwt_secret.clone(), cfg.auth.session_ttl_secs)
    };
    let (id, pwhash) = match storage::find_user_by_username(&state.db, body.username.trim())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        Some(v) => v,
        None => {
            fail(&state);
            return Err(ApiError::InvalidCredentials);
        }
    };
    let Some(stored) = pwhash.as_deref() else {
        fail(&state);
        return Err(ApiError::InvalidCredentials);
    };
    let (ok, legacy) = storage::verify_password(stored, &body.password);
    if !ok {
        fail(&state);
        return Err(ApiError::InvalidCredentials);
    }
    // 旧版无盐 sha256 哈希登录成功后透明升级为 argon2(失败仅记日志,不阻断登录)。
    if legacy {
        let new_hash = storage::hash_password(&body.password);
        if let Err(e) = storage::upgrade_password_hash(&state.db, id, &new_hash).await {
            tracing::warn!("密码哈希升级失败(user {id}): {e}");
        }
    }
    if let Some(u) = state.user(&id) {
        if !u.is_active() {
            return Err(ApiError::AccountDisabled);
        }
    }
    state.login_guard.clear(&ip_key);
    state.login_guard.clear(&user_key);
    let token = jwt::issue(&secret, &id.to_string(), "portal", ttl)?;
    Ok(Json(json!({ "token": token, "user": { "id": id } })))
}

/// GET /portal/config -- 门户级配置(无需登录)。
pub async fn config(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    let kv = storage::load_settings(&state.db, crate::settings::PORTAL_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rewards_enabled = kv
        .get(crate::settings::K_PORTAL_REWARDS_ENABLED)
        .map(|v| v == "true")
        .unwrap_or(false);
    // 费用显示币种(仅影响展示单位,计价口径仍为 cost_usd)。
    let cfg = state.config();
    let currency = kv
        .get(crate::settings::K_BILLING_CURRENCY)
        .cloned()
        .unwrap_or_else(|| cfg.defaults.currency.clone());
    let cny_rate = kv
        .get(crate::settings::K_BILLING_CNY_RATE)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(cfg.defaults.cny_rate);
    Ok(Json(json!({
        "rewards_enabled": rewards_enabled,
        "currency": currency,
        "cny_rate": cny_rate,
    })))
}

/// GET /portal/me
pub async fn me(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (uid, claims) = portal_session(&state, &headers)?;
    let row = storage::get_user(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::InvalidKey)?;
    let balance = state.user(&uid).map(|u| u.balance()).unwrap_or(row.token_balance);
    // 只认服务端为管理员 SSO 门户令牌签入的 role。普通登录和后台创建的用户
    // 即使 source=admin 也固定为 user,避免仅凭注册来源或用户名误放切换入口。
    let is_admin = claims.role == "admin";
    Ok(Json(json!({
        "id": row.id,
        "phone": row.phone,
        "balance": balance,
        "used_total": row.token_used_total,
        "is_admin": is_admin,
    })))
}

/// GET /portal/balance —— 顶部额度卡片数据(读内存)。
pub async fn balance(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let bal = state.user(&uid).map(|u| u.balance()).unwrap_or(0);
    Ok(Json(json!({ "balance": bal })))
}

/// GET /portal/summary —— 总量 / 已用 / 余额(余额含未过期套餐余量,与扣费口径一致)。
pub async fn summary(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let (balance, plan_balance) = state
        .user(&uid)
        .map(|u| (u.balance(), u.available() - u.balance()))
        .unwrap_or((0, 0));
    let used = storage::user_used(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "granted": used + balance + plan_balance, "used": used, "balance": balance + plan_balance, "plan_balance": plan_balance })))
}

/// GET /portal/quota —— 我的套餐与实时用量(并发/RPM/TPM/日·月预算)。
/// limit 为 null = 不限;数值口径与解析链一致(用户显式 > 用户组 > 全局默认)。
pub async fn quota(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let u = state.user(&uid).ok_or(ApiError::InvalidKey)?;
    let row = storage::get_user(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or(ApiError::InvalidKey)?;
    let group = match row.user_group_id {
        Some(g) => storage::get_user_group(&state.db, g)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?,
        None => None,
    };
    let cl = u.concurrency_limit.load(std::sync::atomic::Ordering::Relaxed);
    let conc_limit = if cl == u32::MAX { Value::Null } else { json!(cl) };
    let rpm_limit = u.rpm_limit.load(std::sync::atomic::Ordering::Relaxed);
    let tpm_limit = u.tpm_limit.load(std::sync::atomic::Ordering::Relaxed);
    let bd = u.budget_daily.load(std::sync::atomic::Ordering::Relaxed);
    let bm = u.budget_monthly.load(std::sync::atomic::Ordering::Relaxed);
    // 各限额的来源标注:「用户」显式设置 >「用户组」>「全局默认」,便于用户理解数值出处。
    let src = |user_val: Option<i64>, group_val: Option<i64>| -> &'static str {
        if user_val.is_some() {
            "用户"
        } else if group_val.is_some() {
            "用户组"
        } else {
            "全局默认"
        }
    };
    let g = group.as_ref();
    // 套餐余量桶:扣费顺序=临期优先消费套餐→耗尽后主余额,展示让用户理解扣减去向。
    let now = crate::storage::now_secs();
    let buckets: Vec<Value> = {
        let bs = u.buckets();
        bs.iter()
            .map(|b| {
                json!({
                    "id": b.id,
                    "plan_name": b.plan_name,
                    "remaining_tokens": b.remaining_tokens,
                    "expires_at": b.expires_at,
                    "expired": b.expires_at <= now,
                })
            })
            .collect()
    };
    Ok(Json(json!({
        "plan": g.map(|g| json!({ "id": g.id, "name": g.name })),
        "balance": u.balance(),
        "plan_buckets": buckets,
        "concurrency": {
            "limit": conc_limit,
            "used": u.in_flight,
            "source": src(row.concurrency_limit, g.and_then(|g| g.max_concurrency)),
        },
        "rpm": {
            "limit": if rpm_limit == 0 { Value::Null } else { json!(rpm_limit) },
            "used": u.rpm_used(),
            "source": src(row.rpm_limit, g.and_then(|g| g.rpm_limit)),
        },
        "tpm": {
            "limit": if tpm_limit == 0 { Value::Null } else { json!(tpm_limit) },
            "used": u.tpm_used(),
            "source": src(row.tpm_limit, g.and_then(|g| g.tpm_limit)),
        },
        "budget": {
            "daily": {
                "limit": if bd == 0 { Value::Null } else { json!(bd) },
                "used": u.used_daily.load(std::sync::atomic::Ordering::Relaxed),
                "source": src(row.budget_daily_tokens, g.and_then(|g| g.budget_daily)),
            },
            "monthly": {
                "limit": if bm == 0 { Value::Null } else { json!(bm) },
                "used": u.used_monthly.load(std::sync::atomic::Ordering::Relaxed),
                "source": src(row.budget_monthly_tokens, g.and_then(|g| g.budget_monthly)),
            },
        },
    })))
}

/// GET /portal/keys —— 我的 Key(仅掩码)。
pub async fn list_keys(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let rows = storage::list_keys(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let data: Vec<Value> = rows
        .iter()
        .map(|k| {
            json!({
                "id": k.id,
                "interface_kind": k.interface_kind,
                "key_prefix": k.key_prefix,
                // 完整 Key(解密后)仅返回给 Key 属主本人,门户端随时复制;换过 jwt_secret 的旧 Key 为 null。
                "key_plain": k.key_plain,
                "revoked": k.revoked != 0,
                "status": k.status,
                "pending_approval": k.revoked == 0 && k.status == 1,
                "allowed_models": k.allowed_models,
                "created_at": k.created_at,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

#[derive(Deserialize)]
pub struct KeyReq {
    pub interface_kind: String,
}

fn valid_interface(k: &str) -> bool {
    k == "openai" || k == "anthropic"
}

/// 读门户 Key 审批开关(缺省 false:Key 创建即用)。
async fn key_approval_required(state: &AppState) -> Result<bool, ApiError> {
    let kv = storage::load_settings(&state.db, crate::settings::PORTAL_PREFIX)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(kv.get(crate::settings::K_PORTAL_KEY_APPROVAL).map(|v| v == "true").unwrap_or(false))
}

/// POST /portal/keys —— 创建 Key,响应含明文(仅此一次)。
/// 审批开关开启时新 Key 为「待审批」状态,管理员批准后才会生效。
pub async fn create_key(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<KeyReq>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    if !valid_interface(&body.interface_kind) {
        return Err(ApiError::BadRequest("interface_kind must be openai|anthropic".into()));
    }

    // 每接口仅允许一把有效 Key(待审批也算占位)。
    let existing = storage::list_keys(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if existing
        .iter()
        .any(|k| k.revoked == 0 && k.interface_kind == body.interface_kind)
    {
        return Err(ApiError::BadRequest(
            "active key already exists for this interface; use rotate".into(),
        ));
    }

    let approval = key_approval_required(&state).await?;
    let status: i64 = if approval { 1 } else { 0 };
    let (plaintext, hash, row) = storage::create_key(&state.db, uid, &body.interface_kind, status)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // 待审批不进内存 = 等效不可用;批准后由管理端热插。
    if status == 0 {
        state.keys.insert(hash, KeyEntry { id: row.id, user_id: uid, allowed_models: None });
    }

    Ok(Json(json!({
        "id": row.id,
        "interface_kind": row.interface_kind,
        "key": plaintext,            // 明文,仅此一次
        "key_prefix": row.key_prefix,
        "status": status,
        "pending_approval": status == 1,
    })))
}

/// POST /portal/keys/rotate —— 轮换:旧 Key 失效,返回新明文(仅此一次)。
/// 审批开关开启时新 Key 同样需要审批;审批关闭时新 Key 立即生效。
pub async fn rotate_key(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<KeyReq>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    if !valid_interface(&body.interface_kind) {
        return Err(ApiError::BadRequest("interface_kind must be openai|anthropic".into()));
    }

    let revoked = storage::revoke_active_keys(&state.db, uid, &body.interface_kind)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    for h in revoked {
        state.keys.remove(&h);
    }

    let approval = key_approval_required(&state).await?;
    let status: i64 = if approval { 1 } else { 0 };
    let (plaintext, hash, row) = storage::create_key(&state.db, uid, &body.interface_kind, status)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if status == 0 {
        state.keys.insert(hash, KeyEntry { id: row.id, user_id: uid, allowed_models: None });
    }

    Ok(Json(json!({
        "id": row.id,
        "interface_kind": row.interface_kind,
        "key": plaintext,
        "key_prefix": row.key_prefix,
        "status": status,
        "pending_approval": status == 1,
    })))
}

/// GET /portal/models —— 当前用户(按其模型组)可用的模型广场卡片。
pub async fn models(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let routing = state.routing.load();
    let gids = state.user(&uid).map(|u| u.resolve_group_ids(&routing)).unwrap_or_default();
    let cards = routing.model_cards_union(&gids);
    let data: Vec<Value> = cards
        .iter()
        .map(|c| {
            // 与两级寻址一致:取首个提供该对外模型的模型组;0 表示不限。
            let group_id = gids.iter().find(|gid| {
                routing.groups.get(*gid).and_then(|g| g.get(&c.name)).is_some()
            });
            let group_concurrency = group_id
                .and_then(|gid| routing.group_concurrency.get(gid).copied())
                .unwrap_or(0);
            json!({
                "name": c.name,
                "group_concurrency": group_concurrency,
                "labels": c.labels,
                "tags": c.tags,
                "context_length": c.context_length,
                "multiplier": c.multiplier,
                "cache": c.cache,
                "upstreams": c.upstreams,
                "description": c.description,
                "input_price": if c.input_price.is_finite() { json!(c.input_price) } else { Value::Null },
                "output_price": if c.output_price.is_finite() { json!(c.output_price) } else { Value::Null },
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

#[derive(Deserialize)]
pub struct ModelPerformanceQuery {
    pub model: Option<String>,
    #[serde(default)]
    pub hours: Option<u32>,
}

/// GET /portal/model-performance?model=&hours= —— 门户模型详情的「性能」页数据。
/// 只允许查看当前用户模型组内可达的对外模型；数据源为 request_logs 小时级聚合。
pub async fn model_performance(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<ModelPerformanceQuery>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let model = q.model.as_deref().unwrap_or("").trim();
    if model.is_empty() {
        return Err(ApiError::BadRequest("model 不能为空".into()));
    }
    let allowed = {
        let routing = state.routing.load();
        let gids = state.user(&uid).map(|u| u.resolve_group_ids(&routing)).unwrap_or_default();
        let cards = routing.model_cards_union(&gids);
        cards.iter().any(|c| c.name == model)
    };
    if !allowed {
        return Err(ApiError::BadRequest("模型不存在或当前不可用".into()));
    }
    let hours = q.hours.unwrap_or(24).clamp(1, 168);
    let data = crate::reqlog::model_performance(&state.db, model, hours, state.tz_offset_secs as i64)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(data))
}

/// POST /portal/chat —— 门户对话客户端入口(JWT 鉴权,复用数据面管线)。
pub async fn chat(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<axum::response::Response, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let user = state.user(&uid).ok_or(ApiError::InvalidKey)?;
    // 门户对话走 JWT 鉴权,无 API Key,密钥维度记 None;门户入口不提供缓存逃生口。
    crate::handlers::run_chat(Arc::clone(&state), user, None, body, false).await
}

/// GET /portal/series?days= —— 当前用户最近 N 天每日消耗(曲线,默认 30,7~90)。
#[derive(Deserialize)]
pub struct SeriesDaysQuery {
    #[serde(default)]
    pub days: Option<u32>,
}

pub async fn series(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<SeriesDaysQuery>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let tz = state.config().defaults.tz_offset_hours;
    let days = q.days.unwrap_or(30).clamp(7, 90);
    let data = storage::user_daily_series(&state.db, uid, days as i64, tz)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "data": data })))
}

/// GET /portal/rewards —— 后台配置的奖励任务(仅启用)+ 我的申领记录。
pub async fn rewards(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let tasks = storage::list_reward_tasks(&state.db, true)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let claims = storage::list_user_reward_claims(&state.db, uid)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "tasks": tasks, "claims": claims })))
}

#[derive(Deserialize)]
pub struct ClaimReward {
    pub task_id: i64,
    #[serde(default)]
    pub evidence: Option<String>,
}

/// POST /portal/rewards —— 对某奖励任务提交申领,待后台人工审核。
pub async fn claim_reward(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ClaimReward>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let task = storage::get_reward_task(&state.db, body.task_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or_else(|| ApiError::BadRequest("奖励任务不存在".into()))?;
    if !task.enabled {
        return Err(ApiError::BadRequest("该奖励任务已下线".into()));
    }

    // 按任务的证明类型要求 evidence:截图 / 链接 / 文本;none 无需证明。
    let evidence = body.evidence.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match task.evidence_type.as_str() {
        "screenshot" if evidence.is_none() => return Err(ApiError::BadRequest("请上传截图以便审核".into())),
        "link" if evidence.is_none() => return Err(ApiError::BadRequest("请填写链接以便审核".into())),
        "text" if evidence.is_none() => return Err(ApiError::BadRequest("请填写申领内容".into())),
        _ => {}
    }
    if let Some(e) = evidence {
        // 截图以 base64 data URL 存入 evidence;限制大小,避免库膨胀(前端已压缩)。
        if e.len() > 8_000_000 {
            return Err(ApiError::BadRequest("提交内容过大,请压缩后重试".into()));
        }
        if task.evidence_type == "text" {
            let chars = e.chars().count();
            if chars < 10 {
                return Err(ApiError::BadRequest("内容太短,请至少写 10 个字".into()));
            }
            if chars > 5000 {
                return Err(ApiError::BadRequest("内容过长(最多 5000 字)".into()));
            }
        }
    }

    if storage::has_open_reward_claim(&state.db, uid, task.id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
    {
        return Err(ApiError::BadRequest("你已提交过该奖励申领,请勿重复提交".into()));
    }

    // 区间类任务申领时先记 0,通过时由管理员评定;固定类记任务额度。
    let reward_tokens = if task.variable { 0 } else { task.reward_tokens };
    let id = storage::create_reward_claim(&state.db, uid, task.id, evidence, reward_tokens)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({ "id": id, "status": 0, "reward_tokens": reward_tokens })))
}

/// GET /portal/usage?page=&page_size= —— 当前登录用户自己的用量(分页)。
pub async fn usage(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<UsageQuery>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let (page, page_size, offset) = normalize_page(q.page, q.page_size);
    let (rows, total) = storage::usage_rows_page(
        &state.db,
        Some(uid),
        page_size as i64,
        offset as i64,
        q.model.as_deref(),
        q.status,
        q.start,
        q.end,
    )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let summary = storage::usage_summary(&state.db, Some(uid), q.model.as_deref(), q.status, q.start, q.end)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(json!({
        "data": rows,
        "summary": summary,
        "page": page,
        "page_size": page_size,
        "total": total,
        "total_pages": total_pages(total, page_size),
    })))
}

// ======================== 套餐购买(支付对接预留) ========================

/// GET /portal/plans —— 可购买套餐列表(仅 enabled):门户「套餐充值」区展示用。
pub async fn portal_plans(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    portal_user(&state, &headers)?;
    let all = storage::list_plans(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let data: Vec<serde_json::Value> = all
        .into_iter()
        .filter(|p| p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false))
        .collect();
    Ok(Json(json!({ "data": data })))
}

/// GET /portal/payments/orders?limit= —— 当前用户的支付订单(倒序)。
///
/// 支付成功但额度没到账时,用户能提供的排查线索只有订单号,所以这个入口必须存在;
/// 平时也方便用户自己对账。**只返回本人订单**,不做任何跨用户查询。
pub async fn list_my_payment_orders(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<MyOrdersQuery>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let rows =
        storage::list_payment_orders_by_user(&state.db, &uid.to_string(), q.limit.unwrap_or(20))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    let data: Vec<Value> = rows
        .iter()
        .map(|o| {
            json!({
                "order_id": o.id,
                "plan_id": o.plan_id,
                "tokens": o.tokens,
                "amount_cents": o.amount_cents,
                "status": o.status,
                "trade_no": o.trade_no,
                "created_at": o.created_at,
                "paid_at": o.paid_at,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

#[derive(serde::Deserialize)]
pub struct MyOrdersQuery {
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(serde::Deserialize)]
pub struct PortalPaymentOrderBody {
    /// 充值目标套餐(当前门户自助充值仅支持套餐;充主余额走管理员充值)。
    pub plan_id: String,
    #[serde(default)]
    pub remark: String,
}

/// POST /portal/payments/orders —— 门户自助充值下单(支付对接预留扩展点)。
/// 金额/额度以套餐定义为准,前端不可传金额,防篡改。未接入渠道时统一回 501 语义的明确错误;
/// 接入后由 PaymentProvider 返回订单号与拉起支付凭据,套餐到账在渠道回调确认后执行。
pub async fn create_payment_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<PortalPaymentOrderBody>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let plan = storage::list_plans(&state.db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .into_iter()
        .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(body.plan_id.trim()))
        .ok_or_else(|| ApiError::BadRequest("套餐不存在".into()))?;
    if !plan.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(ApiError::BadRequest("该套餐已下架".into()));
    }
    // 购买上限预检:同一用户累计获取该套餐的次数(含已过期)达到上限则下单即拒,
    // 避免支付完成后才发现超限(发放回调处以 grant_plan_quota 的同规则兜底)。
    let limit = plan.get("purchase_limit").and_then(|v| v.as_i64()).unwrap_or(0);
    if limit > 0 {
        let count = storage::user_plan_purchase_count(&state.db, uid, body.plan_id.trim())
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if count >= limit {
            return Err(ApiError::BadRequest(format!("已达到该套餐的购买上限({limit} 次)")));
        }
    }
    let tokens = plan.get("token_quota").and_then(|v| v.as_i64()).unwrap_or(0);
    let amount = plan.get("price_cents").and_then(|v| v.as_i64()).unwrap_or(0);

    // 免费套餐(price_cents = 0)直接发放,不进支付渠道:渠道侧硬性要求金额 > 0,
    // 硬走只会让用户收到一句看不懂的「下单金额必须大于 0」,还不如当场发放。
    // note:购买上限在上面已预检,grant_plan_quota 的 enforce_limit 再兜一次底。
    if amount <= 0 {
        let bucket = storage::grant_plan_quota(&state.db, uid, body.plan_id.trim(), "free", true)
            .await
            .map_err(|e| ApiError::BadRequest(format!("免费套餐发放失败:{e}")))?;
        if let Some(u) = state.users.get(&uid) {
            let mut buckets = u.buckets();
            buckets.push(crate::state::PlanBucket {
                id: bucket["id"].as_str().unwrap_or_default().to_string(),
                plan_id: body.plan_id.trim().to_string(),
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
        return Ok(Json(json!({
            "free": true,
            "plan_id": body.plan_id.trim(),
            "bucket": bucket,
        })));
    }

    let cfg = state.config.load().payment.clone();
    let p = crate::payment::provider(&cfg);

    // ---- 先生成单号、先落库,最后才调渠道 ----
    // 用户付款后渠道回调可能先于任何前端请求到达;而渠道侧建好购买入口又无法撤销。
    // 所以"落库"必须发生在调渠道之前,否则落库失败时就只剩一条"已付款、查无订单"的孤儿交易。
    let order_id = crate::payment::new_order_id();
    let row = storage::PaymentOrderRow {
        id: order_id.clone(),
        provider: p.name().to_string(),
        user_id: uid.to_string(),
        plan_id: Some(body.plan_id.trim().to_string()),
        tokens,
        amount_cents: amount,
        status: "pending".to_string(),
        trade_no: None,
        created_at: now_secs(),
        paid_at: None,
    };
    storage::create_payment_order(&state.db, &row)
        .await
        .map_err(|e| ApiError::Internal(format!("支付订单落库失败: {e}")))?;

    let mut order = match p
        .create_order(crate::payment::PaymentOrderRequest {
            order_id: order_id.clone(),
            user_id: uid.to_string(),
            plan_id: Some(body.plan_id.trim().to_string()),
            tokens,
            amount_cents: amount,
            remark: if body.remark.is_empty() { format!("门户自助充值套餐 {}", plan.get("name").and_then(|v| v.as_str()).unwrap_or("")) } else { body.remark },
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            // 渠道没建成(套餐未上架、档位未配置、网络失败…):占位记录收成终态,
            // 避免它一直 pending 被 confirm/回调链路当成待发货订单。
            if let Err(mark) = storage::mark_payment_order_failed(&state.db, &order_id, None).await {
                tracing::warn!("[payment] 下单失败后把订单置 failed 也失败 id={order_id}: {mark}");
            }
            return Err(ApiError::NotImplemented(e.to_string()));
        }
    };
    // 以本地号为准,保证前端拿到的号与库里、与回调里的是同一个。
    order.order_id = order_id;

    Ok(Json(serde_json::to_value(order).unwrap_or_else(|_| json!({}))))
}

/// POST /portal/payments/orders/:id/confirm —— 主动确认订单是否已付款并发货。
///
/// 存在的理由:**不是所有渠道都有异步回调**。爱猹收这类权益式支付根本不推送支付
/// 结果,用户付款后由前端带着本地单号回来问一句"这笔到账了吗"。因此这条链路走的是
/// "渠道付款页 → 回到我们的门户 → 服务端向渠道查权益 → 发货",而不是"等回调"。
///
/// 三个不能省的点:
/// 1. **归属校验**:只能确认自己的订单,否则任何人拿别人的单号都能触发发货。
/// 2. **幂等**:并发/重试下靠 `mark_payment_order_paid` 的原子迁移做闸门,
///    与回调发货共用同一把锁,不会重复发额度。
/// 3. **金额以本地订单为准**:渠道侧只回答"有没有权益",不回金额,任何情况下
///    都不采信渠道报文里的数额。
pub async fn confirm_payment_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(order_id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let uid = portal_user(&state, &headers)?;
    let cfg = state.config.load().payment.clone();
    if !cfg.enabled {
        return Err(ApiError::NotImplemented("支付渠道未启用".into()));
    }
    let order = storage::get_payment_order(&state.db, &order_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        // 归属不符与不存在返回同一文案:不透露某个单号是否真实存在。
        .filter(|o| o.user_id == uid.to_string())
        .ok_or_else(|| ApiError::NotFound("订单不存在".into()))?;

    // 已发货的订单直接返回成功(幂等):前端可能轮询多次,也可能用户重复点确认。
    if order.status == "paid" {
        return Ok(Json(json!({
            "ok": true, "order_id": order.id, "paid": true, "credited": false, "duplicate": true
        })));
    }
    if order.status != "pending" {
        return Ok(Json(json!({
            "ok": false, "order_id": order.id, "paid": false, "status": order.status
        })));
    }

    let p = crate::payment::provider(&cfg);
    let paid = p
        .check_paid(crate::payment::PaymentCheck {
            order_id: order.id.clone(),
            user_id: order.user_id.clone(),
            plan_id: order.plan_id.clone(),
            amount_cents: order.amount_cents,
        })
        .await
        .map_err(|e| ApiError::BadRequest(format!("支付结果确认失败: {e}")))?;
    if !paid {
        // 用户跳收银台但没付完是最常见情况,不是错误:如实回 false 让前端继续展示购买入口。
        return Ok(Json(json!({
            "ok": true, "order_id": order.id, "paid": false, "credited": false
        })));
    }

    let first = storage::mark_payment_order_paid(&state.db, &order.id, None)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if !first {
        return Ok(Json(json!({
            "ok": true, "order_id": order.id, "paid": true, "credited": false, "duplicate": true
        })));
    }

    match crate::admin::credit_payment_order(&state, &order, &uid).await {
        Ok(detail) => {
            tracing::info!("[payment] 门户确认订单 {} 发货成功: {detail}", order.id);
            Ok(Json(json!({ "ok": true, "order_id": order.id, "paid": true, "credited": true })))
        }
        Err(e) => {
            let msg = e.to_string();
            if crate::admin::is_permanent_credit_failure(&msg) {
                let _ = storage::mark_payment_order_failed(&state.db, &order.id, None).await;
                tracing::error!("[payment] 门户确认发货失败(业务性,已置终态待人工处理): {msg}");
                return Err(ApiError::BadRequest(format!("发货失败: {msg}")));
            }
            // 主动确认没有"渠道重投"可用,退回 pending 让用户下次点確認还能拿到额度,
            // 否则这笔已付款就彻底丢了。
            let _ = storage::revert_payment_order_to_pending(&state.db, &order.id).await;
            tracing::error!("[payment] 门户确认发货失败(已退回 pending): {msg}");
            Err(ApiError::Internal(format!("发货失败,请重试: {msg}")))
        }
    }
}
