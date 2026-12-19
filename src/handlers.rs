use std::sync::Arc;

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    Json,
};
use futures::StreamExt;
use serde_json::{json, Value};
use tokio::sync::OwnedSemaphorePermit;

use crate::auth::authenticate;
use crate::config::ProviderKind;
use crate::error::ApiError;
use crate::state::{AppState, UpstreamKey, UsageEvent};
use crate::providers;
use crate::reqlog::{self, RequestAttempt};

/// 每次请求按组缓存一个槽位,跨组 failover 不重复占用同组名额。
type GroupSlots = std::collections::HashMap<i64, Option<OwnedSemaphorePermit>>;

/// 一次请求的链路追踪上下文;贯穿 run_chat/run_messages 及各响应函数,
/// 用于在拿到 tokens 后统一写 request_logs。
pub struct RunTrace {
    pub request_id: String,
    pub user_id: String,
    pub path: &'static str,
    pub requested_model: String,
    pub stream: bool,
    /// 计时基准:构造点处的 run_start(流式首块耗时的相对原点)。
    pub started: std::time::Instant,
    /// 流式:上游首个数据块到达时刻(相对 started,ms);非流式/语义缓存回放为 None。
    pub first_byte_ms: Option<u32>,
    /// resolve_all 的候选顺序(含权重)。
    pub candidates: Vec<RequestAttempt>,
    /// 每个候选的实际尝试结果(含 failover 链)。
    pub attempts: Vec<RequestAttempt>,
    pub final_kind: Option<String>,
    pub final_upstream_model: Option<String>,
    pub final_status: i32,
    /// 构造阶段记录的阶段性耗时（如响应头到达时间）；写入日志时以 `total_latency_ms()`
    /// 结算成「请求开始 → 成功/失败收口」的真实总耗时。
    pub latency_ms: u32,
    /// 请求体预览(截断到 body_preview_max_bytes)。
    pub req_preview: Option<String>,
    /// 响应体预览(非流式为完整 JSON 截断;流式为改写后 SSE 输出头部截断)。
    pub resp_preview: Option<String>,
}

impl RunTrace {
    /// 结算时刻的真实总耗时（毫秒）。流式/非流式在响应头阶段写入的 latency_ms 只是
    /// 首包耗时；必须在 emit_* 时重新用 started.elapsed() 结算，否则性能页会把 TFB
    /// 当成总耗时、把 TPS 算高数倍。取 max 兼容极少数提前赋值总耗时的路径。
    fn total_latency_ms(&self) -> u32 {
        let elapsed = self.started.elapsed().as_millis().min(u32::MAX as u128) as u32;
        self.latency_ms.max(elapsed)
    }

    /// 成功结算:补 tokens 后写日志。
    pub async fn emit_success(
        &self,
        state: &AppState,
        input: u32,
        output: u32,
        charged: i64,
    ) {
        let log = reqlog::RequestLog {
            request_id: self.request_id.clone(),
            user_id: self.user_id.clone(),
            path: self.path.to_string(),
            requested_model: self.requested_model.clone(),
            stream: self.stream,
            candidates: self.candidates.clone(),
            attempts: self.attempts.clone(),
            final_kind: self.final_kind.clone(),
            final_upstream_model: self.final_upstream_model.clone(),
            final_status: self.final_status,
            latency_ms: self.total_latency_ms(),
            input_tokens: input,
            output_tokens: output,
            charged_tokens: charged,
            first_byte_ms: self.first_byte_ms,
            ts: crate::storage::now_secs(),
            req_body: self.req_preview.clone(),
            resp_body: self.resp_preview.clone(),
        };
        let _ = state.request_log_tx.send(log).await;
    }

    /// 失败结算(无 tokens)。
    pub async fn emit_error(&self, state: &AppState, final_status: i32) {
        let log = reqlog::RequestLog {
            request_id: self.request_id.clone(),
            user_id: self.user_id.clone(),
            path: self.path.to_string(),
            requested_model: self.requested_model.clone(),
            stream: self.stream,
            candidates: self.candidates.clone(),
            attempts: self.attempts.clone(),
            final_kind: self.final_kind.clone(),
            final_upstream_model: self.final_upstream_model.clone(),
            final_status,
            latency_ms: self.total_latency_ms(),
            input_tokens: 0,
            output_tokens: 0,
            charged_tokens: 0,
            first_byte_ms: self.first_byte_ms,
            ts: crate::storage::now_secs(),
            req_body: self.req_preview.clone(),
            resp_body: self.resp_preview.clone(),
        };
        let _ = state.request_log_tx.send(log).await;
    }
}

/// 响应体预览:尊重 body_preview_max_bytes(0=关闭),UTF-8 边界安全截断。
fn resp_preview_of(state: &AppState, v: &Value) -> Option<String> {
    let max = state.config.load().logging.body_preview_max_bytes;
    if max == 0 {
        return None;
    }
    reqlog::body_preview(&serde_json::to_vec(v).unwrap_or_default(), max)
}

/// 流式响应预览累积器:抓取改写后下发的 SSE 字节头部,截断到 body_preview_max_bytes,
/// 结算时写入 request_logs.resp_body —— 让流式请求在调用日志里也能看到响应内容预览。
/// 与非流式的 resp_preview_of 同一配置开关(0=关闭);只存头部,不放大内存占用。
struct StreamPreview {
    buf: Vec<u8>,
    max: usize,
}

impl StreamPreview {
    fn new(state: &AppState) -> Self {
        Self { buf: Vec::new(), max: state.config.load().logging.body_preview_max_bytes }
    }

    fn push(&mut self, bytes: &[u8]) {
        if self.buf.len() < self.max {
            let take = (self.max - self.buf.len()).min(bytes.len());
            self.buf.extend_from_slice(&bytes[..take]);
        }
    }

    /// 结算:UTF-8 边界安全截断;未捕获到内容(关闭/空流)返回 None。
    fn finish(self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        reqlog::body_preview(&self.buf, self.max)
    }
}

/// 构造候选初始列表(weight 填充,status 未定)。
fn init_candidates(
    candidates: &[crate::routing::Resolved],
) -> Vec<RequestAttempt> {
    candidates
        .iter()
        .map(|r| reqlog::candidate_attempt(r.kind, &r.provider, &r.base_url, &r.upstream_model, r.weight))
        .collect()
}

/// 安全定价闸门:默认过滤掉无法确定输入/输出单价的候选。
/// 一个对外模型只要还有已定价的路由就继续服务;全部未定价则拒绝,避免真实调用被记成 0 成本。
fn filter_priced_candidates(
    routing: &crate::routing::Routing,
    candidates: Vec<crate::routing::Resolved>,
    allow_unpriced: bool,
) -> (Vec<crate::routing::Resolved>, usize) {
    if allow_unpriced {
        let n = candidates.len();
        return (candidates, n);
    }
    let before = candidates.len();
    let kept = candidates.into_iter().filter(|r| {
        routing.models.values()
            .find(|m| m.provider == r.provider && m.upstream_model == r.upstream_model)
            .map(|m| {
                let (i, o) = crate::pricing::resolve_prices(&m.upstream_model, m.input_price, m.output_price);
                i.is_some() && o.is_some()
            })
            .unwrap_or(false)
    }).collect::<Vec<_>>();
    let kept_n = kept.len();
    (kept, before.saturating_sub(kept_n))
}

/// 构造 X-Relay-* 透传头:命中供应商 + 请求 ID,便于客户端排障与命中验证。
fn relay_headers(provider: &str, request_id: &str) -> [(&'static str, String); 2] {
    [("x-relay-upstream", sanitize_header_value(provider)), ("x-relay-request-id", request_id.to_string())]
}

/// HeaderValue 只接受可见 ASCII;供应商名含中文等字符时回退 unknown(明细仍在请求日志)。
fn sanitize_header_value(v: &str) -> String {
    if axum::http::HeaderValue::from_str(v).is_ok() { v.to_string() } else { "unknown".to_string() }
}

fn apply_relay_headers(resp: &mut Response, hdrs: &[(&'static str, String)]) {
    for (name, val) in hdrs {
        if let Ok(hv) = axum::http::HeaderValue::from_str(val) {
            resp.headers_mut().insert(axum::http::header::HeaderName::from_static(name), hv);
        }
    }
}

pub async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

/// GET /v1/models —— 返回逻辑模型清单(OpenAI 格式)。
pub async fn list_models(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers)?;
    let routing = state.routing.load();
    let names = routing.model_names_union(&auth.user.resolve_group_ids(&routing));
    // 分级密钥管控:Key 被限制模型范围时,/v1/models 只返回白名单内的模型。
    let names: Vec<&String> = match &auth.key_scope {
        Some(allowed) => names.iter().filter(|n| allowed.iter().any(|a| a == *n)).collect(),
        None => names.iter().collect(),
    };
    let data: Vec<Value> = names
        .iter()
        .map(|n| json!({ "id": n, "object": "model", "owned_by": "relay" }))
        .collect();
    Ok(Json(json!({ "object": "list", "data": data })))
}

/// POST /v1/embeddings 对外单请求 input 条数上限:防止单请求放大上游成本。
const MAX_EMBEDDING_INPUTS: usize = 64;
/// 对外 embeddings 转发超时(秒);语义缓存旁路仍走 embed() 的 3s 短超时。
const EMBEDDING_TIMEOUT_SECS: u64 = 30;

/// POST /v1/embeddings —— OpenAI 兼容 embedding 转发(API Key 鉴权)。
/// 实际模型固定为网关配置的 embedding 服务;不计费(价格表无 embedding 项),照常记请求日志与指标。
pub async fn embeddings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match run_embeddings(&state, &headers, &body).await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    }
}

/// 解析 OpenAI embeddings 入参:input 支持 string | string[];空 / 超量 / 超长 / 非字符串均拒绝。
fn embed_inputs(v: &Value) -> Result<Vec<String>, ApiError> {
    let texts: Vec<String> = match v.get("input") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| ApiError::BadRequest("`input` 数组元素必须为字符串".into()))?,
        _ => return Err(ApiError::BadRequest("missing or invalid `input`".into())),
    };
    if texts.is_empty() || texts.iter().any(|t| t.trim().is_empty()) {
        return Err(ApiError::BadRequest("`input` 不能为空".into()));
    }
    if texts.len() > MAX_EMBEDDING_INPUTS {
        return Err(ApiError::BadRequest(format!("`input` 最多 {MAX_EMBEDDING_INPUTS} 条")));
    }
    for t in &texts {
        if t.chars().count() > crate::embedding::MAX_EMBED_CHARS {
            return Err(ApiError::BadRequest(format!(
                "单条 input 超过 {} 字符上限",
                crate::embedding::MAX_EMBED_CHARS
            )));
        }
    }
    Ok(texts)
}

async fn run_embeddings(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let req_start = std::time::Instant::now();
    let result = embeddings_inner(state, headers, body).await;
    match &result {
        Ok(_) => {
            state
                .record_metrics_request(None, crate::state::METRIC_STATUS_OK, req_start.elapsed())
                .await;
        }
        Err(_) => {
            state.record_metrics_request(None, 400, req_start.elapsed()).await;
        }
    }
    result
}

async fn embeddings_inner(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let auth = authenticate(state, headers)?;
    let user = auth.user;
    if user.available() <= 0 {
        return Err(ApiError::InsufficientBalance);
    }
    if !user.try_rpm() {
        return Err(ApiError::TooManyRequests);
    }
    let ec = state.config.load().embedding.clone();
    if !ec.service_ready() {
        return Err(ApiError::Unavailable("embedding 服务未配置".into()));
    }

    let v: Value = serde_json::from_slice(body)
        .map_err(|e| ApiError::BadRequest(format!("invalid JSON: {e}")))?;
    // model 字段按 OpenAI 规范必填;网关固定转发到配置的 embedding 模型,忽略其取值。
    if v.get("model").and_then(|m| m.as_str()).is_none() {
        return Err(ApiError::BadRequest("missing `model`".into()));
    }
    let texts = embed_inputs(&v)?;
    // 请求 ID 用完整 UUID(40 字符)。历史版本截取前 24 字符,恰好以第 4 段尾连字符结尾,
    // 前端看起来像"末尾多了个斜杠"——已修复,旧日志中的截断 ID 保持原样。
    let request_id = format!("req_{}", uuid::Uuid::new_v4());
    let req_preview = reqlog::body_preview(body, state.config.load().logging.body_preview_max_bytes);

    let mut trace = RunTrace {
        started: std::time::Instant::now(),
        first_byte_ms: None,
        request_id: request_id.clone(),
        user_id: user.id.to_string(),
        path: "embeddings",
        requested_model: ec.model.clone(),
        stream: false,
        candidates: Vec::new(),
        attempts: Vec::new(),
        final_kind: Some("embedding".into()),
        final_upstream_model: Some(ec.model.clone()),
        final_status: 200,
        latency_ms: 0,
        req_preview,
        resp_preview: None,
    };
    let started = std::time::Instant::now();
    match crate::embedding::embed_batch(
        &state.http,
        &ec.base_url,
        &ec.api_key,
        &ec.model,
        &texts,
        EMBEDDING_TIMEOUT_SECS,
    )
    .await
    {
        Ok(batch) => {
            trace.latency_ms = started.elapsed().as_millis() as u32;
            trace.emit_success(state, batch.prompt_tokens, 0, 0).await;
            let data: Vec<Value> = batch
                .vectors
                .iter()
                .enumerate()
                .map(|(i, e)| json!({ "object": "embedding", "index": i, "embedding": e }))
                .collect();
            Ok(Json(json!({
                "object": "list",
                "data": data,
                "model": ec.model,
                "usage": { "prompt_tokens": batch.prompt_tokens, "total_tokens": batch.prompt_tokens }
            }))
            .into_response())
        }
        Err(e) => {
            trace.latency_ms = started.elapsed().as_millis() as u32;
            trace.final_status = 503;
            trace.emit_error(state, 503).await;
            Err(ApiError::Unavailable(format!(
                "embedding 上游失败: {}",
                crate::error::sanitize_upstream_error(&e.to_string())
            )))
        }
    }
}

/// POST /v1/chat/completions —— OpenAI 兼容入口(API Key 鉴权)。
pub async fn chat_completions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = run_openai(state, headers, body).await;
    match result {
        Ok(r) => r,
        Err(e) => e.into_response(),
    }
}

/// L4 逃生口:请求头 `x-relay-cache-control: no-cache` 时跳过语义缓存读/写(不区分大小写)。
fn no_cache_requested(headers: &HeaderMap) -> bool {
    headers
        .get("x-relay-cache-control")
        .and_then(|v| v.to_str().ok())
        .map_or(false, |v| v.trim().eq_ignore_ascii_case("no-cache"))
}

async fn run_openai(
    state: Arc<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers)?;
    let req: Value = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("invalid json: {e}")))?;
    // 分级密钥管控:Key 被限制模型范围时校验请求模型。
    if let Some(m) = req.get("model").and_then(|m| m.as_str()) {
        auth.check_model(m)?;
    }
    let no_cache = no_cache_requested(&headers);
    run_chat(state, auth.user, Some(auth.key_id), req, no_cache).await
}

