const TOKEN_KEY = "relay_portal_token";

// 子路径反代兼容:部署在 https://host/relay/portal/ 这类前缀下时,从地址栏探测出 "/relay"。
// 根路径部署(路径以 /portal 开头)时为空串,fetch 行为与从前完全一致。
export const SITE_PREFIX = (() => {
  const m = window.location.pathname.match(/^(.+?)\/portal(?=\/|$)/);
  return m?.[1] ?? "";
})();

export const getToken = () => localStorage.getItem(TOKEN_KEY);
export const setToken = (t: string) => localStorage.setItem(TOKEN_KEY, t);
export const clearToken = () => localStorage.removeItem(TOKEN_KEY);

/** 网关健康与版本(公开端点,无需鉴权;用于界面角落展示服务版本)。 */
export const healthz = (): Promise<{ status: string; version: string }> =>
  fetch(SITE_PREFIX + "/healthz").then((r) => (r.ok ? r.json() : { status: "?", version: "" })).catch(() => ({ status: "?", version: "" }));

async function req(path: string, opts: RequestInit = {}) {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    ...((opts.headers as Record<string, string>) || {}),
  };
  const t = getToken();
  if (t) headers["Authorization"] = `Bearer ${t}`;
  const res = await fetch(SITE_PREFIX + path, { ...opts, headers });
  const text = await res.text();
  const data = text ? JSON.parse(text) : {};
  if (!res.ok) {
    // 全局 401:登录态失效时清 token 并广播,由 App 监听跳回登录页(排除登录/注册等匿名接口)。
    if (res.status === 401 && !path.includes("/auth/")) {
      clearToken();
      window.dispatchEvent(new Event("relay:auth-expired"));
    }
    const err: any = new Error(data?.error?.message || res.statusText);
    err.status = res.status;
    throw err;
  }
  return data;
}

export interface KeyInfo {
  id: string;
  interface_kind: string;
  key_prefix: string;
  key_plain?: string | null;
  revoked: boolean;
  created_at: string;
  /** 0=启用 1=待审批 */
  status?: number;
  /** true = 新建/刷新的 Key 尚待管理员批准,批准前调用接口会 401 */
  pending_approval?: boolean;
  /** 允许调用的模型范围;null/空 = 不限(组内全部) */
  allowed_models?: string[] | null;
}

/** 创建/轮换 Key 的响应:明文仅本次返回;待审批开启时 status=1 */
export interface KeyMutationResp {
  id: string;
  key: string;
  key_prefix: string;
  status?: number;
  pending_approval?: boolean;
}

/** 模型广场卡片:聚合同名部署后的展示信息。价格 null 表示上游未定价。 */
export interface ModelCard {
  name: string;
  labels: string[];
  tags: string[];
  context_length: number | null;
  multiplier: number;
  cache: boolean;
  upstreams: number;
  group_concurrency: number;
  input_price: number | null;
  output_price: number | null;
  description: string | null;
}

/** 单模型最近 N 小时的性能分桶（由 request_logs 聚合）。 */
export interface ModelPerfBucket {
  ts: number;
  requests: number;
  success: number;
  failed: number;
  aborted?: number;
  success_rate: number | null;
  avg_first_token_ms: number | null;
  avg_latency_ms: number | null;
  tps: number | null;
  output_tokens: number;
}

export interface ModelPerformance {
  model: string;
  window_hours: number;
  from_ts: number;
  to_ts: number;
  generated_at: number;
  requests: number;
  success: number;
  failed: number;
  aborted?: number;
  success_rate: number | null;
  avg_first_token_ms: number | null;
  avg_latency_ms: number | null;
  tps: number | null;
  timing_samples?: number;
  first_token_samples?: number;
  truncated?: boolean;
  anomalies: number;
  buckets: ModelPerfBucket[];
}

export interface UsageSummary {
  requests: number;
  input_tokens: number;
  output_tokens: number;
  charged_tokens: number;
  cost_usd: number;
}