/// 入站校验:messages 必须为非空数组,stream/max_tokens 类型必须正确(双协议同规则)。
/// 无效请求直接 400,不再转发上游(避免白耗 failover 与上游 400 语义混淆)。
fn validate_chat_payload(req: &Value) -> Result<(), ApiError> {
    match req.get("messages") {
        None | Some(Value::Null) => {
            return Err(ApiError::BadRequest("missing `messages`".into()));
        }
        Some(Value::Array(a)) if a.is_empty() => {
            return Err(ApiError::BadRequest("`messages` 不能为空数组".into()));
        }
        Some(Value::Array(_)) => {}
        Some(_) => return Err(ApiError::BadRequest("`messages` 必须为数组".into())),
    }
    if let Some(s) = req.get("stream") {
        if !s.is_boolean() {
            return Err(ApiError::BadRequest("`stream` 必须为布尔值".into()));
        }
    }
    if let Some(mt) = req.get("max_tokens") {
        if !mt.is_u64() {
            return Err(ApiError::BadRequest("`max_tokens` 必须为正整数".into()));
        }
    }
    Ok(())
}

/// 数据面核心:对已鉴权的用户执行一次 chat 调用(路由 + 上游 + 计费 + 并发)。
/// 同时供 `/v1/chat/completions`(Key)与 `/portal/chat`(门户 JWT)复用;门户无密钥传 None。
pub async fn run_chat(
    state: Arc<AppState>,
    user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    req: Value,
    no_cache: bool,
) -> Result<Response, ApiError> {
    // 全局计时器:用于 catch-all 失败路径写指标(成功率 / RPS / 延迟)
    let req_start = std::time::Instant::now();
    // 请求体预览:跟随存储后端落库(SQLite/PG req_body 列 / ES 文档字段);body_preview_max_bytes=0 时不采集。
    let req_preview = reqlog::body_preview(&serde_json::to_vec(&req).unwrap_or_default(), state.config.load().logging.body_preview_max_bytes);
    // 请求正文权重:只在"上游一个 usage 都没回"时用于兜底估算(见 fill_missing_usage)。
    // 在这里算一次,避免每个候选 / 每轮重试重复遍历请求体。
    let req_weight = json_text_weight(&req);

    macro_rules! fail_global {
        () => {
            state
                .record_metrics_request(
                    None,
                    400,
                    req_start.elapsed(),
                )
                .await;
        };
    }

    if user.available() <= 0 {
        fail_global!();
        return Err(ApiError::InsufficientBalance);
    }
    if !user.try_rpm() || !user.tpm_ok() {
        fail_global!();
        return Err(ApiError::TooManyRequests);
    }
    match user.budget_status(state.tz_offset_secs as i64 / 3600) {
        crate::state::BudgetStatus::Ok => {}
        crate::state::BudgetStatus::DailyExhausted => {
            fail_global!();
            return Err(ApiError::BudgetExhausted("daily"));
        }
        crate::state::BudgetStatus::MonthlyExhausted => {
            fail_global!();
            return Err(ApiError::BudgetExhausted("monthly"));
        }
    }

    validate_chat_payload(&req)?;
    let model = req
        .get("model")
        .and_then(|m| m.as_str())
        .ok_or_else(|| ApiError::BadRequest("missing `model`".into()))?
        .to_string();
    let stream = req.get("stream").and_then(|s| s.as_bool()).unwrap_or(false);
    // 请求 ID 用完整 UUID(40 字符)。历史版本截取前 24 字符,恰好以第 4 段尾连字符结尾,
    // 前端看起来像"末尾多了个斜杠"——已修复,旧日志中的截断 ID 保持原样。
    let request_id = format!("req_{}", uuid::Uuid::new_v4());

    // 占用并发名额(RAII,流结束/出错自动释放);满员时排队等待
    // (默认 3s,可配 defaults.user_queue_wait_ms;0 = 立即拒绝旧行为)。
    let queue_wait = std::time::Duration::from_millis(state.config.load().defaults.user_queue_wait_ms);
    let guard = match user.acquire_with_wait(queue_wait).await {
        Some(g) => g,
        None => {
            fail_global!();
            return Err(ApiError::TooManyRequests);
        }
    };

    // 路由解析:两级寻址——先按用户组绑定的有序模型组(或回落用户直属组)选定组,
    // 再在组内按该组负载策略把对外模型名解析到全部候选上游。
    // failover:依次尝试每个候选(跨组按组优先级拼接);仅可重试错误(Unavailable)才切换到下一目标。
    let routing = state.routing.load();
    let candidates = match routing.resolve_priority(&user.resolve_group_ids(&routing), &model, &state.round_robin, &state.latency_p50, &state.provider_err, state.tz_offset_secs, None) {
        Ok(c) => c,
        Err(e) => {
            fail_global!();
            return Err(e);
        }
    };
    let (candidates, skipped_unpriced) = filter_priced_candidates(&routing, candidates, state.config().defaults.allow_unpriced_models);
    if skipped_unpriced > 0 {
        tracing::warn!("[billing] 模型 `{model}` 跳过 {skipped_unpriced} 条未定价候选;请在后台设置输入/输出单价");
    }
    if candidates.is_empty() {
        fail_global!();
        return Err(ApiError::BadRequest(format!("模型 `{model}` 尚未完成定价,暂不可用")));
    }
    let cand_init = init_candidates(&candidates);
    // failover 策略:fallback 关闭只试首个候选;max_retries 限制尝试候选数(0=不限)。
    let attempt_cap = state.config.load().defaults.attempt_cap(candidates.len());
    // 语义缓存:全局关/带 no-cache 逃生口/消息超阈值/非确定性请求(temperature>0 且无 seed)时整体跳过(不记 miss)。
    let cache_ok = {
        let cs = state.config.load().cache_semantic.clone();
        cs.enabled
            && !no_cache
            && crate::semantic_cache::eligible(&req, cs.multi_turn_max)
            && crate::semantic_cache::deterministic(&req)
    };
    let mut cache_missed = false;
    // L2 语义查找只做一次(首个未命中 candidate);输入文本循环外抽取一次复用。
    let mut l2_tried = false;
    let cache_embed_text = if cache_ok {
        crate::embedding::embed_text(&req)
    } else {
        None
    };
    let mut attempts: Vec<RequestAttempt> = Vec::new();
    let mut group_slots = GroupSlots::new();
    let run_start = std::time::Instant::now();
    let run_path: &'static str = "chat";
    let user_id_str = user.id.to_string();
    let mut final_kind: Option<String> = None;
    let mut final_upstream: Option<String> = None;
    let final_status: i32 = 200;
    for r in candidates.iter().take(attempt_cap) {
        if !group_slots.contains_key(&r.group_id) {
            let permit = match state.try_acquire_group(r.group_id) {
                Ok(p) => p,
                Err(()) => {
                    fail_global!();
                    let name = routing.group_names.get(&r.group_id).map(String::as_str).unwrap_or("未知");
                    return Err(ApiError::ConcurrencyLimit(format!("模型组并发已满: {name}")));
                }
            };
            group_slots.insert(r.group_id, permit);
        }
        let kind = r.kind;
        let (provider_name, base_url, api_key, upstream_model, multiplier) =
            (&r.provider, &r.base_url, r.api_key.as_deref(), &r.upstream_model, r.multiplier);

        // ---- 语义缓存查找:先于熔断/并发检查,命中即回放;L1 还需路由级 opt-in(cache_enabled) ----
        let cache_key = if cache_ok && r.cache_enabled {
            Some(crate::semantic_cache::make_key(
                run_path, &model, provider_name, upstream_model, stream, &req,
            ))
        } else {
            None
        };
        let embed_meta = cache_key.as_ref().map(|_| CacheEmbedMeta {
            model: model.clone(),
            provider: provider_name.clone(),
            embed_text: cache_embed_text.clone(),
        });
        if let Some(key) = cache_key.as_ref() {
            if let Some(entry) = state.semantic_cache.get(key) {
                state.semantic_cache.record_hit(crate::semantic_cache::HitRecord {
                    id: uuid::Uuid::new_v4().to_string(),
                    ts: crate::semantic_cache::now_secs(),
                    hit_type: "exact".into(),
                    similarity: None,
                    model: model.clone(),
                    provider: provider_name.clone(),
                    tokens_saved: (entry.input_tokens + entry.output_tokens) as u64,
                });
                state
                    .record_metrics_request(None, crate::state::METRIC_STATUS_OK, req_start.elapsed())
                    .await;
                // 命中扣费(L3):tokens 照实入日志,charged 按 路由倍率×用户倍率×折扣率 取整。
                let input = entry.input_tokens;
                let output = entry.output_tokens;
                let charged = crate::semantic_cache::cache_charged(
                    input, output, multiplier, user.bill_multiplier(),
                    state.config.load().cache_semantic.billing_ratio,
                );
                user.deduct(charged);
                user.record_tokens(input.saturating_add(output));
                let _ = state.usage_tx.send(UsageEvent {
                    user_id: user.id, key_id, cost_usd: 0.0,
                    bill_multiplier: multiplier * user.bill_multiplier(),
                    model: model.clone(),
                    provider: provider_name.clone(), upstream_model: upstream_model.clone(),
                    input_tokens: input, output_tokens: output, charged_tokens: charged, status: 200,
                    request_id: Some(request_id.clone()),
                }).await;
                let trace = RunTrace {
                    started: run_start,
                    first_byte_ms: None,
                    request_id: request_id.clone(),
                    user_id: user_id_str.clone(),
                    path: run_path,
                    requested_model: model.clone(),
                    stream,
                    candidates: cand_init.clone(),
                    attempts: Vec::new(),
                    final_kind: Some("cache".into()),
                    final_upstream_model: Some(upstream_model.clone()),
                    final_status: 200,
                    req_preview: req_preview.clone(),
                    resp_preview: None,
                    latency_ms: run_start.elapsed().as_millis() as u32,
                };
                trace.emit_success(&state, input, output, charged).await;
                return Ok(crate::semantic_cache::replay_response(entry, provider_name, &request_id, "exact"));
            }
            // L2 语义查找:相似度达阈值即免费回放(embedding 失败自动降级 miss)。
            if !l2_tried {
                l2_tried = true;
                if let Some(text) = cache_embed_text.as_ref() {
                    if let Some((entry, sim)) =
                        semantic_lookup(&state, &model, provider_name, text).await
                    {
                        state.semantic_cache.record_hit(crate::semantic_cache::HitRecord {
                            id: uuid::Uuid::new_v4().to_string(),
                            ts: crate::semantic_cache::now_secs(),
                            hit_type: "semantic".into(),
                            similarity: Some(sim),
                            model: model.clone(),
                            provider: provider_name.clone(),
                            tokens_saved: (entry.input_tokens + entry.output_tokens) as u64,
                        });
                        state
                            .record_metrics_request(None, crate::state::METRIC_STATUS_OK, req_start.elapsed())
                            .await;
                        // 命中扣费(L3):tokens 照实入日志,charged 按 路由倍率×用户倍率×折扣率 取整。
                        let input = entry.input_tokens;
                        let output = entry.output_tokens;
                        let charged = crate::semantic_cache::cache_charged(
                            input, output, multiplier, user.bill_multiplier(),
                            state.config.load().cache_semantic.billing_ratio,
                        );
                        user.deduct(charged);
                        user.record_tokens(input.saturating_add(output));
                        let _ = state.usage_tx.send(UsageEvent {
                            user_id: user.id, key_id, cost_usd: 0.0,
                            bill_multiplier: multiplier * user.bill_multiplier(),
                            model: model.clone(),
                            provider: provider_name.clone(), upstream_model: upstream_model.clone(),
                            input_tokens: input, output_tokens: output, charged_tokens: charged, status: 200,
                            request_id: Some(request_id.clone()),
                        }).await;
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(),
                            user_id: user_id_str.clone(),
                            path: run_path,
                            requested_model: model.clone(),
                            stream,
                            candidates: cand_init.clone(),
                            attempts: Vec::new(),
                            final_kind: Some("semantic".into()),
                            final_upstream_model: Some(upstream_model.clone()),
                            final_status: 200,
                            req_preview: req_preview.clone(),
                            resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        trace.emit_success(&state, input, output, charged).await;
                        return Ok(crate::semantic_cache::replay_response(entry, provider_name, &request_id, "semantic"));
                    }
                }
            }
            if !cache_missed {
                cache_missed = true;
                state.semantic_cache.record_miss();
            }
        }

        // ---- P2:熔断检查 ----
        let ukey = UpstreamKey::new(kind, base_url, api_key);
        if state.breaker_should_skip(&ukey).await {
            // 跳过的候选也留痕:kind="skipped" + 原因在 error(status=-1 前端渲染为跳过)。
            attempts.push(RequestAttempt {
                kind: "skipped".to_string(),
                provider: provider_name.clone(),
                base_url: base_url.clone(),
                upstream_model: upstream_model.clone(),
                weight: r.weight,
                status: -1,
                latency_ms: 0,
                error: "breaker open, skip".into(),
            });
            continue;
        }
        // ---- 上游并发槽:满员立即 429,permit 持有到请求/流结束自动释放 ----
        let slot = match state.try_acquire_upstream(ukey.clone(), provider_name) {
            Ok(s) => s,
            Err(()) => {
                fail_global!();
                return Err(ApiError::ConcurrencyLimit(format!("供应商并发已满: {provider_name}")));
            }
        };
        // ---- 指标计时器:用于请求成功率 / RPS / 延迟 ----
        let up_start = std::time::Instant::now();

        match kind {
            crate::config::ProviderKind::Openai => {
                let resp = providers::openai::chat_completions(
                    &state, base_url, api_key, upstream_model, req.clone(), stream, &r.headers,
                )
                .await;
                match resp {
                    Ok(resp) if stream => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some(match kind { ProviderKind::Openai => "openai".into(), ProviderKind::Anthropic => "anthropic".into() });
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(),
                            user_id: user_id_str.clone(),
                            path: run_path,
                            requested_model: model.clone(),
                            stream,
                            candidates: cand_init.clone(),
                            attempts: attempts.clone(),
                            final_kind: final_kind.clone(),
                            final_upstream_model: final_upstream.clone(),
                            final_status,
                            req_preview: req_preview.clone(),
                            resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return Ok(cache_wrap(state.clone(), stream_response(state.clone(), resp, guard, group_slots, slot, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, base_url.to_string(), api_key.map(|s| s.to_string()), req_weight, trace), cache_key, stream, embed_meta));
                    }
                    Ok(resp) => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some("openai".into());
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(),
                            user_id: user_id_str.clone(),
                            path: run_path,
                            requested_model: model.clone(),
                            stream,
                            candidates: cand_init.clone(),
                            attempts: attempts.clone(),
                            final_kind: final_kind.clone(),
                            final_upstream_model: final_upstream.clone(),
                            final_status,
                            req_preview: req_preview.clone(),
                            resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return non_stream_response(&state, resp, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, slot, kind, base_url, api_key, req_weight, trace).await.map(|r| cache_wrap(state.clone(), r, cache_key, stream, embed_meta));
                    }
                    Err(ApiError::Unavailable(e)) => {
                        let fail_cnt = state.breaker_unavailable(&ukey).await;
                        state.record_metrics_upstream_attempt(&ukey, crate::state::METRIC_STATUS_UNAVAILABLE, up_start.elapsed()).await;
                        state
                            .record_failure(&ukey, &model, "chat", &e.to_string(), fail_cnt)
                            .await;
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: crate::state::METRIC_STATUS_UNAVAILABLE as i32,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e,
                        });
                        continue;
                    }
                    Err(e) => {
                        // 非重试错误(4xx / 解析错 / 权限不足 ...):记 per-upstream + 全局 fail_other 后直接返回
                        state.record_metrics_request(Some(&ukey), 400, up_start.elapsed()).await;
                        state.breaker_neutral(&ukey).await;
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 400,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e.to_string(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id, user_id: user_id_str, path: run_path,
                            requested_model: model, stream,
                            candidates: cand_init, attempts,
                            final_kind, final_upstream_model: final_upstream,
                            final_status: 400, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        trace.emit_error(&state, 400).await;
                        return Err(e);
                    }
                }
            }
            crate::config::ProviderKind::Anthropic => {
                // OpenAI 入站 → Anthropic 上游:翻译请求 + 翻译响应。
                let abody = crate::translate::openai_to_anthropic(&req, upstream_model, stream);
                let resp = providers::anthropic::messages(&state, base_url, api_key, abody, &r.headers).await;
                match resp {
                    Ok(resp) if stream => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some("anthropic".into());
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(),
                            user_id: user_id_str.clone(),
                            path: run_path,
                            requested_model: model.clone(),
                            stream,
                            candidates: cand_init.clone(),
                            attempts: attempts.clone(),
                            final_kind: final_kind.clone(),
                            final_upstream_model: final_upstream.clone(),
                            final_status,
                            req_preview: req_preview.clone(),
                            resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return Ok(cache_wrap(state.clone(), anthropic_stream_response(state.clone(), resp, guard, group_slots, slot, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, base_url.to_string(), api_key.map(|s| s.to_string()), req_weight, trace), cache_key, stream, embed_meta));
                    }
                    Ok(resp) => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some("anthropic".into());
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(),
                            user_id: user_id_str.clone(),
                            path: run_path,
                            requested_model: model.clone(),
                            stream,
                            candidates: cand_init.clone(),
                            attempts: attempts.clone(),
                            final_kind: final_kind.clone(),
                            final_upstream_model: final_upstream.clone(),
                            final_status,
                            req_preview: req_preview.clone(),
                            resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return anthropic_nonstream_response(&state, resp, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, slot, base_url, api_key, req_weight, trace).await.map(|r| cache_wrap(state.clone(), r, cache_key, stream, embed_meta));
                    }
                    Err(ApiError::Unavailable(e)) => {
                        let fail_cnt = state.breaker_unavailable(&ukey).await;
                        state.record_metrics_upstream_attempt(&ukey, crate::state::METRIC_STATUS_UNAVAILABLE, up_start.elapsed()).await;
                        state
                            .record_failure(&ukey, &model, "chat", &e.to_string(), fail_cnt)
                            .await;
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: crate::state::METRIC_STATUS_UNAVAILABLE as i32,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e,
                        });
                        continue;
                    }
                    Err(e) => {
                        state.record_metrics_request(Some(&ukey), 400, up_start.elapsed()).await;
                        state.breaker_neutral(&ukey).await;
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 400,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e.to_string(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id, user_id: user_id_str, path: run_path,
                            requested_model: model, stream,
                            candidates: cand_init, attempts,
                            final_kind, final_upstream_model: final_upstream,
                            final_status: 400, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        trace.emit_error(&state, 400).await;
                        return Err(e);
                    }
                }
            }
        }
    }
    // 走完全部候选都没命中(空数组 / 全被熔断 / 全部 Unavailable 转移完 / 没写路由模型):
    fail_global!();
    let err = exhausted_error(&model, &attempts);
    let trace = RunTrace {
        started: run_start,
        first_byte_ms: None,
        request_id, user_id: user_id_str, path: run_path,
        requested_model: model.clone(), stream,
        candidates: cand_init, attempts,
        final_kind, final_upstream_model: final_upstream,
        final_status: crate::state::METRIC_STATUS_BAD_GATEWAY as i32,
        req_preview: req_preview.clone(),
        resp_preview: None,
        latency_ms: run_start.elapsed().as_millis() as u32,
    };
    trace.emit_error(&state, crate::state::METRIC_STATUS_BAD_GATEWAY as i32).await;
    Err(err)
}

/// 走完全部候选后的对外错误:有过真实尝试 → AllFailed(带脱敏末次错误);
/// 从未真正发起请求(无候选/全被熔断跳过,status 全为 -1) → NoTarget。
fn exhausted_error(model: &str, attempts: &[RequestAttempt]) -> ApiError {
    if attempts.is_empty() || attempts.iter().all(|a| a.status == -1) {
        return ApiError::NoTarget(model.to_string());
    }
    let last = attempts
        .iter()
        .rev()
        .find(|a| a.status != -1)
        .unwrap_or_else(|| attempts.last().expect("attempts 非空"));
    ApiError::AllFailed {
        model: model.to_string(),
        last_error: crate::error::sanitize_upstream_error(&last.error),
        last_status: last.status,
    }
}

#[allow(clippy::too_many_arguments)]
async fn anthropic_nonstream_response(
    state: &AppState,
    resp: reqwest::Response,
    model: String,
    provider_name: String,
    upstream_model: String,
    multiplier: f64,
    user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    _slot: Option<OwnedSemaphorePermit>,
    base_url: &str,
    api_key: Option<&str>,
    req_weight: u64,
    trace: RunTrace,
) -> Result<Response, ApiError> {
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let aresp: Value = resp.json().await.map_err(|e| ApiError::Upstream(e.to_string()))?;
    let obs_input = aresp.pointer("/usage/input_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let obs_output = aresp.pointer("/usage/output_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let (input, output, estimated) = fill_missing_usage(obs_input, obs_output, req_weight, anthropic_output_weight(&aresp));
    if estimated {
        tracing::warn!("[billing] Anthropic 非流式上游未返回完整 usage,已按字符估算 request_id={} input={} output={}", trace.request_id, input, output);
    }
    let charged = ((input as f64 + output as f64) * multiplier * user.bill_multiplier()).round() as i64;
    user.deduct(charged);
    user.record_tokens(input.saturating_add(output));

    let payload = crate::translate::anthropic_to_openai(&aresp, &model);
    let mut trace = trace;
    trace.resp_preview = resp_preview_of(state, &payload);
    let _ = state.usage_tx.send(UsageEvent {
        user_id: user.id, key_id, cost_usd: 0.0, bill_multiplier: multiplier * user.bill_multiplier(),
        model: model.clone(), provider: provider_name, upstream_model,
        input_tokens: input, output_tokens: output, charged_tokens: charged, status: 200,
        request_id: Some(trace.request_id.clone()),
    }).await;
    // 补记指标 tokens(Anthropic → OpenAI)
    let k = UpstreamKey::new(ProviderKind::Anthropic, base_url, api_key);
    state.record_metrics_tokens(Some(&k), input as u64, output as u64).await;
    trace.emit_success(state, input, output, charged).await;
    let mut out = Json(payload).into_response();
    apply_relay_headers(&mut out, &hdrs);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn anthropic_stream_response(
    state: Arc<AppState>,
    resp: reqwest::Response,
    guard: crate::state::ConcurrencyGuard,
    group_slots: GroupSlots,
    slot: Option<OwnedSemaphorePermit>,
    model: String,
    provider_name: String,
    upstream_model: String,
    multiplier: f64,
    user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    base_url: String,
    api_key: Option<String>,
    // 请求正文的估算权重(1/4 token),仅在上游不回 usage 时用于兜底计费。
    req_weight: u64,
    trace: RunTrace,
) -> Response {
    let user_id = user.id;
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    // 独立 task 承担上游读取 + Anthropic→OpenAI SSE 翻译 + 结算(与 stream_response 同理:
    // task 内代码保证执行完毕,不受客户端断开影响;客户端断开时 tx.send 返回 Err)。
    tokio::spawn(async move {
        let mut trace = trace;
        let _guard = guard;
        let _group_slots = group_slots;
        let _slot = slot; // 持有上游并发槽直到流结束
        let mut upstream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut input = 0u32;
        let mut output = 0u32;
        // 下行正文的估算权重:该协议即使 usage 缺失也要能量到输出量。
        let mut out_w: u64 = 0;
        let mut finish = "stop";
        let mut stream_ok = true;
        let id = format!("chatcmpl-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        // Anthropic content block index -> OpenAI tool_call index。
        let mut block_to_tool: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
        let mut next_tool = 0usize;
        let mut preview = StreamPreview::new(&state);

        // 起始 chunk:role。失败即客户端未消费,置位后跳过上游读取。
        let first = Bytes::from(oai_chunk(&id, &model, json!({"role":"assistant"}), None));
        preview.push(&first);
        let mut client_gone = tx.send(Ok(first)).await.is_err();

        // 下发一个 SSE chunk;客户端已断开时置位标志(外层循环检查后退出,
        // 当前 chunk 内残余行的下发失败无害,只是对已关闭 channel 的快速 no-op)。
        macro_rules! send {
            ($b:expr) => {{
                let b = $b;
                preview.push(b.as_ref());
                if tx.send(Ok(b)).await.is_err() {
                    client_gone = true;
                }
            }};
        }

        while !client_gone {
            let Some(item) = upstream.next().await else { break };
            match item {
                Ok(bytes) => {
                    if trace.first_byte_ms.is_none() {
                        trace.first_byte_ms = Some(trace.started.elapsed().as_millis() as u32);
                    }
                    buf.extend_from_slice(&bytes);
                    while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = buf.drain(..=pos).collect();
                        let line = String::from_utf8_lossy(&line);
                        let line = line.trim();
                        let Some(payload) = line.strip_prefix("data:") else { continue };
                        let payload = payload.trim();
                        if payload.is_empty() { continue; }
                        let Ok(ev) = serde_json::from_str::<Value>(payload) else { continue };
                        match ev.get("type").and_then(|t| t.as_str()) {
                            Some("message_start") => {
                                input = ev.pointer("/message/usage/input_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                            }
                            Some("content_block_start") => {
                                if ev.pointer("/content_block/type").and_then(|t| t.as_str()) == Some("tool_use") {
                                    let bidx = ev.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
                                    let tidx = next_tool; next_tool += 1;
                                    block_to_tool.insert(bidx, tidx);
                                    let tid = ev.pointer("/content_block/id").and_then(|v| v.as_str()).unwrap_or("");
                                    let name = ev.pointer("/content_block/name").and_then(|v| v.as_str()).unwrap_or("");
                                    let delta = json!({"tool_calls":[{"index":tidx,"id":tid,"type":"function","function":{"name":name,"arguments":""}}]});
                                    send!(Bytes::from(oai_chunk(&id, &model, delta, None)));
                                }
                            }
                            Some("content_block_delta") => {
                                match ev.pointer("/delta/type").and_then(|t| t.as_str()) {
                                    Some("text_delta") => {
                                        if let Some(text) = ev.pointer("/delta/thinking").and_then(|v| v.as_str()) {
                                            out_w += text_weight(text);
                                            send!(Bytes::from(oai_chunk(&id, &model, json!({"reasoning_content": text}), None)));
                                        }
                                        if let Some(text) = ev.pointer("/delta/text").and_then(|v| v.as_str()) {
                                            out_w += text_weight(text);
                                            send!(Bytes::from(oai_chunk(&id, &model, json!({"content": text}), None)));
                                        }
                                    }
                                    // Anthropic 扩展思考 → OpenAI reasoning_content。
                                    Some("thinking_delta") => {
                                        if let Some(t) = ev.pointer("/delta/thinking").and_then(|v| v.as_str()) {
                                            out_w += text_weight(t);
                                            send!(Bytes::from(oai_chunk(&id, &model, json!({"reasoning_content": t}), None)));
                                        }
                                    }
                                    Some("input_json_delta") => {
                                        let bidx = ev.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
                                        let tidx = block_to_tool.get(&bidx).copied().unwrap_or(0);
                                        let pj = ev.pointer("/delta/partial_json").and_then(|v| v.as_str()).unwrap_or("");
                                        let delta = json!({"tool_calls":[{"index":tidx,"function":{"arguments":pj}}]});
                                        send!(Bytes::from(oai_chunk(&id, &model, delta, None)));
                                    }
                                    _ => {}
                                }
                            }
                            Some("message_delta") => {
                                if let Some(sr) = ev.pointer("/delta/stop_reason").and_then(|v| v.as_str()) {
                                    finish = crate::translate::map_stop_reason(Some(sr));
                                }
                                if let Some(o) = ev.pointer("/usage/output_tokens").and_then(|v| v.as_u64()) {
                                    output = o as u32;
                                }
                            }
                            Some("message_stop") => {
                                send!(Bytes::from(oai_chunk(&id, &model, json!({}), Some(finish))));
                                send!(Bytes::from(Bytes::from_static(b"data: [DONE]\n\n")));
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => {
                    stream_ok = false;
                    let _ = tx
                        .send(Err(std::io::Error::new(std::io::ErrorKind::Other, e.to_string())))
                        .await;
                    break;
                }
            }
        }
        // 起始 chunk:role(放在循环前后不影响语义,挪到连接建立后第一发)。
        // 尽早关闭上游连接(客户端已断开时不浪费上游流量)。
        drop(upstream);
        trace.resp_preview = preview.finish();

        // ---- 结算(task 内,保证执行) ----
        // Anthropic 官方一定回 usage,但兼容实现可能省略:缺失时同样按正文估算。
        let (input, output, estimated) = fill_missing_usage(input, output, req_weight, out_w);
        if estimated {
            tracing::warn!(
                "[billing] Anthropic 上游未返回完整 usage,已按字符估算 request_id={} input={} output={}",
                trace.request_id, input, output
            );
        }
        let charged = ((input as f64 + output as f64) * multiplier * user.bill_multiplier()).round() as i64;
        user.deduct(charged);
        user.record_tokens(input.saturating_add(output));
        let status = if client_gone {
            crate::state::METRIC_STATUS_CLIENT_CLOSED
        } else if stream_ok {
            200u16
        } else {
            crate::state::METRIC_STATUS_UNAVAILABLE
        };
        let _ = state.usage_tx.send(UsageEvent {
            user_id, key_id, cost_usd: 0.0, bill_multiplier: multiplier * user.bill_multiplier(),
            model, provider: provider_name, upstream_model,
            input_tokens: input, output_tokens: output, charged_tokens: charged, status,
            request_id: Some(trace.request_id.clone()),
        }).await;
        // 补记指标 tokens(Anthropic stream → OpenAI SSE)
        let k = UpstreamKey::new(ProviderKind::Anthropic, &base_url, api_key.as_deref());
        state.record_metrics_tokens(Some(&k), input as u64, output as u64).await;
        if client_gone {
            // 客户端中途断开:已产出 tokens 照常计费,审计日志记 499,不算上游故障(不动熔断)。
            trace.emit_error(&state, crate::state::METRIC_STATUS_CLIENT_CLOSED as i32).await;
        } else if stream_ok {
            trace.emit_success(&state, input, output, charged).await;
        } else {
            // 中途断流:按失败收口并让熔断感知,不再虚记成功。
            state.breaker_unavailable(&k).await;
            // 失败也要进指标桶:失败率快照(provider_err)的数据源,否则智能策略看不到「爱中途断流」的上游。
            // 与重试尝试失败同口径:只写上游分桶(全局仍按一次请求计),失败延迟不进 P50 样本。
            state
                .record_metrics_upstream_attempt(&k, crate::state::METRIC_STATUS_UNAVAILABLE, trace.started.elapsed())
                .await;
            trace.emit_error(&state, crate::state::METRIC_STATUS_UNAVAILABLE as i32).await;
        }
    });
    // 起始 chunk:role(task 发出,断流感知覆盖全链路)。
    // 外层生成器只做 rx → Stream 的桥接,drop 无副作用。
    let s = async_stream::stream! {
        let mut rx = rx;
        while let Some(item) = rx.recv().await {
            yield item;
        }
    };

    let mut resp = sse_response(s);
    apply_relay_headers(&mut resp, &hdrs);
    resp
}

// ================== Anthropic 入站 /v1/messages ==================

/// POST /v1/messages —— Anthropic 兼容入口(API Key 鉴权)。
pub async fn messages(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = run_anthropic(state, headers, body).await;
    match result {
        Ok(r) => r,
        Err(e) => e.into_anthropic_response(),
    }
}

async fn run_anthropic(
    state: Arc<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers)?;
    let req: Value = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("invalid json: {e}")))?;
    // 分级密钥管控:Key 被限制模型范围时校验请求模型。
    if let Some(m) = req.get("model").and_then(|m| m.as_str()) {
        auth.check_model(m)?;
    }
    let no_cache = no_cache_requested(&headers);
    run_messages(state, auth.user, Some(auth.key_id), req, no_cache).await
}

/// Anthropic 入站核心:路由 + 上游(Anthropic 直通 / OpenAI 翻译)+ 计费。
pub async fn run_messages(
    state: Arc<AppState>,
    user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    req: Value,
    no_cache: bool,
) -> Result<Response, ApiError> {
    let req_start = std::time::Instant::now();
    // 请求体预览:跟随存储后端落库(SQLite/PG req_body 列 / ES 文档字段);body_preview_max_bytes=0 时不采集。
    let req_preview = reqlog::body_preview(&serde_json::to_vec(&req).unwrap_or_default(), state.config.load().logging.body_preview_max_bytes);
    let req_weight = json_text_weight(&req);
    macro_rules! fail_global {
        () => {
            state
                .record_metrics_request(
                    None,
                    400,
                    req_start.elapsed(),
                )
                .await;
        };
    }

    if user.available() <= 0 {
        fail_global!();
        return Err(ApiError::InsufficientBalance);
    }
    if !user.try_rpm() || !user.tpm_ok() {
        fail_global!();
        return Err(ApiError::TooManyRequests);
    }
    match user.budget_status(state.tz_offset_secs as i64 / 3600) {
        crate::state::BudgetStatus::Ok => {}
        crate::state::BudgetStatus::DailyExhausted => {
            fail_global!();
            return Err(ApiError::BudgetExhausted("daily"));
        }
        crate::state::BudgetStatus::MonthlyExhausted => {
            fail_global!();
            return Err(ApiError::BudgetExhausted("monthly"));
        }
    }
    validate_chat_payload(&req)?;
    let model = req
        .get("model")
        .and_then(|m| m.as_str())
        .ok_or_else(|| ApiError::BadRequest("missing `model`".into()))?
        .to_string();
    let stream = req.get("stream").and_then(|s| s.as_bool()).unwrap_or(false);
    // 同 chat 入口:满员排队等待(默认 3s),超时报 429。
    let queue_wait = std::time::Duration::from_millis(state.config.load().defaults.user_queue_wait_ms);
    let guard = match user.acquire_with_wait(queue_wait).await {
        Some(g) => g,
        None => { fail_global!(); return Err(ApiError::TooManyRequests); }
    };

    // 两级寻址:先按用户组绑定的有序模型组(或回落用户直属组)选定组,再在组内按该组负载策略解析候选。
    let routing = state.routing.load();
    let candidates = match routing.resolve_priority(&user.resolve_group_ids(&routing), &model, &state.round_robin, &state.latency_p50, &state.provider_err, state.tz_offset_secs, None) {
        Ok(c) => c,
        Err(e) => { fail_global!(); return Err(e); }
    };
    let (candidates, skipped_unpriced) = filter_priced_candidates(&routing, candidates, state.config().defaults.allow_unpriced_models);
    if skipped_unpriced > 0 {
        tracing::warn!("[billing] 模型 `{model}` 跳过 {skipped_unpriced} 条未定价候选;请在后台设置输入/输出单价");
    }
    if candidates.is_empty() {
        fail_global!();
        return Err(ApiError::BadRequest(format!("模型 `{model}` 尚未完成定价,暂不可用")));
    }
    // 请求 ID 用完整 UUID(40 字符)。历史版本截取前 24 字符,恰好以第 4 段尾连字符结尾,
    // 前端看起来像"末尾多了个斜杠"——已修复,旧日志中的截断 ID 保持原样。
    let request_id = format!("req_{}", uuid::Uuid::new_v4());
    let cand_init = init_candidates(&candidates);
    // failover 策略:fallback 关闭只试首个候选;max_retries 限制尝试候选数(0=不限)。
    let attempt_cap = state.config.load().defaults.attempt_cap(candidates.len());
    // 语义缓存:全局关/带 no-cache 逃生口/消息超阈值/非确定性请求(temperature>0 且无 seed)时整体跳过(不记 miss)。
    let cache_ok = {
        let cs = state.config.load().cache_semantic.clone();
        cs.enabled
            && !no_cache
            && crate::semantic_cache::eligible(&req, cs.multi_turn_max)
            && crate::semantic_cache::deterministic(&req)
    };
    let mut cache_missed = false;
    // L2 语义查找只做一次(首个未命中 candidate);输入文本循环外抽取一次复用。
    let mut l2_tried = false;
    let cache_embed_text = if cache_ok {
        crate::embedding::embed_text(&req)
    } else {
        None
    };
    let mut attempts: Vec<RequestAttempt> = Vec::new();
    let mut group_slots = GroupSlots::new();
    let run_start = std::time::Instant::now();
    let run_path: &'static str = "messages";
    let user_id_str = user.id.to_string();
    let mut final_kind: Option<String> = None;
    let mut final_upstream: Option<String> = None;
    let final_status: i32 = 200;
    for r in candidates.iter().take(attempt_cap) {
        if !group_slots.contains_key(&r.group_id) {
            let permit = match state.try_acquire_group(r.group_id) {
                Ok(p) => p,
                Err(()) => {
                    fail_global!();
                    let name = routing.group_names.get(&r.group_id).map(String::as_str).unwrap_or("未知");
                    return Err(ApiError::ConcurrencyLimit(format!("模型组并发已满: {name}")));
                }
            };
            group_slots.insert(r.group_id, permit);
        }
        let kind = r.kind;
        let (provider_name, base_url, api_key, upstream_model, multiplier) =
            (&r.provider, &r.base_url, r.api_key.as_deref(), &r.upstream_model, r.multiplier);

        // ---- 语义缓存查找:先于熔断/并发检查,命中即回放;L1 还需路由级 opt-in(cache_enabled) ----
        let cache_key = if cache_ok && r.cache_enabled {
            Some(crate::semantic_cache::make_key(
                run_path, &model, provider_name, upstream_model, stream, &req,
            ))
        } else {
            None
        };
        let embed_meta = cache_key.as_ref().map(|_| CacheEmbedMeta {
            model: model.clone(),
            provider: provider_name.clone(),
            embed_text: cache_embed_text.clone(),
        });
        if let Some(key) = cache_key.as_ref() {
            if let Some(entry) = state.semantic_cache.get(key) {
                state.semantic_cache.record_hit(crate::semantic_cache::HitRecord {
                    id: uuid::Uuid::new_v4().to_string(),
                    ts: crate::semantic_cache::now_secs(),
                    hit_type: "exact".into(),
                    similarity: None,
                    model: model.clone(),
                    provider: provider_name.clone(),
                    tokens_saved: (entry.input_tokens + entry.output_tokens) as u64,
                });
                state
                    .record_metrics_request(None, crate::state::METRIC_STATUS_OK, req_start.elapsed())
                    .await;
                // 命中扣费(L3):tokens 照实入日志,charged 按 路由倍率×用户倍率×折扣率 取整。
                let input = entry.input_tokens;
                let output = entry.output_tokens;
                let charged = crate::semantic_cache::cache_charged(
                    input, output, multiplier, user.bill_multiplier(),
                    state.config.load().cache_semantic.billing_ratio,
                );
                user.deduct(charged);
                user.record_tokens(input.saturating_add(output));
                let _ = state.usage_tx.send(UsageEvent {
                    user_id: user.id, key_id, cost_usd: 0.0,
                    bill_multiplier: multiplier * user.bill_multiplier(),
                    model: model.clone(),
                    provider: provider_name.clone(), upstream_model: upstream_model.clone(),
                    input_tokens: input, output_tokens: output, charged_tokens: charged, status: 200,
                    request_id: Some(request_id.clone()),
                }).await;
                let trace = RunTrace {
                    started: run_start,
                    first_byte_ms: None,
                    request_id: request_id.clone(),
                    user_id: user_id_str.clone(),
                    path: run_path,
                    requested_model: model.clone(),
                    stream,
                    candidates: cand_init.clone(),
                    attempts: Vec::new(),
                    final_kind: Some("cache".into()),
                    final_upstream_model: Some(upstream_model.clone()),
                    final_status: 200,
                    req_preview: req_preview.clone(),
                    resp_preview: None,
                    latency_ms: run_start.elapsed().as_millis() as u32,
                };
                trace.emit_success(&state, input, output, charged).await;
                return Ok(crate::semantic_cache::replay_response(entry, provider_name, &request_id, "exact"));
            }
            // L2 语义查找:相似度达阈值即免费回放(embedding 失败自动降级 miss)。
            if !l2_tried {
                l2_tried = true;
                if let Some(text) = cache_embed_text.as_ref() {
                    if let Some((entry, sim)) =
                        semantic_lookup(&state, &model, provider_name, text).await
                    {
                        state.semantic_cache.record_hit(crate::semantic_cache::HitRecord {
                            id: uuid::Uuid::new_v4().to_string(),
                            ts: crate::semantic_cache::now_secs(),
                            hit_type: "semantic".into(),
                            similarity: Some(sim),
                            model: model.clone(),
                            provider: provider_name.clone(),
                            tokens_saved: (entry.input_tokens + entry.output_tokens) as u64,
                        });
                        state
                            .record_metrics_request(None, crate::state::METRIC_STATUS_OK, req_start.elapsed())
                            .await;
                        // 命中扣费(L3):tokens 照实入日志,charged 按 路由倍率×用户倍率×折扣率 取整。
                        let input = entry.input_tokens;
                        let output = entry.output_tokens;
                        let charged = crate::semantic_cache::cache_charged(
                            input, output, multiplier, user.bill_multiplier(),
                            state.config.load().cache_semantic.billing_ratio,
                        );
                        user.deduct(charged);
                        user.record_tokens(input.saturating_add(output));
                        let _ = state.usage_tx.send(UsageEvent {
                            user_id: user.id, key_id, cost_usd: 0.0,
                            bill_multiplier: multiplier * user.bill_multiplier(),
                            model: model.clone(),
                            provider: provider_name.clone(), upstream_model: upstream_model.clone(),
                            input_tokens: input, output_tokens: output, charged_tokens: charged, status: 200,
                            request_id: Some(request_id.clone()),
                        }).await;
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(),
                            user_id: user_id_str.clone(),
                            path: run_path,
                            requested_model: model.clone(),
                            stream,
                            candidates: cand_init.clone(),
                            attempts: Vec::new(),
                            final_kind: Some("semantic".into()),
                            final_upstream_model: Some(upstream_model.clone()),
                            final_status: 200,
                            req_preview: req_preview.clone(),
                            resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        trace.emit_success(&state, input, output, charged).await;
                        return Ok(crate::semantic_cache::replay_response(entry, provider_name, &request_id, "semantic"));
                    }
                }
            }
            if !cache_missed {
                cache_missed = true;
                state.semantic_cache.record_miss();
            }
        }

        // ---- P2:熔断检查 ----
        let ukey = UpstreamKey::new(kind, base_url, api_key);
        if state.breaker_should_skip(&ukey).await {
            // 跳过的候选也留痕:kind="skipped" + 原因在 error(status=-1 前端渲染为跳过)。
            attempts.push(RequestAttempt {
                kind: "skipped".to_string(),
                provider: provider_name.clone(),
                base_url: base_url.clone(),
                upstream_model: upstream_model.clone(),
                weight: r.weight,
                status: -1,
                latency_ms: 0,
                error: "breaker open, skip".into(),
            });
            continue;
        }
        // ---- 上游并发槽:满员立即 429,RAII 在请求/流结束自动归还 ----
        let slot = match state.try_acquire_upstream(ukey.clone(), provider_name) {
            Ok(s) => s,
            Err(()) => {
                fail_global!();
                return Err(ApiError::ConcurrencyLimit(format!("供应商并发已满: {provider_name}")));
            }
        };
        // ---- 指标计时器 ----
        let up_start = std::time::Instant::now();

        match kind {
            crate::config::ProviderKind::Anthropic => {
                let mut areq = req.clone();
                areq["model"] = json!(upstream_model);
                let resp = providers::anthropic::messages(&state, base_url, api_key, areq, &r.headers).await;
                match resp {
                    Ok(resp) if stream => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some("anthropic".into());
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(), user_id: user_id_str.clone(), path: run_path,
                            requested_model: model.clone(), stream,
                            candidates: cand_init.clone(), attempts: attempts.clone(),
                            final_kind: final_kind.clone(), final_upstream_model: final_upstream.clone(),
                            final_status, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return Ok(cache_wrap(state.clone(), anthropic_passthrough_stream(state.clone(), resp, guard, group_slots, slot, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, base_url.to_string(), api_key.map(|s| s.to_string()), req_weight, trace), cache_key, stream, embed_meta));
                    }
                    Ok(resp) => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some("anthropic".into());
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(), user_id: user_id_str.clone(), path: run_path,
                            requested_model: model.clone(), stream,
                            candidates: cand_init.clone(), attempts: attempts.clone(),
                            final_kind: final_kind.clone(), final_upstream_model: final_upstream.clone(),
                            final_status, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return anthropic_passthrough_nonstream(&state, resp, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, slot, base_url, api_key, req_weight, trace).await.map(|r| cache_wrap(state.clone(), r, cache_key, stream, embed_meta));
                    }
                    Err(ApiError::Unavailable(e)) => {
                        let fail_cnt = state.breaker_unavailable(&ukey).await;
                        state.record_metrics_upstream_attempt(&ukey, crate::state::METRIC_STATUS_UNAVAILABLE, up_start.elapsed()).await;
                        state
                            .record_failure(&ukey, &model, "messages", &e.to_string(), fail_cnt)
                            .await;
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: crate::state::METRIC_STATUS_UNAVAILABLE as i32,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e,
                        });
                        continue;
                    }
                    Err(e) => {
                        state.record_metrics_request(Some(&ukey), 400, up_start.elapsed()).await;
                        state.breaker_neutral(&ukey).await;
                        attempts.push(RequestAttempt {
                            kind: "anthropic".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 400,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e.to_string(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id, user_id: user_id_str, path: run_path,
                            requested_model: model, stream,
                            candidates: cand_init, attempts,
                            final_kind, final_upstream_model: final_upstream,
                            final_status: 400, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        trace.emit_error(&state, 400).await;
                        return Err(e);
                    }
                }
            }
            crate::config::ProviderKind::Openai => {
                let obody = crate::translate::anthropic_to_openai_request(&req, upstream_model, stream);
                let resp = providers::openai::chat_completions(&state, base_url, api_key, upstream_model, obody, stream, &r.headers).await;
                match resp {
                    Ok(resp) if stream => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some("openai".into());
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(), user_id: user_id_str.clone(), path: run_path,
                            requested_model: model.clone(), stream,
                            candidates: cand_init.clone(), attempts: attempts.clone(),
                            final_kind: final_kind.clone(), final_upstream_model: final_upstream.clone(),
                            final_status, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return Ok(cache_wrap(state.clone(), messages_openai_stream(state.clone(), resp, guard, group_slots, slot, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, kind, base_url.to_string(), api_key.map(|s| s.to_string()), req_weight, trace), cache_key, stream, embed_meta));
                    }
                    Ok(resp) => {
                        state.breaker_success(&ukey).await;
                        state.record_metrics_request(Some(&ukey), crate::state::METRIC_STATUS_OK, up_start.elapsed()).await;
                        final_kind = Some("openai".into());
                        final_upstream = Some(upstream_model.clone());
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 200,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: String::new(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id: request_id.clone(), user_id: user_id_str.clone(), path: run_path,
                            requested_model: model.clone(), stream,
                            candidates: cand_init.clone(), attempts: attempts.clone(),
                            final_kind: final_kind.clone(), final_upstream_model: final_upstream.clone(),
                            final_status, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        return messages_openai_nonstream(&state, resp, model.clone(), provider_name.clone(), upstream_model.clone(), multiplier, user.clone(), key_id, slot, kind, base_url, api_key, req_weight, trace).await.map(|r| cache_wrap(state.clone(), r, cache_key, stream, embed_meta));
                    }
                    Err(ApiError::Unavailable(e)) => {
                        let fail_cnt = state.breaker_unavailable(&ukey).await;
                        state.record_metrics_upstream_attempt(&ukey, crate::state::METRIC_STATUS_UNAVAILABLE, up_start.elapsed()).await;
                        state
                            .record_failure(&ukey, &model, "messages", &e.to_string(), fail_cnt)
                            .await;
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: crate::state::METRIC_STATUS_UNAVAILABLE as i32,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e,
                        });
                        continue;
                    }
                    Err(e) => {
                        state.record_metrics_request(Some(&ukey), 400, up_start.elapsed()).await;
                        state.breaker_neutral(&ukey).await;
                        attempts.push(RequestAttempt {
                            kind: "openai".into(),
                            provider: provider_name.clone(),
                            base_url: base_url.clone(),
                            upstream_model: upstream_model.clone(),
                            weight: r.weight,
                            status: 400,
                            latency_ms: up_start.elapsed().as_millis() as u32,
                            error: e.to_string(),
                        });
                        let trace = RunTrace {
                            started: run_start,
                            first_byte_ms: None,
                            request_id, user_id: user_id_str, path: run_path,
                            requested_model: model, stream,
                            candidates: cand_init, attempts,
                            final_kind, final_upstream_model: final_upstream,
                            final_status: 400, req_preview: req_preview.clone(), resp_preview: None,
                            latency_ms: run_start.elapsed().as_millis() as u32,
                        };
                        trace.emit_error(&state, 400).await;
                        return Err(e);
                    }
                }
            }
        }
    }
    fail_global!();
    let err = exhausted_error(&model, &attempts);
    let trace = RunTrace {
        started: run_start,
        first_byte_ms: None,
        request_id, user_id: user_id_str, path: run_path,
        requested_model: model.clone(), stream,
        candidates: cand_init, attempts,
        final_kind, final_upstream_model: final_upstream,
        final_status: crate::state::METRIC_STATUS_BAD_GATEWAY as i32,
        req_preview: req_preview.clone(),
        resp_preview: None,
        latency_ms: run_start.elapsed().as_millis() as u32,
    };
    trace.emit_error(&state, crate::state::METRIC_STATUS_BAD_GATEWAY as i32).await;
    Err(err)
}

/// 计费 + 用量事件 + 补记指标 tokens(不增加 req 计数 / 不影响成功率与延迟)。
#[allow(clippy::too_many_arguments)]
async fn anth_charge(
    state: &AppState,
    user: &Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    input: u32,
    output: u32,
    multiplier: f64,
    model: String,
    provider: String,
    upstream: String,
    kind: ProviderKind,
    base_url: &str,
    api_key: Option<&str>,
    request_id: Option<String>,
    // 客户端是否在流结束前断开。非流式路径恒为 false;流式路径为 true 时记 499:
    // 已产出 tokens 照常计费,但不算成功(也不触发熔断——不是上游的错)。
    client_gone: bool,
    trace: RunTrace,
) {
    let charged = ((input as f64 + output as f64) * multiplier * user.bill_multiplier()).round() as i64;
    user.deduct(charged);
    user.record_tokens(input.saturating_add(output));
    let tx = state.usage_tx.clone();
    let status = if client_gone { crate::state::METRIC_STATUS_CLIENT_CLOSED } else { 200 };
    let ev = UsageEvent { user_id: user.id, key_id, cost_usd: 0.0, bill_multiplier: multiplier * user.bill_multiplier(), model, provider, upstream_model: upstream, input_tokens: input, output_tokens: output, charged_tokens: charged, status, request_id };
    tokio::spawn(async move { let _ = tx.send(ev).await; });
    // 补记 token 指标:上游分桶 + 全局
    let k = UpstreamKey::new(kind, base_url, api_key);
    state.record_metrics_tokens(Some(&k), input as u64, output as u64).await;
    if client_gone {
        trace.emit_error(state, crate::state::METRIC_STATUS_CLIENT_CLOSED as i32).await;
    } else {
        trace.emit_success(state, input, output, charged).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn anthropic_passthrough_nonstream(
    state: &AppState, resp: reqwest::Response, model: String, provider_name: String,
    upstream_model: String, multiplier: f64, user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    _slot: Option<OwnedSemaphorePermit>,
    base_url: &str,
    api_key: Option<&str>,
    req_weight: u64,
    trace: RunTrace,
) -> Result<Response, ApiError> {
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let mut payload: Value = resp.json().await.map_err(|e| ApiError::Upstream(e.to_string()))?;
    let obs_input = payload.pointer("/usage/input_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let obs_output = payload.pointer("/usage/output_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let (input, output, estimated) = fill_missing_usage(obs_input, obs_output, req_weight, anthropic_output_weight(&payload));
    if estimated {
        tracing::warn!("[billing] Anthropic 透传非流式上游未返回完整 usage,已按字符估算 request_id={} input={} output={}", trace.request_id, input, output);
    }
    payload["model"] = json!(model);
    let mut trace = trace;
    trace.resp_preview = resp_preview_of(state, &payload);
    anth_charge(state, &user, key_id, input, output, multiplier, model, provider_name, upstream_model, ProviderKind::Anthropic, base_url, api_key, Some(trace.request_id.clone()), false, trace).await;
    let mut out = Json(payload).into_response();
    apply_relay_headers(&mut out, &hdrs);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn anthropic_passthrough_stream(
    state: Arc<AppState>, resp: reqwest::Response, guard: crate::state::ConcurrencyGuard,
    group_slots: GroupSlots,
    slot: Option<OwnedSemaphorePermit>,
    model: String, provider_name: String, upstream_model: String, multiplier: f64, user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    base_url: String,
    api_key: Option<String>,
    req_weight: u64,
    trace: RunTrace,
) -> Response {
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    // 独立 task 承担透传 + 结算(与 stream_response 同理:task 内代码保证执行完毕,
    // 不受客户端断开影响;客户端断开时 tx.send 返回 Err 精确感知)。
    tokio::spawn(async move {
        let mut trace = trace;
        let _guard = guard;
        let _group_slots = group_slots;
        let _slot = slot;
        let mut upstream = resp.bytes_stream();
        let mut rw = SseRewriter::new(SseFlavor::AnthropicPassthrough);
        let mut preview = StreamPreview::new(&state);
        let mut input = 0u32;
        let mut output = 0u32;
        let mut stream_ok = true;
        let mut client_gone = false;
        while let Some(item) = upstream.next().await {
            match item {
                Ok(bytes) => {
                    if trace.first_byte_ms.is_none() {
                        trace.first_byte_ms = Some(trace.started.elapsed().as_millis() as u32);
                    }
                    // 透传 Anthropic 事件:行缓冲后 JSON 级改写 model 名,同时扫 usage。
                    let out = rw.feed(&bytes, &model, &mut input, &mut output);
                    if !out.is_empty() {
                        preview.push(&out);
                        if tx.send(Ok(Bytes::from(out))).await.is_err() {
                            client_gone = true;
                            break;
                        }
                    }
                }
                Err(e) => {
                    stream_ok = false;
                    let _ = tx
                        .send(Err(std::io::Error::new(std::io::ErrorKind::Other, e.to_string())))
                        .await;
                    break;
                }
            }
        }
        if stream_ok {
            let tail = rw.finish();
            if !tail.is_empty() {
                preview.push(&tail);
                let _ = tx.send(Ok(Bytes::from(tail))).await;
            }
        }
        drop(upstream);
        trace.resp_preview = preview.finish();
        // 上游省略 usage 时按请求正文和已下发文本估算,避免整段流量记 0。
        let (input, output, estimated) = fill_missing_usage(input, output, req_weight, rw.out_weight());
        if estimated {
            tracing::warn!("[billing] Anthropic 透传流未返回完整 usage,已按字符估算 request_id={} input={} output={}", trace.request_id, input, output);
        }
        // 部分产出的 token 照实入账;失败流按失败收口(不虚记成功)并让熔断感知。
        let charged = ((input as f64 + output as f64) * multiplier * user.bill_multiplier()).round() as i64;
        user.deduct(charged);
        user.record_tokens(input.saturating_add(output));
        let status = if client_gone {
            crate::state::METRIC_STATUS_CLIENT_CLOSED
        } else if stream_ok {
            200u16
        } else {
            crate::state::METRIC_STATUS_UNAVAILABLE
        };
        let _ = state.usage_tx.send(UsageEvent {
            user_id: user.id, key_id, cost_usd: 0.0, bill_multiplier: multiplier * user.bill_multiplier(),
            model: model.clone(), provider: provider_name.clone(),
            upstream_model: upstream_model.clone(), input_tokens: input, output_tokens: output,
            charged_tokens: charged, status, request_id: Some(trace.request_id.clone()),
        }).await;
        let k = UpstreamKey::new(ProviderKind::Anthropic, &base_url, api_key.as_deref());
        state.record_metrics_tokens(Some(&k), input as u64, output as u64).await;
        if client_gone {
            // 客户端中途断开:已产出 tokens 照常计费,审计日志记 499,不动熔断。
            trace.emit_error(&state, crate::state::METRIC_STATUS_CLIENT_CLOSED as i32).await;
        } else if stream_ok {
            trace.emit_success(&state, input, output, charged).await;
        } else {
            state.breaker_unavailable(&k).await;
            // 失败也进指标桶(上游分桶,口径同重试尝试失败):失败率快照要能看到中途断流。
            state
                .record_metrics_upstream_attempt(&k, crate::state::METRIC_STATUS_UNAVAILABLE, trace.started.elapsed())
                .await;
            trace.emit_error(&state, crate::state::METRIC_STATUS_UNAVAILABLE as i32).await;
        }
    });
    // 外层生成器只做 rx → Stream 的桥接,drop 无副作用。
    let s = async_stream::stream! {
        let mut rx = rx;
        while let Some(item) = rx.recv().await {
            yield item;
        }
    };
    let mut resp = sse_response(s);
    apply_relay_headers(&mut resp, &hdrs);
    resp
}

#[allow(clippy::too_many_arguments)]
async fn messages_openai_nonstream(
    state: &AppState, resp: reqwest::Response, model: String, provider_name: String,
    upstream_model: String, multiplier: f64, user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    _slot: Option<OwnedSemaphorePermit>,
    kind: ProviderKind,
    base_url: &str,
    api_key: Option<&str>,
    req_weight: u64,
    trace: RunTrace,
) -> Result<Response, ApiError> {
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let oai: Value = resp.json().await.map_err(|e| ApiError::Upstream(e.to_string()))?;
    let obs_input = oai.pointer("/usage/prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let obs_output = oai.pointer("/usage/completion_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let (input, output, estimated) = fill_missing_usage(obs_input, obs_output, req_weight, openai_output_weight(&oai));
    if estimated {
        tracing::warn!("[billing] OpenAI→Anthropic 非流式上游未返回完整 usage,已按字符估算 request_id={} input={} output={}", trace.request_id, input, output);
    }
    let payload = crate::translate::openai_to_anthropic_response(&oai, &model);
    let mut trace = trace;
    trace.resp_preview = resp_preview_of(state, &payload);
    anth_charge(state, &user, key_id, input, output, multiplier, model, provider_name, upstream_model, kind, base_url, api_key, Some(trace.request_id.clone()), false, trace).await;
    let mut out = Json(payload).into_response();
    apply_relay_headers(&mut out, &hdrs);
    Ok(out)
}

/// 流式 content block 种类（Anthropic 协议）。
#[derive(Clone, Copy, PartialEq)]
enum Blk { Text, Think, Tool }

/// OpenAI 上游 SSE → Anthropic 事件流(状态机)。
#[allow(clippy::too_many_arguments)]
fn messages_openai_stream(
    state: Arc<AppState>, resp: reqwest::Response, guard: crate::state::ConcurrencyGuard,
    group_slots: GroupSlots,
    slot: Option<OwnedSemaphorePermit>,
    model: String, provider_name: String, upstream_model: String, multiplier: f64, user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    kind: ProviderKind,
    base_url: String,
    api_key: Option<String>,
    req_weight: u64,
    trace: RunTrace,
) -> Response {
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    // 独立 task 承担翻译 + 结算(与 stream_response 同理:task 内代码保证执行完毕;
    // 客户端断开时 tx.send 返回 Err,置位标志后由外层循环退出)。
    tokio::spawn(async move {
        let mut trace = trace;
        let _guard = guard;
        let _group_slots = group_slots;
        let _slot = slot;
        let mut upstream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut started = false;
        let mut input = 0u32;
        let mut output = 0u32;
        let mut finish: Option<String> = None;
        let mut cur: Option<(i64, Blk)> = None; // (block index, block kind)
        let mut next_index = 0i64;
        let mut tool_map: std::collections::HashMap<u64, i64> = std::collections::HashMap::new();
        let msg_id = format!("msg_{}", &uuid::Uuid::new_v4().to_string()[..12]);
        let mut client_gone = false;
        let mut out_weight = 0u64;
        let mut preview = StreamPreview::new(&state);

        // 下发一个 Anthropic SSE 事件;客户端已断开时置位标志(外层循环检查后退出)。
        // 用 |= 而非 = :一轮内可能有多个事件,断开一旦发生就应保持到循环退出。
        macro_rules! send {
            ($b:expr) => {{
                let b = $b;
                preview.push(b.as_ref());
                client_gone |= tx.send(Ok(b)).await.is_err();
            }};
        }

        while !client_gone {
            let Some(item) = upstream.next().await else { break };
            let bytes = match item { Ok(b) => { if trace.first_byte_ms.is_none() { trace.first_byte_ms = Some(trace.started.elapsed().as_millis() as u32); } b }, Err(e) => { let _ = tx.send(Err(std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))).await; break; } };
            buf.extend_from_slice(&bytes);
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(p) = line.trim().strip_prefix("data:") else { continue };
                let p = p.trim();
                if p.is_empty() || p == "[DONE]" { continue; }
                let Ok(v) = serde_json::from_str::<Value>(p) else { continue };

                if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                    if let Some(i) = u.get("prompt_tokens").and_then(|x| x.as_u64()) { input = i as u32; }
                    if let Some(o) = u.get("completion_tokens").and_then(|x| x.as_u64()) { output = o as u32; }
                }
                if !started {
                    started = true;
                    send!(a_event("message_start", json!({
                        "type":"message_start",
                        "message":{"id":msg_id,"type":"message","role":"assistant","model":model,"content":[],"stop_reason":Value::Null,"stop_sequence":Value::Null,"usage":{"input_tokens":input,"output_tokens":0}}
                    })));
                }
                let delta = v.pointer("/choices/0/delta");
                // vLLM reasoning / DeepSeek reasoning_content → Anthropic thinking_delta
                if let Some(text) = delta.and_then(|d| d.get("reasoning").or_else(|| d.get("reasoning_content"))).and_then(|c| c.as_str()) {
                    if !text.is_empty() {
                        out_weight += text_weight(text);
                        if !matches!(cur, Some((_, Blk::Think))) {
                            if let Some((idx, _)) = cur { send!(a_event("content_block_stop", json!({"type":"content_block_stop","index":idx}))); }
                            send!(a_event("content_block_start", json!({"type":"content_block_start","index":next_index,"content_block":{"type":"thinking","thinking":""}})));
                            cur = Some((next_index, Blk::Think)); next_index += 1;
                        }
                        let idx = cur.unwrap().0;
                        send!(a_event("content_block_delta", json!({"type":"content_block_delta","index":idx,"delta":{"type":"thinking_delta","thinking":text}})));
                    }
                }
                if let Some(text) = delta.and_then(|d| d.get("content")).and_then(|c| c.as_str()) {
                    if !text.is_empty() {
                        out_weight += text_weight(text);
                        if !matches!(cur, Some((_, Blk::Text))) {
                            if let Some((idx, _)) = cur { send!(a_event("content_block_stop", json!({"type":"content_block_stop","index":idx}))); }
                            send!(a_event("content_block_start", json!({"type":"content_block_start","index":next_index,"content_block":{"type":"text","text":""}})));
                            cur = Some((next_index, Blk::Text)); next_index += 1;
                        }
                        let idx = cur.unwrap().0;
                        send!(a_event("content_block_delta", json!({"type":"content_block_delta","index":idx,"delta":{"type":"text_delta","text":text}})));
                    }
                }
                if let Some(tcs) = delta.and_then(|d| d.get("tool_calls")).and_then(|t| t.as_array()) {
                    for tc in tcs {
                        let oi = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                        if !tool_map.contains_key(&oi) {
                            if let Some((idx, _)) = cur { send!(a_event("content_block_stop", json!({"type":"content_block_stop","index":idx}))); }
                            let bidx = next_index; next_index += 1; tool_map.insert(oi, bidx);
                            let tid = tc.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let name = tc.pointer("/function/name").and_then(|v| v.as_str()).unwrap_or("");
                            send!(a_event("content_block_start", json!({"type":"content_block_start","index":bidx,"content_block":{"type":"tool_use","id":tid,"name":name,"input":{}}})));
                            cur = Some((bidx, Blk::Tool));
                        }
                        if let Some(args) = tc.pointer("/function/arguments").and_then(|v| v.as_str()) {
                            if !args.is_empty() {
                                out_weight += text_weight(args);
                                let bidx = *tool_map.get(&oi).unwrap();
                                send!(a_event("content_block_delta", json!({"type":"content_block_delta","index":bidx,"delta":{"type":"input_json_delta","partial_json":args}})));
                            }
                        }
                    }
                }
                if let Some(f) = v.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()) {
                    finish = Some(f.to_string());
                }
            }
        }

        if let Some((idx, _)) = cur { send!(a_event("content_block_stop", json!({"type":"content_block_stop","index":idx}))); }
        if started {
            let stop = crate::translate::map_finish_to_stop(finish.as_deref());
            send!(a_event("message_delta", json!({"type":"message_delta","delta":{"stop_reason":stop,"stop_sequence":Value::Null},"usage":{"output_tokens":output}})));
            send!(a_event("message_stop", json!({"type":"message_stop"})));
        }
        trace.resp_preview = preview.finish();
        let (input, output, estimated) = fill_missing_usage(input, output, req_weight, out_weight);
        if estimated {
            tracing::warn!("[billing] OpenAI→Anthropic 流未返回完整 usage,已按字符估算 request_id={} input={} output={}", trace.request_id, input, output);
        }
        anth_charge(&state, &user, key_id, input, output, multiplier, model, provider_name, upstream_model, kind, &base_url, api_key.as_deref(), Some(trace.request_id.clone()), client_gone, trace).await;
    });
    // 外层生成器只做 rx → Stream 的桥接,drop 无副作用。
    let s = async_stream::stream! {
        let mut rx = rx;
        while let Some(item) = rx.recv().await {
            yield item;
        }
    };
    let mut resp = sse_response(s);
    apply_relay_headers(&mut resp, &hdrs);
    resp
}

fn a_event(event: &str, data: Value) -> Bytes {
    Bytes::from(format!("event: {event}\ndata: {data}\n\n"))
}

fn sse_response<S>(s: S) -> Response
where
    S: futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
{
    Response::builder()
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(s))
        .unwrap()
}

/// cache_wrap 写回元数据:model/provider 为向量隔离维度,embed_text 用于 L2 向量生成。
#[derive(Clone)]
struct CacheEmbedMeta {
    model: String,
    provider: String,
    embed_text: Option<String>,
}

/// L2 语义查找:L1 未命中时 embed 请求文本,与 cache_vectors 暴力余弦,
/// 相似度达阈值取最优者回查 L1 拿响应体。任何失败返回 None(静默降级为 miss),
/// embedding 供应商未配置时直接 None —— 语义缓存自动只跑 L1。
async fn semantic_lookup(
    state: &Arc<AppState>,
    model: &str,
    provider: &str,
    req_text: &str,
) -> Option<(crate::semantic_cache::Entry, f64)> {
    let ec = state.config.load().embedding.clone();
    if !ec.usable() {
        return None;
    }
    let query = crate::embedding::embed(&state.http, &ec.base_url, &ec.api_key, &ec.model, req_text)
        .await
        .ok()?;
    let rows = crate::storage::load_scope_vectors(&state.db, model, provider)
        .await
        .ok()?;
    let thr = state.config.load().cache_semantic.similarity_threshold;
    let mut best: Option<(String, f64)> = None;
    for (key, vec) in rows {
        let sim = crate::embedding::cosine(&query, &vec) as f64;
        if sim >= thr && best.as_ref().map_or(true, |(_, bs)| sim > *bs) {
            best = Some((key, sim));
        }
    }
    let (key, sim) = best?;
    // 回查 L1:对应条目已被 TTL/容量淘汰则视为 miss(向量随龄清理,短暂不一致可接受)。
    let entry = state.semantic_cache.get(&key)?;
    Some((entry, sim))
}

/// 语义缓存写回包装:透传原响应,同时旁路累积响应体;
/// 流完整结束(客户端未中断)才提取 usage 并写入缓存;命中回放走 replay_response。
/// 写回后若 embedding 已配置且带 embed_text,则顺路生成向量入库(L2)。
fn cache_wrap(
    state: Arc<AppState>,
    resp: Response,
    cache_key: Option<String>,
    is_stream: bool,
    meta: Option<CacheEmbedMeta>,
) -> Response {
    let Some(key) = cache_key else {
        return resp;
    };
    let cfg_snap = (**state.config.load()).clone();
    let ttl = cfg_snap.cache_semantic.ttl_secs;
    let (parts, body) = resp.into_parts();
    let content_type = parts
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or(if is_stream { "text/event-stream" } else { "application/json" })
        .to_string();
    let upstream = body.into_data_stream();
    // 独立 task 承担透传 + 缓存累积:缓存写回在 task 内保证执行。
    // (async_stream 方案的坑:客户端读毕响应立即断开时 hyper 停止 poll,
    //  生成器被 drop,yield 之后的缓存写回永远不会执行,流式响应永远不进缓存。)
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, axum::Error>>(16);
    tokio::spawn(async move {
        let mut upstream = upstream;
        let mut buf: Vec<u8> = Vec::new();
        let mut complete = true; // 上游是否自然 EOF(截断/错误流不可缓存)
        let mut client_gone = false;
        // 超过单条上限即提前放弃缓存:清空累积并继续透传(逃生口兜底,不让大响应卡住链路)。
        let max_body = crate::semantic_cache::MAX_BODY;
        let mut caching = true;
        while let Some(chunk) = upstream.next().await {
            match chunk {
                Ok(b) => {
                    if caching && buf.len() + b.len() > max_body {
                        caching = false;
                        buf.clear();
                    }
                    if caching {
                        buf.extend_from_slice(&b);
                    }
                    if tx.send(Ok(b)).await.is_err() {
                        client_gone = true;
                        break;
                    }
                }
                Err(_) => {
                    complete = false;
                    break;
                }
            }
        }
        drop(upstream);
        // 缓存写回:仅当上游自然 EOF 且客户端读到了完整响应(中途断开与旧行为一致不写)。
        if caching && complete && !client_gone && !buf.is_empty() {
            let body_bytes = Bytes::from(buf);
            let (input_tokens, output_tokens) =
                crate::semantic_cache::extract_usage(&body_bytes, is_stream);
            let now = crate::semantic_cache::now_secs();
            state.semantic_cache.store(key.clone(), crate::semantic_cache::Entry {
                content_type,
                body: body_bytes,
                input_tokens,
                output_tokens,
                expires_at: now + ttl,
            });
            // L2 向量写回:embedding 配置就绪才生成;任何失败静默跳过(纯旁路增强)。
            if let Some(m) = meta {
                if let Some(text) = m.embed_text {
                    if cfg_snap.embedding.usable() {
                        if let Ok(vec) = crate::embedding::embed(
                            &state.http,
                            &cfg_snap.embedding.base_url,
                            &cfg_snap.embedding.api_key,
                            &cfg_snap.embedding.model,
                            &text,
                        )
                        .await
                        {
                            let emb = crate::embedding::encode_vec_b64(&vec);
                            let _ = crate::storage::save_cache_vector(
                                &state.db, &key, &m.model, &m.provider, &emb, now, ttl,
                            )
                            .await;
                        }
                    }
                }
            }
        }
    });
    // 外层生成器只做 rx → Stream 的桥接,drop 无副作用。
    let s = async_stream::stream! {
        let mut rx = rx;
        while let Some(item) = rx.recv().await {
            yield item;
        }
    };
    let mut resp = Response::from_parts(parts, Body::from_stream(s));
    if let Ok(v) = axum::http::HeaderValue::from_str("MISS") {
        resp.headers_mut().insert("x-relay-cache", v);
    }
    resp
}

/// 构造一个 OpenAI chat.completion.chunk 的 SSE 行。
fn oai_chunk(id: &str, model: &str, delta: Value, finish: Option<&str>) -> String {
    let v = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "model": model,
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
    });
    format!("data: {v}\n\n")
}