/** 我的套餐与实时用量(limit 为 null = 不限;source = 限额来源:用户/用户组/全局默认)。 */
export interface QuotaInfo {
  plan: { id: number; name: string } | null;
  balance: number;
  /** 套餐余量桶(临期优先扣减;expired=true 的桶不再可用) */
  plan_buckets?: { id: string; plan_name: string; remaining_tokens: number; expires_at: number; expired: boolean }[];
  concurrency: { limit: number | null; used: number; source?: string };
  rpm: { limit: number | null; used: number; source?: string };
  tpm: { limit: number | null; used: number; source?: string };
  budget: {
    daily: { limit: number | null; used: number; source?: string };
    monthly: { limit: number | null; used: number; source?: string };
  };
}

/** 可购买套餐(门户「套餐充值」区) */
export interface PlanCard {
  id: string; name: string; token_quota: number; validity_days: number;
  price_cents: number; description: string | null;
  reset_period?: "none" | "daily" | "weekly" | "monthly";
  purchase_limit?: number;
  acquired_count?: number;
  limit_reached?: boolean;
}

export interface TopupQuote {
  amount_cents: number; base_tokens: number; bonus_bps: number; bonus_tokens: number; total_tokens: number;
}

export interface TopupOptions {
  enabled: boolean; tokens_per_yuan: number; min_cents: number; max_cents: number;
  bonus_tiers: { min_cents: number; bonus_bps: number }[];
  presets: TopupQuote[];
}

/** 门户「我的订单」一行。金额单位分,时间为秒级时间戳。 */
export interface MyOrder {
  order_id: string;
  plan_id: string | null;
  tokens: number;
  amount_cents: number;
  status: "pending" | "paid" | "failed" | string;
  trade_no: string | null;
  created_at: number;
  paid_at: number | null;
}

export const api = {
  me: () => req("/portal/api/me"),
  plans: (): Promise<{ data: PlanCard[] }> => req("/portal/api/plans"),
  /** 下单。免费套餐(price=0)不走支付渠道,后端直接发放并返回 {free:true},没有订单号。 */
  createPaymentOrder: (plan_id: string): Promise<{
    free?: boolean; order_id?: string; status?: string; pay_url?: string | null;
  }> => req("/portal/api/payments/orders", { method: "POST", body: JSON.stringify({ plan_id }) }),
  topupOptions: (): Promise<TopupOptions> => req("/portal/api/topup"),
  topupQuote: (amount_cents: number): Promise<TopupQuote> =>
    req(`/portal/api/topup/quote?amount_cents=${amount_cents}`),
  createTopupOrder: (amount_cents: number): Promise<{
    order_id?: string; status?: string; pay_url?: string | null; tokens?: number; amount_cents?: number;
  }> => req("/portal/api/payments/orders", { method: "POST", body: JSON.stringify({ amount_cents }) }),
  /** 我的支付订单:支付成功但额度未到账时,用户靠这里的订单号找管理员核对。 */
  myOrders: (limit = 20): Promise<{ data: MyOrder[] }> =>
    req(`/portal/api/payments/orders?limit=${limit}`),
  balance: () => req("/portal/api/balance"),
  keys: (): Promise<{ data: KeyInfo[] }> => req("/portal/api/keys"),
  createKey: (interface_kind: string): Promise<KeyMutationResp> =>
    req("/portal/api/keys", { method: "POST", body: JSON.stringify({ interface_kind }) }),
  rotateKey: (interface_kind: string): Promise<KeyMutationResp> =>
    req("/portal/api/keys/rotate", { method: "POST", body: JSON.stringify({ interface_kind }) }),
  models: (): Promise<{ data: ModelCard[] }> => req("/portal/api/models"),
  modelPerformance: (model: string, hours = 24): Promise<ModelPerformance> =>
    req(`/portal/api/model-performance?model=${encodeURIComponent(model)}&hours=${hours}`),
  summary: (): Promise<{ granted: number; used: number; balance: number }> => req("/portal/api/summary"),
  quota: (): Promise<QuotaInfo> => req("/portal/api/quota"),
  changePassword: (old_password: string, new_password: string) =>
    req("/portal/api/auth/change_password", { method: "POST", body: JSON.stringify({ old_password, new_password }) }),
  series: (days?: number): Promise<{ data: { ts: number; tokens: number; input_tokens: number; output_tokens: number; cost_usd: number; calls: number }[] }> =>
    req(`/portal/api/series${typeof days === "number" ? `?days=${days}` : ""}`),
  usage: (
    page?: number,
    pageSize?: number,
    filters?: { model?: string; status?: "ok" | "fail"; start?: number; end?: number },
  ): Promise<{ data: any[]; summary?: UsageSummary; total: number; page: number; page_size: number; total_pages: number }> => {
    const qs = new URLSearchParams();
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    if (filters?.model) qs.set("model", filters.model);
    if (filters?.status) qs.set("status", filters.status === "ok" ? "true" : "false");
    if (typeof filters?.start === "number") qs.set("start", String(filters.start));
    if (typeof filters?.end === "number") qs.set("end", String(filters.end));
    const s = qs.toString();
    return req(`/portal/api/usage${s ? "?" + s : ""}`);
  },
  rewards: (): Promise<RewardInfo> => req("/portal/api/rewards"),
  claimReward: (task_id: number, evidence?: string) =>
    req("/portal/api/rewards", { method: "POST", body: JSON.stringify({ task_id, evidence }) }),
  config: (): Promise<{ rewards_enabled: boolean; registration_enabled?: boolean; github_oauth_enabled?: boolean; currency?: "usd" | "cny"; cny_rate?: number }> => req("/portal/api/config"),
};