#[allow(clippy::too_many_arguments)]
fn stream_response(
    state: Arc<AppState>,
    resp: reqwest::Response,
    guard: crate::state::ConcurrencyGuard,
    group_slots: GroupSlots,
    slot: Option<OwnedSemaphorePermit>,
    model: String,
    provider_name: String,
    upstream_model: String,
    multiplier: f64,
    user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    base_url: String,
    api_key: Option<String>,
    // 请求正文的估算权重(1/4 token),仅在上游不回 usage 时用于兜底计费。
    req_weight: u64,
    trace: RunTrace,
) -> Response {
    let user_id = user.id;
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    // 独立 task 承担上游读取 + SSE 改写 + 结算:task 内代码保证执行完毕,
    // 不依赖客户端继续 poll 响应流(async_stream 方案的坑:客户端读毕 [DONE]
    // 立即断开时 hyper 停止 poll,生成器停在 yield 点被整段 drop,yield 之后的
    // 收尾代码永远不会执行,导致漏计费、漏日志)。客户端断开时 tx.send 返回
    // Err,可精确感知断流点并按 499 结算。
    tokio::spawn(async move {
        // guard/slot 在 task 生命周期内持有,流结束才释放并发名额。
        let mut trace = trace;
        let _guard = guard;
        let _group_slots = group_slots;
        let _slot = slot;
        let mut upstream = resp.bytes_stream();
        // 行缓冲 + JSON 级改写:修复跨 chunk 边界漏改(模型名泄露 / reasoning 漏转换)与值内容误伤。
        let mut rw = SseRewriter::new(SseFlavor::OpenaiChat);
        let mut preview = StreamPreview::new(&state);
        let mut input = 0u32;
        let mut output = 0u32;
        let mut stream_ok = true;
        let mut client_gone = false;

        while let Some(item) = upstream.next().await {
            match item {
                Ok(bytes) => {
                    if trace.first_byte_ms.is_none() {
                        trace.first_byte_ms = Some(trace.started.elapsed().as_millis() as u32);
                    }
                    let out = rw.feed(&bytes, &model, &mut input, &mut output);
                    if !out.is_empty() {
                        preview.push(&out);
                        if tx.send(Ok(Bytes::from(out))).await.is_err() {
                            client_gone = true;
                            break;
                        }
                    }
                }
                Err(e) => {
                    stream_ok = false;
                    let _ = tx
                        .send(Err(std::io::Error::new(std::io::ErrorKind::Other, e.to_string())))
                        .await;
                    break;
                }
            }
        }
        if stream_ok {
            let tail = rw.finish();
            if !tail.is_empty() {
                preview.push(&tail);
                let _ = tx.send(Ok(Bytes::from(tail))).await;
            }
        }
        // 尽早关闭上游连接(客户端已断开时不浪费上游流量)。
        drop(upstream);
        trace.resp_preview = preview.finish();

        // ---- 结算(task 内,保证执行) ----
        // 上游忽略 include_usage 时 input/output 都是 0:按实际下发的正文估算,
        // 否则这段流量会被计成 0 —— 用户额度不掉、账单也看不出来。
        let (input, output, estimated) = fill_missing_usage(input, output, req_weight, rw.out_weight());
        if estimated {
            tracing::warn!(
                "[billing] 上游未返回 usage,已按字符估算 request_id={} input={} output={}; \
                 实际用量可能有偏差,建议核对该上游是否支持 stream_options.include_usage",
                trace.request_id, input, output
            );
        }
        let charged =
            ((input as f64 + output as f64) * multiplier * user.bill_multiplier()).round() as i64;
        user.deduct(charged);
        user.record_tokens(input.saturating_add(output));
        let status = if client_gone {
            crate::state::METRIC_STATUS_CLIENT_CLOSED
        } else if stream_ok {
            200u16
        } else {
            crate::state::METRIC_STATUS_UNAVAILABLE
        };
        let _ = state
            .usage_tx
            .send(UsageEvent {
                user_id,
                key_id,
                cost_usd: 0.0,
                bill_multiplier: multiplier * user.bill_multiplier(),
                model,
                provider: provider_name,
                upstream_model,
                input_tokens: input,
                output_tokens: output,
                charged_tokens: charged,
                status,
                request_id: Some(trace.request_id.clone()),
            })
            .await;
        // 补记指标 tokens(OpenAI stream)
        let k = UpstreamKey::new(ProviderKind::Openai, &base_url, api_key.as_deref());
        state.record_metrics_tokens(Some(&k), input as u64, output as u64).await;
        if client_gone {
            // 客户端中途断开:已产出 tokens 照常计费,审计日志记 499,不算上游故障(不动熔断)。
            trace.emit_error(&state, crate::state::METRIC_STATUS_CLIENT_CLOSED as i32).await;
        } else if stream_ok {
            trace.emit_success(&state, input, output, charged).await;
        } else {
            // 上游中途断流:按失败收口并让熔断感知,不再虚记成功。
            state.breaker_unavailable(&k).await;
            // 失败也进指标桶(上游分桶,口径同重试尝试失败):失败率快照要能看到中途断流。
            state
                .record_metrics_upstream_attempt(&k, crate::state::METRIC_STATUS_UNAVAILABLE, trace.started.elapsed())
                .await;
            trace.emit_error(&state, crate::state::METRIC_STATUS_UNAVAILABLE as i32).await;
        }
    });
    // 外层生成器只做 rx → Stream 的桥接,真实工作全在上面的 task 里,drop 无副作用。
    let s = async_stream::stream! {
        let mut rx = rx;
        while let Some(item) = rx.recv().await {
            yield item;
        }
    };

    let mut resp = sse_response(s);
    apply_relay_headers(&mut resp, &hdrs);
    resp
}

#[allow(clippy::too_many_arguments)]
async fn non_stream_response(
    state: &AppState,
    resp: reqwest::Response,
    model: String,
    provider_name: String,
    upstream_model: String,
    multiplier: f64,
    user: Arc<crate::state::UserState>,
    key_id: Option<uuid::Uuid>,
    _slot: Option<OwnedSemaphorePermit>,
    kind: ProviderKind,
    base_url: &str,
    api_key: Option<&str>,
    req_weight: u64,
    trace: RunTrace,
) -> Result<Response, ApiError> {
    let hdrs = relay_headers(&provider_name, &trace.request_id);
    let mut payload: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::Upstream(e.to_string()))?;

    let obs_input = payload
        .pointer("/usage/prompt_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let obs_output = payload
        .pointer("/usage/completion_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let (input, output, estimated) = fill_missing_usage(obs_input, obs_output, req_weight, openai_output_weight(&payload));
    if estimated {
        tracing::warn!("[billing] OpenAI 非流式上游未返回完整 usage,已按字符估算 request_id={} input={} output={}", trace.request_id, input, output);
    }

    let charged =
        ((input as f64 + output as f64) * multiplier * user.bill_multiplier()).round() as i64;
    user.deduct(charged);
    user.record_tokens(input.saturating_add(output));

    // 把 vLLM 的 reasoning 字段归一化为 reasoning_content（参考 one-api）。
    normalize_reasoning_json(&mut payload);
    // 把上游真名换回客户端请求的逻辑名。
    payload["model"] = json!(model);

    let _ = state
        .usage_tx
        .send(UsageEvent {
            user_id: user.id,
            key_id,
            cost_usd: 0.0,
            bill_multiplier: multiplier * user.bill_multiplier(),
            model,
            provider: provider_name,
            upstream_model,
            input_tokens: input,
            output_tokens: output,
            charged_tokens: charged,
            status: 200,
            request_id: Some(trace.request_id.clone()),
        })
        .await;
    // 补记指标 tokens(OpenAI nonstream)
    let k = UpstreamKey::new(kind, base_url, api_key);
    state.record_metrics_tokens(Some(&k), input as u64, output as u64).await;
    let mut trace = trace;
    trace.resp_preview = resp_preview_of(state, &payload);
    trace.emit_success(state, input, output, charged).await;
    let mut out = Json(payload).into_response();
    apply_relay_headers(&mut out, &hdrs);
    Ok(out)
}

/// SSE 流改写模式。
enum SseFlavor {
    /// OpenAI 兼容上游 → OpenAI 客户端:改顶层 model + choices 内 reasoning 归一化 + 扫 usage。
    OpenaiChat,
    /// Anthropic 上游直通 → Anthropic 客户端:改 message.model + 扫 usage。
    AnthropicPassthrough,
}

/// SSE 流改写器:跨 chunk 行缓冲,按「完整行」做 JSON 级改写与 usage 提取。
/// 取代字节级替换,修复:① key 被 chunk 边界切开漏改(模型名泄露 / reasoning 漏转换);
/// ② 值内容里同名 JSON 字面量被误改(只动字段名,不碰字符串值)。
// ===================== 上游未返回 usage 时的本地估算 =====================
//
// 为什么需要:OpenAI 兼容上游只有在收到 `stream_options.include_usage` 时才回 usage
// (本项目在 providers/openai.rs 里已经注入),但部分自建 / 代理实现会忽略这个参数。
// 此时若把用量当 0,整段流量就等于免费,而且**没有任何报错**——线上只能靠账单异常
// 或用户投诉"额度不掉"才发现。这里按字符数兜底估算,让这类流量至少被测量到。
//
// 口径(宁少收不多收,避免把估算偏差转嫁给用户):
//   - 中日韩字符:约 1 字符 = 1 token
//   - 其余字符:约 4 字符 = 1 token
// 权重以 1/4 token 为单位做整数累加,不引入浮点;最终向上取整。

/// 是否按"1 字符 ≈ 1 token"计的中日韩字符。
fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3040..=0x30FF   // 日文假名
        | 0x3400..=0x4DBF // 汉字扩展 A
        | 0x4E00..=0x9FFF // 基本汉字
        | 0xAC00..=0xD7AF // 韩文音节
        | 0xF900..=0xFAFF // 兼容汉字
        | 0xFF01..=0xFF60 // 全角标点与字母
    )
}