/** 费用展示格式化:按全局币种设置把 cost_usd 换算为展示值(cny 时乘汇率)。 */
export function makeCostFormatter(currency: "usd" | "cny" | undefined, cnyRate: number | undefined) {
  const rate = currency === "cny" && cnyRate && cnyRate > 0 ? cnyRate : 1;
  const symbol = currency === "cny" ? "¥" : "$";
  return (usd: number | null | undefined): string => {
    if (usd == null) return "—";
    return `${symbol}${(usd * rate).toFixed(4)}`;
  };
}

export type EvidenceType = "screenshot" | "link" | "text" | "none";

export interface RewardTask {
  id: number;
  title: string;
  description: string | null;
  evidence_type: EvidenceType;
  variable: boolean;
  reward_tokens: number;
  reward_min: number;
  reward_max: number;
  link_url: string | null;
  enabled: boolean;
  sort: number;
}

export interface RewardClaim {
  id: string;
  task_id: number | null;
  title: string | null;
  evidence: string | null;
  reward_tokens: number;
  status: number; // 0=待审 1=已通过 2=已驳回
  review_note: string | null;
  created_at: string;
  reviewed_at: string | null;
}

export interface RewardInfo {
  tasks: RewardTask[];
  claims: RewardClaim[];
}

export interface ChatMsg {
  role: string;
  content: string;
  reasoning?: string;
}

export interface ChatDelta {
  content?: string;
  reasoning?: string;
}

/** 流式对话:逐段回调 onDelta(content / reasoning 思考过程);经门户 JWT 调用网关数据面。 */
export async function chatStream(
  model: string,
  messages: ChatMsg[],
  onDelta: (d: ChatDelta) => void,
  signal?: AbortSignal
): Promise<void> {
  const res = await fetch(SITE_PREFIX + "/portal/api/chat", {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${getToken()}`,
    },
    body: JSON.stringify({ model, stream: true, messages }),
    signal,
  });
  if (!res.ok || !res.body) {
    const t = await res.text();
    let msg = t || res.statusText;
    // 优先取后端结构化错误文案;解析失败则回退原文,避免把整段 JSON 直接抛给界面。
    try { const j = JSON.parse(t); msg = j?.error?.message || j?.message || msg; } catch { /* 非 JSON,沿用原文 */ }
    throw new Error(msg || "请求失败");
  }
  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    let idx: number;
    while ((idx = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, idx).trim();
      buf = buf.slice(idx + 1);
      if (!line.startsWith("data:")) continue;
      const payload = line.slice(5).trim();
      if (!payload || payload === "[DONE]") continue;
      try {
        const j = JSON.parse(payload);
        const d = j?.choices?.[0]?.delta;
        if (!d) continue;
        // 思考过程:兼容主流字段名 reasoning_content(DeepSeek 等)/ reasoning(OpenRouter 等)/ thinking。
        const reasoning = d.reasoning_content ?? d.reasoning ?? d.thinking;
        if (d.content || reasoning) onDelta({ content: d.content || undefined, reasoning: reasoning || undefined });
      } catch { /* 跳过非 JSON 行 */ }
    }
  }
}