/// 单字符权重(单位:1/4 token)。
fn token_weight(ch: char) -> u64 {
    if is_cjk(ch) {
        4
    } else {
        1
    }
}

/// 权重换算成 token,向上取整。
fn weight_to_tokens(w: u64) -> u32 {
    ((w + 3) / 4).min(u32::MAX as u64) as u32
}

fn text_weight(s: &str) -> u64 {
    s.chars().map(token_weight).sum()
}

/// 递归累加 JSON 里所有**字符串值**的权重。
///
/// 只算值、不算键名与结构符号:`messages` 的语义内容是这些值,而
/// `"role":"user"` 里的键名属于协议开销,算进去会系统性高估。
fn json_text_weight(v: &Value) -> u64 {
    match v {
        Value::String(s) => text_weight(s),
        Value::Array(a) => a.iter().map(json_text_weight).sum(),
        Value::Object(o) => o.values().map(json_text_weight).sum(),
        _ => 0,
    }
}

/// OpenAI Chat 非流式响应中真正由模型生成的文本/推理/工具参数权重。
/// 不把 role、id、finish_reason 等协议元数据算作用户输出。
fn openai_output_weight(payload: &Value) -> u64 {
    let Some(choices) = payload.get("choices").and_then(|v| v.as_array()) else { return 0 };
    choices.iter().map(|choice| {
        let Some(msg) = choice.get("message") else { return 0 };
        let mut w = 0u64;
        for key in ["content", "reasoning_content", "reasoning"] {
            if let Some(v) = msg.get(key) {
                w += match v {
                    Value::String(s) => text_weight(s),
                    other => json_text_weight(other),
                };
            }
        }
        if let Some(calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
            for call in calls {
                for key in ["name", "arguments"] {
                    if let Some(s) = call.pointer(&format!("/function/{key}")).and_then(|v| v.as_str()) {
                        w += text_weight(s);
                    }
                }
            }
        }
        w
    }).sum()
}

/// Anthropic 非流式 content[] 的文本/思考/工具参数权重。
fn anthropic_output_weight(payload: &Value) -> u64 {
    payload.get("content").map(json_text_weight).unwrap_or(0)
}

/// 补全缺失的 usage,返回 `(input, output, 是否经过估算)`。
///
/// 只在"观测值为 0 且确有可估文本"时补:上游明确报 0、响应也确实为空时保持 0
/// 才是对的(空响应就是没消耗,不能凭空收费)。
fn fill_missing_usage(obs_in: u32, obs_out: u32, in_w: u64, out_w: u64) -> (u32, u32, bool) {
    let mut estimated = false;
    let input = if obs_in == 0 && in_w > 0 {
        estimated = true;
        weight_to_tokens(in_w)
    } else {
        obs_in
    };
    let output = if obs_out == 0 && out_w > 0 {
        estimated = true;
        weight_to_tokens(out_w)
    } else {
        obs_out
    };
    (input, output, estimated)
}

struct SseRewriter {
    buf: Vec<u8>,
    flavor: SseFlavor,
    /// 下发正文的估算权重(1/4 token 为单位)。供"上游不回 usage"时兜底计费用,
    /// 只累加真正写给用户的文本,不含 SSE 帧与 JSON 键名。
    out_weight: u64,
}

impl SseRewriter {
    fn new(flavor: SseFlavor) -> Self {
        Self { buf: Vec::new(), flavor, out_weight: 0 }
    }

    /// 已下发正文的估算权重。
    fn out_weight(&self) -> u64 {
        self.out_weight
    }

    /// 喂入一个上游 chunk,返回改写后应下发的字节(可能为空)。
    fn feed(&mut self, chunk: &[u8], public_model: &str, input: &mut u32, output: &mut u32) -> Vec<u8> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::with_capacity(chunk.len());
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            out.extend_from_slice(&self.rewrite_line(&line, public_model, input, output));
        }
        out
    }

    /// 流正常结束:冲刷残尾(不完整行按原样下发)。
    fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }

    fn rewrite_line(&mut self, line: &[u8], public_model: &str, input: &mut u32, output: &mut u32) -> Vec<u8> {
        let s = String::from_utf8_lossy(line);
        let Some(payload) = s.trim_start().strip_prefix("data:") else {
            return line.to_vec(); // 空行 / 注释 / event: 等原样透传
        };
        let payload = payload.trim();
        if payload == "[DONE]" {
            return line.to_vec();
        }
        let Ok(mut v) = serde_json::from_str::<Value>(payload) else {
            return line.to_vec(); // 非 JSON 行原样透传,绝不静默丢数据
        };
        match self.flavor {
            SseFlavor::OpenaiChat => {
                if let Some(u) = v.get("usage") {
                    if u.is_object() {
                        if let Some(p) = u.get("prompt_tokens").and_then(|x| x.as_u64()) {
                            *input = p as u32;
                        }
                        if let Some(c) = u.get("completion_tokens").and_then(|x| x.as_u64()) {
                            *output = c as u32;
                        }
                    }
                }
                if v.get("model").is_some() {
                    v["model"] = json!(public_model);
                }
                // vLLM reasoning → reasoning_content(仅 choices[].message/delta 的 key 重命名)。
                if let Some(choices) = v.get_mut("choices").and_then(|c| c.as_array_mut()) {
                    for choice in choices.iter_mut() {
                        for key in ["message", "delta"] {
                            // 先按原样累计正文权重(改写只动 key 名,不影响 content 文本)。
                            if let Some(text) = choice
                                .get(key)
                                .and_then(|x| x.get("content"))
                                .and_then(|c| c.as_str())
                            {
                                self.out_weight += text_weight(text);
                            }
                            if let Some(obj) = choice.get_mut(key).and_then(|x| x.as_object_mut()) {
                                if obj.contains_key("reasoning") && !obj.contains_key("reasoning_content") {
                                    if let Some(r) = obj.remove("reasoning") {
                                        obj.insert("reasoning_content".into(), r);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            SseFlavor::AnthropicPassthrough => {
                if let Some(text) = v.pointer("/delta/text").and_then(|x| x.as_str()) {
                    self.out_weight += text_weight(text);
                }
                if let Some(i) = v.pointer("/message/usage/input_tokens").and_then(|x| x.as_u64()) {
                    *input = i as u32;
                }
                if let Some(o) = v.pointer("/usage/output_tokens").and_then(|x| x.as_u64()) {
                    *output = o as u32;
                }
                if v.pointer("/message/model").is_some() {
                    v["message"]["model"] = json!(public_model);
                }
            }
        }
        format!("data: {v}\n").into_bytes()
    }
}

/// JSON 级把 vLLM 的 `reasoning` 字段名归一化为 `reasoning_content`（非流式响应）。
/// 遍历 choices[].message 和 choices[].delta，仅当 reasoning 存在且 reasoning_content 不存在时重命名。
fn normalize_reasoning_json(payload: &mut Value) {
    let Some(choices) = payload.get_mut("choices").and_then(|c| c.as_array_mut()) else { return };
    for choice in choices.iter_mut() {
        for key in ["message", "delta"] {
            let Some(obj) = choice.get_mut(key).and_then(|v| v.as_object_mut()) else { continue };
            if obj.contains_key("reasoning") && !obj.contains_key("reasoning_content") {
                if let Some(r) = obj.remove("reasoning") {
                    obj.insert("reasoning_content".into(), r);
                }
            }
        }
    }
}

/// POST /v1/responses —— OpenAI Responses 协议入站。
/// 请求转换为等价 chat 请求后复用 run_chat 主管道(路由/熔断/计费/链路/缓存全复用),
/// 出站把 chat 响应(非流式 JSON / 流式 SSE 字节流)回译为 Responses 格式。
pub async fn responses(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers)?;
    let req: Value = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("invalid json: {e}")))?;
    crate::responses::validate_responses(&req)?;
    let no_cache = no_cache_requested(&headers);
    let stream = req.get("stream").and_then(|s| s.as_bool()).unwrap_or(false);
    let chat_req = crate::responses::responses_to_chat(&req)?;
    let model = chat_req.get("model").and_then(|m| m.as_str()).unwrap_or_default().to_string();
    // 分级密钥管控:Key 被限制模型范围时校验请求模型。
    if !model.is_empty() {
        auth.check_model(&model)?;
    }

    let resp = run_chat(state, auth.user, Some(auth.key_id), chat_req, no_cache).await?;
    let (parts, body) = resp.into_parts();
    let new_body = if stream {
        // 流式:chat SSE 字节流 → Responses 事件流。
        crate::responses::chat_sse_to_responses_body(body, model)
    } else {
        // 非流式:chat JSON → Responses JSON(保留 run_chat 的响应头,如 x-relay-upstream)。
        let bytes = axum::body::to_bytes(body, 32 * 1024 * 1024)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let chat: Value = serde_json::from_slice(&bytes)
            .map_err(|e| ApiError::Internal(format!("上游响应解析失败: {e}")))?;
        let out = serde_json::to_vec(&crate::responses::chat_to_responses(&chat))
            .unwrap_or_default();
        Body::from(out)
    };
    Ok(Response::from_parts(parts, new_body))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- SseRewriter:行缓冲 JSON 级改写 ----

    /// 依次喂入多个 chunk 并冲刷残尾,返回(输出字节, input, output)。
    fn feed_all(rw: &mut SseRewriter, public: &str, chunks: Vec<&[u8]>) -> (Vec<u8>, u32, u32) {
        let mut out = Vec::new();
        let (mut input, mut output) = (0u32, 0u32);
        for c in chunks {
            out.extend_from_slice(&rw.feed(c, public, &mut input, &mut output));
        }
        out.extend_from_slice(&rw.finish());
        (out, input, output)
    }

    #[test]
    fn sse_rewriter_key_split_across_chunks() {
        // `"model":` 与 `"reasoning":` 恰好被 chunk 边界切开 → 仍必须完成改写(回归 A-1)。
        let chunks: Vec<&[u8]> = vec![
            b"data: {\"model\":\"vllm-home/qw",
            b"q\",\"choices\":[{\"index\":0,\"delta\":{\"rea",
            b"soning\":\"\xe6\x80\x9d\xe8\x80\x83\xe4\xb8\xad\",\"content\":\"\xe7\xad\x94\xe6\xa1\x88\"}}]}\n\n",
            b"data: [DONE]\n\n",
        ];
        let mut rw = SseRewriter::new(SseFlavor::OpenaiChat);
        let (out, _, _) = feed_all(&mut rw, "gpt-test", chunks);
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("\"model\":\"gpt-test\""), "model 必须改回对外名: {s}");
        assert!(!s.contains("vllm-home"), "上游真名不得泄露: {s}");
        assert!(s.contains("\"reasoning_content\":\"思考中\""), "reasoning 必须归一化: {s}");
        assert!(!s.contains("\"reasoning\":"), "不得残留 reasoning key: {s}");
        assert!(s.contains("\"content\":\"答案\""));
        assert!(s.contains("data: [DONE]"), "[DONE] 必须原样透传");
    }

    #[test]
    fn sse_rewriter_value_literals_untouched() {
        // 值内容里含 `"model":"<上游名>"` 与 `"reasoning":"x"` 字面量 → 只改字段名,不碰字符串值。
        let body: &[u8] = b"data: {\"model\":\"vllm-home/qq\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"json: {\\\"model\\\":\\\"vllm-home/qq\\\", \\\"reasoning\\\":\\\"x\\\"}\"}}]}\n\n";
        let mut rw = SseRewriter::new(SseFlavor::OpenaiChat);
        let (out, _, _) = feed_all(&mut rw, "public-name", vec![body]);
        let s = String::from_utf8(out).unwrap();
        let v: Value = serde_json::from_str(s.trim_start_matches("data: ").trim_end()).unwrap();
        assert_eq!(v["model"], "public-name");
        let content = v["choices"][0]["delta"]["content"].as_str().unwrap();
        assert!(content.contains("\"model\":\"vllm-home/qq\""), "内容中的字面量不得被改写: {content}");
        assert!(content.contains("\"reasoning\":\"x\""));
    }

    #[test]
    fn sse_rewriter_usage_and_non_data_lines() {
        // usage 提取 + 注释行原样透传 + 无法解析的残尾按原样冲刷。
        let chunks: Vec<&[u8]> = vec![
            b": keep-alive\n\n",
            b"data: {\"id\":1,\"model\":\"up\",\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":22},\"choices\":[]}\n",
            b"data: {\"bad json",
        ];
        let mut rw = SseRewriter::new(SseFlavor::OpenaiChat);
        let (out, input, output) = feed_all(&mut rw, "pub", chunks);
        assert_eq!((input, output), (11, 22));
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with(": keep-alive\n\n"), "注释行原样透传: {s}");
        assert!(s.contains("data: {\"bad json"), "无法解析的残尾按原样冲刷");
        assert!(s.contains("\"model\":\"pub\""));
    }

    #[test]
    fn sse_rewriter_anthropic_passthrough_model() {
        // Anthropic 直通:message_start 的 message.model 改名 + usage 提取,event: 行原样透传。
        let body: &[u8] = b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-internal\",\"usage\":{\"input_tokens\":7}}}\n\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\n";
        let mut rw = SseRewriter::new(SseFlavor::AnthropicPassthrough);
        let (out, input, output) = feed_all(&mut rw, "claude-public", vec![body]);
        assert_eq!((input, output), (7, 9));
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("\"model\":\"claude-public\""));
        assert!(!s.contains("claude-internal"));
        assert!(s.contains("event: message_start\n"), "event: 行原样透传");
    }

    fn skipped_attempt() -> RequestAttempt {
        RequestAttempt {
            kind: "skipped".into(),
            provider: "p1".into(),
            base_url: "https://u1".into(),
            upstream_model: "m".into(),
            weight: 100,
            status: -1,
            latency_ms: 0,
            error: "breaker open, skip".into(),
        }
    }

    #[test]
    fn exhausted_error_empty_attempts_maps_to_no_target() {
        assert!(matches!(exhausted_error("gpt-x", &[]), ApiError::NoTarget(_)));
    }

    #[test]
    fn exhausted_error_all_breaker_skipped_maps_to_no_target() {
        // 全被熔断跳过:从未真正发起请求,对外应为 NoTarget 而非带 last_status=-1 的 AllFailed。
        let attempts = vec![skipped_attempt()];
        assert!(matches!(exhausted_error("gpt-x", &attempts), ApiError::NoTarget(_)));
    }

    #[test]
    fn exhausted_error_with_real_attempts_picks_last_real() {
        let attempts = vec![
            RequestAttempt { kind: "openai".into(), provider: "p1".into(), base_url: "https://u1".into(), upstream_model: "m".into(), weight: 100, status: 503, latency_ms: 10, error: "upstream down".into() },
            RequestAttempt { kind: "skipped".into(), provider: "p2".into(), base_url: "https://u2".into(), upstream_model: "m".into(), weight: 100, status: -1, latency_ms: 0, error: "breaker open, skip".into() },
        ];
        let e = exhausted_error("gpt-x", &attempts);
        // 末尾的 skipped 条目应被过滤,取末次真实尝试(503)。
        assert!(matches!(e, ApiError::AllFailed { last_status: 503, ref last_error, .. } if last_error == "upstream down"));
    }

    #[test]
    fn no_cache_requested_matches_only_exact_header() {
        let mut h = HeaderMap::new();
        assert!(!no_cache_requested(&h), "无头时不应触发逃生口");
        h.insert("x-relay-cache-control", axum::http::HeaderValue::from_static("no-cache"));
        assert!(no_cache_requested(&h));
        h.insert("x-relay-cache-control", axum::http::HeaderValue::from_static("No-Cache"));
        assert!(no_cache_requested(&h), "头部名不区分大小写");
        h.insert("x-relay-cache-control", axum::http::HeaderValue::from_static("max-age=0"));
        assert!(!no_cache_requested(&h), "非 no-cache 值不触发");
    }

    #[test]
    fn validate_chat_payload_rejects_missing_messages() {
        let req = serde_json::json!({"model": "m", "max_tokens": 10});
        assert!(matches!(
            validate_chat_payload(&req),
            Err(ApiError::BadRequest(ref m)) if m.contains("missing `messages`")
        ));
    }

    #[test]
    fn validate_chat_payload_rejects_empty_messages() {
        let req = serde_json::json!({"model": "m", "max_tokens": 10, "messages": []});
        assert!(matches!(
            validate_chat_payload(&req),
            Err(ApiError::BadRequest(ref m)) if m.contains("不能为空数组")
        ));
    }

    #[test]
    fn validate_chat_payload_rejects_non_array_messages() {
        let req = serde_json::json!({"model": "m", "max_tokens": 10, "messages": "hi"});
        assert!(matches!(
            validate_chat_payload(&req),
            Err(ApiError::BadRequest(ref m)) if m.contains("必须为数组")
        ));
    }

    #[test]
    fn validate_chat_payload_rejects_stream_and_max_tokens_type_errors() {
        let bad_stream = serde_json::json!({"model": "m", "max_tokens": 10, "messages": [{"role":"user","content":"hi"}], "stream": "yes"});
        assert!(matches!(
            validate_chat_payload(&bad_stream),
            Err(ApiError::BadRequest(ref m)) if m.contains("`stream` 必须为布尔值")
        ));
        let bad_maxtok = serde_json::json!({"model": "m", "max_tokens": "100", "messages": [{"role":"user","content":"hi"}]});
        assert!(matches!(
            validate_chat_payload(&bad_maxtok),
            Err(ApiError::BadRequest(ref m)) if m.contains("`max_tokens` 必须为正整数")
        ));
    }

    #[test]
    fn validate_chat_payload_accepts_valid_payload() {
        let req = serde_json::json!({"model": "m", "max_tokens": 10, "messages": [{"role":"user","content":"hi"}], "stream": true});
        assert!(validate_chat_payload(&req).is_ok());
    }

    // ---- 缺失 usage 的本地估算 ----

    #[test]
    fn text_weight_counts_cjk_as_one_token_per_char() {
        // 2 个汉字 = 8 权重 = 2 token
        assert_eq!(text_weight("你好"), 8);
        assert_eq!(weight_to_tokens(8), 2);
        // 5 个 ASCII 字符 = 5 权重,向上取整到 2 token(不是 1)
        assert_eq!(text_weight("hello"), 5);
        assert_eq!(weight_to_tokens(5), 2);
        // 空文本不产生用量
        assert_eq!(text_weight(""), 0);
        assert_eq!(weight_to_tokens(0), 0);
        // 混排:2 汉字(8) + 空格与单词(约 6 字符 → 6) = 14 → 4 token
        assert_eq!(text_weight("你好 relay"), 8 + 6);
    }

    #[test]
    fn json_text_weight_ignores_keys_and_structure() {
        let v = serde_json::json!({
            "role": "user",
            "content": "你好"
        });
        // 只算两个字符串值:user(4) + 你好(8) = 12;键名与括号不计
        assert_eq!(json_text_weight(&v), 12);
        // 嵌套数组同样递归累加
        let multi = serde_json::json!({"messages": [{"content": "hi"}, {"content": "你好"}]});
        assert_eq!(json_text_weight(&multi), 2 + 8);
        // 非字符串值不参与
        assert_eq!(json_text_weight(&serde_json::json!({"n": 1, "ok": true, "nul": null})), 0);
    }

    #[test]
    fn fill_missing_usage_only_fills_when_absent() {
        // 上游给了真实值:一个字都不能改
        assert_eq!(fill_missing_usage(120, 80, 9_999, 9_999), (120, 80, false));
        // 全缺且有正文:按权重估算
        assert_eq!(fill_missing_usage(0, 0, 8, 5), (2, 2, true));
        // 全缺且无正文(空响应/纯错误):保持 0,不能凭空收费
        assert_eq!(fill_missing_usage(0, 0, 0, 0), (0, 0, false));
        // 只有 output 缺:只补 output,已报的 input 原样保留
        assert_eq!(fill_missing_usage(120, 0, 500, 8), (120, 2, true));
    }

    #[test]
    fn openai_nonstream_output_weight_excludes_protocol_metadata() {
        let p = serde_json::json!({"choices": [{"finish_reason":"stop","message":{"role":"assistant","content":"你好","reasoning_content":"思考"}}]});
        // 只统计 content + reasoning_content(4 个汉字 = 4 tokens),不含 role / finish_reason。
        assert_eq!(weight_to_tokens(openai_output_weight(&p)), 4);
        let empty = serde_json::json!({"choices": [{"message":{"role":"assistant","content":""}}]});
        assert_eq!(openai_output_weight(&empty), 0);
    }

    #[test]
    fn anthropic_nonstream_output_weight_counts_content_blocks() {
        let p = serde_json::json!({"content":[{"type":"text","text":"hello"},{"type":"thinking","thinking":"思考"}]});
        assert!(weight_to_tokens(anthropic_output_weight(&p)) >= 7);
        assert_eq!(anthropic_output_weight(&serde_json::json!({"content":[]})), 0);
    }

    #[test]
    fn sse_rewriter_accumulates_streamed_content_weight() {
        let mut rw = SseRewriter::new(SseFlavor::OpenaiChat);
        let mut input = 0u32;
        let mut output = 0u32;
        // 两个内容 chunk:每个 2 个汉字
        rw.feed("data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n".as_bytes(), "m", &mut input, &mut output);
        rw.feed("data: {\"choices\":[{\"delta\":{\"content\":\"世界\"}}]}\n\n".as_bytes(), "m", &mut input, &mut output);
        assert_eq!(rw.out_weight(), 16, "4 个汉字应为 16 权重(4 token)");
        assert_eq!(weight_to_tokens(rw.out_weight()), 4);
        // 带 usage 的尾帧:观测值就位,权重继续累加但结算会优先用观测值
        rw.feed("data: {\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":22}}\n\n".as_bytes(), "m", &mut input, &mut output);
        assert_eq!((input, output), (11, 22));
    }

    #[test]
    fn sse_rewriter_accumulates_anthropic_text_delta() {
        let mut rw = SseRewriter::new(SseFlavor::AnthropicPassthrough);
        let mut input = 0u32;
        let mut output = 0u32;
        rw.feed("data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"你好\"}}\n\n".as_bytes(), "m", &mut input, &mut output);
        assert_eq!(rw.out_weight(), 8);
        assert_eq!((input, output), (0, 0), "该路径的 usage 只从 message_start/message_delta 取");
    }
}
