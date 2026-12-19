const TOKEN_KEY = "relay_admin_token";

// 子路径反代兼容:部署在 https://host/relay/admin/ 这类前缀下时,从地址栏探测出 "/relay"。
// 根路径部署(路径以 /admin 开头)时为空串,fetch 行为与从前完全一致。
export const SITE_PREFIX = (() => {
  const m = window.location.pathname.match(/^(.+?)\/admin(?=\/|$)/);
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
    // 凭证失效统一处理：清除本地 token 并广播，由 App 切回登录页（登录接口自身的 401 除外）。
    if (res.status === 401 && !path.includes("/auth/login")) {
      clearToken();
      window.dispatchEvent(new Event("relay:auth-expired"));
    }
    const err: any = new Error(data?.error?.message || res.statusText);
    err.status = res.status;
    throw err;
  }
  return data;
}

export interface UserRow {
  id: string;
  username: string | null;
  /** 显示名(中文昵称):平台展示优先它,空则回退登录用户名 */
  display_name?: string | null;
  email: string | null;
  phone: string | null;
  status: number;
  balance: number;
  /** 套餐余量(未过期额度桶;与主余额分列) */
  plan_balance?: number;
  /** 可用余额 = 主余额 + 套餐余量(与门户概览「余额」同口径) */
  available_balance?: number;
  used: number;
  today: number;
  used_month: number;
  granted: number;
  concurrency_limit: number | null;
  /** 原始显式值(未与运行时生效值合并):编辑回显用,null = 继承用户组/全局 */
  concurrency_limit_raw?: number | null;
  rpm_limit?: number | null;
  tpm_limit?: number | null;
  group_id: number;
  budget_daily_tokens: number | null;
  budget_monthly_tokens: number | null;
  source: string | null;
  created_at: string;
  /** 所属用户组(限额模板);0/null = 未挂组 */
  user_group_id?: number | null;
  user_group_name?: string | null;
  /** false = 仍在使用初始密码 */
  password_changed?: boolean;
  /** 实际生效的初始密码明文;仅未改密时非空 */
  initial_password?: string | null;
}

/** 用户组(限额模板):控制"能用多少"——并发/速率/预算;null = 继承全局默认,0 = 显式不限 */
export interface UserGroupRow {
  id: number;
  name: string;
  max_concurrency: number | null;
  rpm_limit: number | null;
  tpm_limit: number | null;
  budget_daily_tokens: number | null;
  budget_monthly_tokens: number | null;
  member_count: number;
  /** 绑定的有序模型组 id(下标即优先级,0=最高);空 = 沿用用户直属模型组 */
  model_group_ids: number[];
  /** 默认套餐 id(注册/入组自动发放);null = 未配置 */
  default_plan_id: string | null;
  /** 绑定的套餐 id 集合(该组用户可充值范围) */
  plan_ids: string[];
  created_at: string;
}

export interface UserGroupPayload {
  name: string;
  max_concurrency?: number | null;
  rpm_limit?: number | null;
  tpm_limit?: number | null;
  budget_daily_tokens?: number | null;
  budget_monthly_tokens?: number | null;
  /** 绑定的有序模型组 id 列表(覆盖式);不传 = 不改动 */
  model_group_ids?: number[];
  /** 默认套餐 id(覆盖式,null=清除);不传 = 不改动 */
  default_plan_id?: string | null;
  /** 绑定的套餐 id 集合(覆盖式);不传 = 不改动 */
  plan_ids?: string[];
}

export interface ModelRow {
  id: number;
  label: string | null;
  kind: string | null;
  base_url: string | null;
  upstream_model: string;
  provider?: string | null;
  api_key?: string | null;
  input_price: number | null;
  output_price: number | null;
  context_length: number | null;
  tags: string | null;
  description?: string | null;
}

export interface ProviderRow {
  name: string;
  kind: string;
  base_url: string;
  display_name?: string | null;
  /** null = 继承全局上游并发;0 = 不限 */
  max_concurrency: number | null;
  /** 最近一次批量校验结果:null=从未校验;1=全部通过(健康);0=存在失败 */
  last_test_ok?: number | null;
  /** 最近一次校验时间("@unix秒" 或 ISO 字符串) */
  last_test_at?: string | null;
  model_count: number;
}

/** 供应商展开列表里的模型行（含价格，$/1M tokens）。 */
export interface ProviderModelRow {
  id: number;
  upstream_model: string;
  label: string | null;
  input_price: number | null;
  output_price: number | null;
  context_length: number | null;
  tags: string | null;
  description?: string | null;
}

export type ProviderHealthStatus = "ok" | "degraded" | "down" | "broken" | "idle";

export interface ProviderHealthItem {
  provider: string;
  kind: string;
  base_url: string;
  key_fingerprint: string;
  requests: number;
  success: number;
  fail_unavailable: number;
  fail_other: number;
  success_rate: number;
  avg_ms: number;
  p95_ms: number;
  p99_ms: number;
  status: ProviderHealthStatus;
  breaker: {
    fail_count: number;
    threshold: number;
    is_broken: boolean;
    recover_remaining_ms: number;
    window_secs: number;
  } | null;
}

export interface ProviderHealthResp {
  range_secs: number;
  sampled_at: number;
  items: ProviderHealthItem[];
}

export interface GroupRow { id: number; name: string; is_active: boolean; strategy: string; max_concurrency: number }

export interface TimeRuleRow {
  id: number;
  group_id: number;
  name: string;
  weekdays: string;
  start_time: string;
  end_time: string;
  multiplier: number;
  weight_map: string | null;
  active: boolean;
}

export interface TimeRulePayload {
  name: string;
  weekdays?: string;
  start_time: string;
  end_time: string;
  multiplier?: number;
  weight_map?: string | null;
  active?: boolean;
}

export interface RouteRow {
  id: number;
  public_name: string;
  model_id: number;
  /** 优先级档位:数值越大越优先;只有更高档全部失败才降档,同档内才按负载策略分流 */
  priority: number;
  weight: number;
  multiplier: number;
  provider: string;
  upstream_model: string;
  label: string | null;
  /** L1 路由级语义缓存 opt-in */
  cache_enabled: boolean;
}

export interface ImportRoutePayload {
  public_name: string;
  kind: string;
  base_url: string;
  upstream_model: string;
  priority?: number;
  weight?: number;
  multiplier?: number;
}

export interface ImportGroupPayload {
  name: string;
  strategy?: string;
  routes: ImportRoutePayload[];
  time_rules?: TimeRulePayload[];
}

export interface ImportPreviewRow {
  name: string;
  action: "create" | "overwrite";
  existing_routes: number;
  routes: number;
  time_rules: number;
  missing_models: { public_name: string; kind: string; base_url: string; upstream_model: string }[];
}

export interface ImportPreviewResp {
  data: ImportPreviewRow[];
  summary: { groups: number; create: number; overwrite: number; routes: number; time_rules: number; skipped_routes: number };
}

/** 用户门户 API Key(管理端视角);status 0=启用 1=待审批;allowed_models 空数组=不限;key_masked=脱敏展示(前缀+后缀) */
export interface AdminKeyRow {
  id: string;
  user_id: string;
  username: string | null;
  phone: string | null;
  interface_kind: string;
  key_prefix: string;
  key_masked: string;
  revoked: boolean;
  status: number;
  allowed_models: string[];
  created_at: string;
}

/** 管理员专属 Key(供脚本/自动化调用管理接口) */
export interface AdminApiKeyRow {
  id: number;
  name: string;
  key_prefix: string;
  revoked: boolean;
  last_used_at: string | null;
  created_at: string;
}

export const api = {
  // 管理员一键切换门户:无同名门户账号时自动创建,仍签发独立 portal 令牌。
  portalSso: (): Promise<{ role: string; token: string; username: string; created?: boolean }> =>
    req("/admin/api/portal-sso", { method: "POST" }),

  overview: (): Promise<OverviewResp> => req("/admin/api/overview"),
  overviewSeries: (granularity: "day" | "week" | "month"): Promise<{ granularity: string; data: OverviewSeriesPoint[] }> =>
    req(`/admin/api/overview/series?granularity=${granularity}`),

  users: (page?: number, pageSize?: number, q?: string): Promise<{ data: UserRow[]; total: number; page: number; page_size: number; total_pages: number }> => {
    const qs = new URLSearchParams();
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    if (q && q.trim()) qs.set("q", q.trim());
    const s = qs.toString();
    return req(`/admin/api/users${s ? "?" + s : ""}`);
  },
  createUser: (body: { username: string; display_name?: string; password: string; email?: string; phone?: string; group_id?: number; user_group_id?: number; grant_tokens?: number; concurrency_limit?: number; rpm_limit?: number; tpm_limit?: number; budget_daily_tokens?: number; budget_monthly_tokens?: number }) =>
    req("/admin/api/users", { method: "POST", body: JSON.stringify(body) }),
  patchUser: (id: string, body: any) =>
    req(`/admin/api/users/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  deleteUser: (id: string) => req(`/admin/api/users/${id}`, { method: "DELETE" }),
  userSeries: (id: string, days?: number): Promise<{ data: { ts: number; tokens: number; calls: number }[] }> =>
    req(`/admin/api/users/${id}/series${typeof days === "number" ? `?days=${days}` : ""}`),
  userUsage: (id: string, page?: number, pageSize?: number): Promise<{ data: any[]; total: number; page: number; page_size: number; total_pages: number }> => {
    const qs = new URLSearchParams();
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    const s = qs.toString();
    return req(`/admin/api/users/${id}/usage${s ? "?" + s : ""}`);
  },
  /** 管理员重置用户密码:生成 16 位新密码并返回明文(已存档,后台可再次查看) */
  resetUserPassword: (id: string): Promise<{ initial_password: string }> =>
    req(`/admin/api/users/${id}/reset-password`, { method: "POST" }),

  // ---- API 密钥(用户 Key 治理:审批/模型范围/吊销,均即时生效) ----
  allKeys: (page?: number, pageSize?: number, status?: "enabled" | "pending" | "revoked", kw?: string): Promise<{ data: AdminKeyRow[]; total: number; page: number; page_size: number; total_pages: number }> => {
    const qs = new URLSearchParams();
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    if (status) qs.set("status", status);
    if (kw && kw.trim()) qs.set("kw", kw.trim());
    const s = qs.toString();
    return req(`/admin/api/keys${s ? "?" + s : ""}`);
  },
  patchKey: (id: string, body: { allowed_models?: string[]; approved?: boolean }) =>
    req(`/admin/api/keys/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  revokeKey: (id: string) => req(`/admin/api/keys/${id}`, { method: "DELETE" }),

  // ---- 管理员专属 Key(明文仅创建时返回一次;上限 10 把) ----
  adminKeys: (): Promise<{ data: AdminApiKeyRow[] }> => req("/admin/api/admin-keys"),
  createAdminKey: (name: string): Promise<{ id: number; key: string; key_prefix: string }> =>
    req("/admin/api/admin-keys", { method: "POST", body: JSON.stringify({ name }) }),
  revokeAdminKey: (id: number) => req(`/admin/api/admin-keys/${id}`, { method: "DELETE" }),

  // ---- 用户组(限额模板):null = 继承全局默认,0 = 显式不限 ----
  userGroups: (): Promise<{ data: UserGroupRow[]; defaults: { concurrency_limit: number; rpm_limit: number; tpm_limit: number } }> =>
    req("/admin/api/user-groups"),
  addUserGroup: (body: UserGroupPayload) =>
    req("/admin/api/user-groups", { method: "POST", body: JSON.stringify(body) }),
  patchUserGroup: (id: number, body: UserGroupPayload) =>
    req(`/admin/api/user-groups/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  deleteUserGroup: (id: number) => req(`/admin/api/user-groups/${id}`, { method: "DELETE" }),

  // ---- 上游供应商(Provider) ----
  // q 非空时由服务端按名称/地址/展示名跨页搜索。
  providers: (page?: number, page_size?: number, q?: string): Promise<{ data: ProviderRow[]; page: number; page_size: number; total: number; total_pages: number }> =>
    req(`/admin/api/providers?page=${page || 1}&page_size=${page_size || 20}${q ? `&q=${encodeURIComponent(q)}` : ""}`),
  providerModels: (name: string): Promise<{ data: ProviderModelRow[] }> => req(`/admin/api/providers/${name}/models`),
  deleteProvider: (name: string) => req(`/admin/api/providers/${name}`, { method: "DELETE" }),
  updateProvider: (name: string, body: { base_url: string; api_key?: string; display_name?: string | null; headers?: string; max_concurrency?: number | null }) =>
    req(`/admin/api/providers/${name}`, { method: "PUT", body: JSON.stringify(body) }),

  models: (): Promise<{ data: ModelRow[] }> => req("/admin/api/models"),
  modelNames: (): Promise<{ data: string[] }> => req("/admin/api/model-names"),
  addModel: (body: { label?: string; kind: string; base_url: string; api_key?: string; upstream_model: string; input_price?: number | null; output_price?: number | null; display_name?: string; headers?: string; max_concurrency?: number | null }) =>
    req("/admin/api/models", { method: "POST", body: JSON.stringify(body) }),
  updateModel: (id: number, body: { kind: string; base_url: string; api_key?: string; upstream_model: string; label?: string; input_price?: number | null; output_price?: number | null; context_length?: number | null; tags?: string; description?: string | null }) =>
    req(`/admin/api/models/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  versionCheck: (): Promise<{ current: string; latest: string | null; has_update: boolean; release_url?: string; error?: string }> =>
    req("/admin/api/version/check"),
  deleteModel: (id: number) => req(`/admin/api/models/${id}`, { method: "DELETE" }),
  deleteModelsBatch: (ids: number[]): Promise<{ ok: boolean; deleted: number }> =>
    req("/admin/api/models/batch-delete", { method: "POST", body: JSON.stringify({ ids }) }),
  // 30s 客户端兜底超时:后端单模型测试 15s 封顶,若连接层挂起(网关冷启动等)不让整批校验被无限阻塞。
  testModel: (id: number): Promise<{ ok: boolean; latency_ms?: number; error?: string; note?: string; probe_kind?: "chat" | "embeddings" | "connectivity"; forward_supported?: boolean }> =>
    req(`/admin/api/models/${id}/test`, { method: "POST", signal: AbortSignal.timeout(30_000) }),
  fetchModelList: (body: { kind: string; base_url: string; api_key?: string; provider?: string }): Promise<{ ok: boolean; models?: string[]; error?: string }> =>
    req("/admin/api/models/fetch-list", { method: "POST", body: JSON.stringify(body) }),
  addModelsBatch: (body: { kind: string; base_url: string; api_key?: string; display_name?: string; headers?: string; max_concurrency?: number | null; models: { upstream_model: string; label?: string; input_price?: number | null; output_price?: number | null }[] }): Promise<{ ok: boolean; provider?: string; provider_created?: boolean; added?: number; skipped?: number }> =>
    req("/admin/api/models/batch", { method: "POST", body: JSON.stringify(body) }),
  addModelsToProvider: (name: string, models: { upstream_model: string; label?: string; input_price?: number | null; output_price?: number | null }[]): Promise<{ ok: boolean; added?: number; skipped?: number }> =>
    req(`/admin/api/providers/${encodeURIComponent(name)}/models/batch`, { method: "POST", body: JSON.stringify({ models }) }),
  providerExists: (base_url: string, api_key?: string): Promise<{ exists: boolean; name?: string; models?: string[] }> =>
    req("/admin/api/providers/exists", { method: "POST", body: JSON.stringify({ base_url, api_key }) }),
  providerHealth: (rangeSecs = 3600): Promise<ProviderHealthResp> =>
    req(`/admin/api/providers/health?range_secs=${rangeSecs}`),
  /** 持久化供应商最近一次批量校验结果(健康徽标在无请求时展示用) */
  providerTestResult: (name: string, ok: boolean): Promise<{ ok: boolean }> =>
    req(`/admin/api/providers/${encodeURIComponent(name)}/test-result`, { method: "POST", body: JSON.stringify({ ok }) }),

  groups: (): Promise<{ data: GroupRow[] }> => req("/admin/api/groups"),
  addGroup: (name: string, maxConcurrency = 0): Promise<{ ok: boolean; id: number }> =>
    req("/admin/api/groups", { method: "POST", body: JSON.stringify({ name, max_concurrency: maxConcurrency }) }),
  deleteGroup: (id: number) => req(`/admin/api/groups/${id}`, { method: "DELETE" }),
  activateGroup: (id: number) => req(`/admin/api/groups/${id}/activate`, { method: "POST" }),
  renameGroup: (id: number, name: string, maxConcurrency?: number) =>
    req(`/admin/api/groups/${id}`, { method: "PATCH", body: JSON.stringify({ name, ...(maxConcurrency === undefined ? {} : { max_concurrency: maxConcurrency }) }) }),
  setGroupStrategy: (id: number, strategy: string) =>
    req(`/admin/api/groups/${id}/strategy`, { method: "POST", body: JSON.stringify({ strategy }) }),

  timeRules: (groupId: number): Promise<{ data: TimeRuleRow[] }> => req(`/admin/api/groups/${groupId}/time-rules`),
  addTimeRule: (groupId: number, body: TimeRulePayload) =>
    req(`/admin/api/groups/${groupId}/time-rules`, { method: "POST", body: JSON.stringify(body) }),
  updateTimeRule: (groupId: number, ruleId: number, body: TimeRulePayload) =>
    req(`/admin/api/groups/${groupId}/time-rules/${ruleId}`, { method: "PUT", body: JSON.stringify(body) }),
  deleteTimeRule: (groupId: number, ruleId: number) => req(`/admin/api/groups/${groupId}/time-rules/${ruleId}`, { method: "DELETE" }),

  routes: (groupId: number): Promise<{ data: RouteRow[] }> => req(`/admin/api/groups/${groupId}/routes`),
  addRoute: (groupId: number, body: { public_name: string; model_id: number; priority?: number; weight?: number; multiplier?: number; cache?: boolean }) =>
    req(`/admin/api/groups/${groupId}/routes`, { method: "POST", body: JSON.stringify(body) }),
  addRoutesBatch: (groupId: number, body: { routes: { public_name: string; model_id: number; priority?: number; weight?: number; multiplier?: number }[]; cache?: boolean }): Promise<{ ok: boolean; ids?: number[] }> =>
    req(`/admin/api/groups/${groupId}/routes/batch`, { method: "POST", body: JSON.stringify(body) }),
  updateRoute: (id: number, body: { public_name: string; model_id: number; priority?: number; weight?: number; multiplier?: number; cache?: boolean }) =>
    req(`/admin/api/routes/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  deleteRoute: (id: number) => req(`/admin/api/routes/${id}`, { method: "DELETE" }),
  batchDeleteRoutes: (ids: number[]) =>
    req("/admin/api/routes/batch-delete", { method: "POST", body: JSON.stringify({ ids }) }),
  batchUpdateRoutes: (ids: number[], body: { weight?: number; multiplier?: number }) =>
    req("/admin/api/routes/batch-update", { method: "POST", body: JSON.stringify({ ids, ...body }) }),

  groupsExport: () => req("/admin/api/groups/export"),
  groupExport: (id: number) => req(`/admin/api/groups/${id}/export`),
  importPreview: (body: { groups: ImportGroupPayload[] }): Promise<ImportPreviewResp> =>
    req("/admin/api/groups/import/preview", { method: "POST", body: JSON.stringify(body) }),
  groupsImport: (body: { groups: ImportGroupPayload[] }): Promise<{ ok: boolean; imported: { id: number; name: string; action: string; routes: number; time_rules: number; skipped_routes: number }[] }> =>
    req("/admin/api/groups/import", { method: "POST", body: JSON.stringify(body) }),

  usage: (page?: number, pageSize?: number, filters?: { model?: string; status?: "ok" | "fail"; start?: number; end?: number }): Promise<{ data: any[]; total: number; page: number; page_size: number; total_pages: number }> => {
    const qs = new URLSearchParams();
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    if (filters?.model && filters.model !== "all") qs.set("model", filters.model);
    if (filters?.status === "ok") qs.set("status", "true");
    if (filters?.status === "fail") qs.set("status", "false");
    if (typeof filters?.start === "number") qs.set("start", String(filters.start));
    if (typeof filters?.end === "number") qs.set("end", String(filters.end));
    const s = qs.toString();
    return req(`/admin/api/usage${s ? "?" + s : ""}`);
  },

  // ---- 用量分布(按供应商/用户/密钥聚合,top10) ----
  usageBreakdown: (): Promise<UsageBreakdownResp> => req("/admin/api/usage/breakdown"),

  rewards: (status?: "pending" | "approved" | "rejected", page?: number, pageSize?: number): Promise<RewardListResp> => {
    const qs = new URLSearchParams();
    if (status) qs.set("status", status);
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    const q = qs.toString();
    return req(`/admin/api/rewards${q ? "?" + q : ""}`);
  },
  reviewReward: (id: string, approve: boolean, note?: string, reward_tokens?: number) =>
    req(`/admin/api/rewards/${id}/review`, { method: "POST", body: JSON.stringify({ approve, note, reward_tokens }) }),

  rewardTasks: (): Promise<{ data: RewardTaskRow[] }> => req("/admin/api/reward-tasks"),
  createRewardTask: (body: RewardTaskBody) =>
    req("/admin/api/reward-tasks", { method: "POST", body: JSON.stringify(body) }),
  updateRewardTask: (id: number, body: RewardTaskBody) =>
    req(`/admin/api/reward-tasks/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  deleteRewardTask: (id: number) => req(`/admin/api/reward-tasks/${id}`, { method: "DELETE" }),

  changeAdminPassword: (old_password: string, new_password: string) =>
    req("/admin/api/auth/change-password", { method: "POST", body: JSON.stringify({ old_password, new_password }) }),

  emailSettings: (): Promise<EmailSettingsResp> => req("/admin/api/settings/email"),
  saveEmailSettings: (body: EmailSettingsBody) =>
    req("/admin/api/settings/email", { method: "POST", body: JSON.stringify(body) }),
  testEmail: (body: EmailSettingsBody & { test_to: string }): Promise<{ ok: boolean; error?: string }> =>
    req("/admin/api/settings/email/test", { method: "POST", body: JSON.stringify(body) }),
  githubOAuthSettings: (): Promise<{ enabled: boolean; client_id: string; redirect_uri: string; has_secret: boolean; ready: boolean }> =>
    req("/admin/api/settings/github-oauth"),
  saveGithubOAuthSettings: (body: { enabled: boolean; client_id: string; client_secret?: string; redirect_uri: string }): Promise<{ ok: boolean; ready: boolean }> =>
    req("/admin/api/settings/github-oauth", { method: "POST", body: JSON.stringify(body) }),

  fallbackSettings: (): Promise<FallbackSettingsResp> => req("/admin/api/settings/fallback"),
  saveFallbackSettings: (body: FallbackSettingsBody) =>
    req("/admin/api/settings/fallback", { method: "POST", body: JSON.stringify(body) }),

  breakerSettings: (): Promise<BreakerSettingsResp> => req("/admin/api/settings/breaker"),
  saveBreakerSettings: (body: BreakerSettingsBody) =>
    req("/admin/api/settings/breaker", { method: "POST", body: JSON.stringify(body) }),

  // ---- 语义缓存 ----
  cacheStats: (): Promise<CacheStatsResp> => req("/admin/api/cache/stats"),
  cacheHits: (limit?: number): Promise<{ hits: CacheHitRow[] }> =>
    req(`/admin/api/cache/hits${typeof limit === "number" ? `?limit=${limit}` : ""}`),
  clearCache: (): Promise<{ ok: boolean }> => req("/admin/api/cache/clear", { method: "POST" }),
  cacheSettings: (): Promise<CacheSettingsResp> => req("/admin/api/settings/cache"),
  saveCacheSettings: (body: CacheSettingsBody) =>
    req("/admin/api/settings/cache", { method: "POST", body: JSON.stringify(body) }),

  // ---- L2 语义缓存 embedding 供应商 ----
  embeddingSettings: (): Promise<EmbeddingSettingsResp> => req("/admin/api/settings/embedding"),
  saveEmbeddingSettings: (body: EmbeddingSettingsBody) =>
    req("/admin/api/settings/embedding", { method: "POST", body: JSON.stringify(body) }),
  testEmbedding: (
    body: EmbeddingSettingsBody & { test_text?: string },
  ): Promise<{ ok: boolean; dim?: number; error?: string }> =>
    req("/admin/api/settings/embedding/test", { method: "POST", body: JSON.stringify(body) }),

  // ---- 日志设置(含请求链路存储后端:sqlite | elasticsearch,切换后需重启生效) ----
  loggingSettings: (): Promise<LoggingSettingsResp> => req("/admin/api/settings/logging"),
  saveLoggingSettings: (body: LoggingSettingsBody) =>
    req("/admin/api/settings/logging", { method: "POST", body: JSON.stringify(body) }),
  testEsConnection: (body: {
    elasticsearch_url?: string;
    elasticsearch_index_prefix?: string;
    elasticsearch_username?: string;
    elasticsearch_password?: string;
  }): Promise<{ ok: boolean; latency_ms?: number; cluster_name?: string; health?: string; error?: string }> =>
    req("/admin/api/settings/logging/test-es", { method: "POST", body: JSON.stringify(body) }),

  // ---- 全局默认限额(用户/用户组未显式配置时生效) ----
  defaultsSettings: (): Promise<{ concurrency_limit: number; rpm_limit: number; tpm_limit: number }> =>
    req("/admin/api/settings/defaults"),
  saveDefaultsSettings: (body: { concurrency_limit: number; rpm_limit: number; tpm_limit: number }) =>
    req("/admin/api/settings/defaults", { method: "POST", body: JSON.stringify(body) }),

  // ---- 计费显示(币种仅影响前端展示单位,计价口径仍为 cost_usd) ----
  billingSettings: (): Promise<{ currency: "usd" | "cny"; cny_rate: number }> => req("/admin/api/settings/billing"),
  saveBillingSettings: (body: { currency: "usd" | "cny"; cny_rate: number }) =>
    req("/admin/api/settings/billing", { method: "POST", body: JSON.stringify(body) }),

  // ---- 门户设置 ----
  portalSettings: (): Promise<{ rewards_enabled: boolean; registration_enabled: boolean; phone_register_enabled: boolean; key_approval_required?: boolean }> => req("/admin/api/settings/portal"),
  savePortalSettings: (body: { rewards_enabled: boolean; registration_enabled: boolean; phone_register_enabled: boolean; key_approval_required: boolean }) =>
    req("/admin/api/settings/portal", { method: "POST", body: JSON.stringify(body) }),

  // ---- 短信网关 ----
  getSmsSettings: () => req("/admin/api/settings/sms"),
  saveSmsSettings: (body: { gateway_url: string; gateway_method?: string; gateway_headers?: string; gateway_body: string }) =>
    req("/admin/api/settings/sms", { method: "PUT", body: JSON.stringify(body) }),
  testSmsSettings: (phone: string) =>
    req("/admin/api/settings/sms/test", { method: "POST", body: JSON.stringify({ phone }) }),

  // ---- 上游治理(熔断器 + 并发槽仪表盘) ----
  listUpstreams: (): Promise<UpstreamsResp> => req("/admin/api/upstreams"),
  resetAllBreakers: (): Promise<{ ok: true; cleared: number }> => req("/admin/api/upstreams/reset", { method: "POST" }),
  resetOneBreaker: (id: string): Promise<{ ok: true; matched: boolean }> => req(`/admin/api/upstreams/reset/${encodeURIComponent(id)}`, { method: "POST" }),

  // ---- 路由失败审计 ----
  listFailures: (limit?: number): Promise<AuditFailuresResp> =>
    req(`/admin/api/audit/failures${typeof limit === "number" ? `?limit=${limit}` : ""}`),

  // ---- 接口指标仪表盘 ----
  metricsDashboard: (range_secs?: number, top_n?: number): Promise<MetricsDashboardResp> => {
    const qs = new URLSearchParams();
    if (typeof range_secs === "number") qs.set("range_secs", String(range_secs));
    if (typeof top_n === "number") qs.set("top_n", String(top_n));
    const q = qs.toString();
    return req(`/admin/api/metrics${q ? "?" + q : ""}`);
  },
  metricsOverview: (range_secs?: number, top_n?: number): Promise<MetricsDashboardResp> => {
    const qs = new URLSearchParams();
    if (typeof range_secs === "number") qs.set("range_secs", String(range_secs));
    if (typeof top_n === "number") qs.set("top_n", String(top_n));
    const q = qs.toString();
    return req(`/admin/api/metrics/overview${q ? "?" + q : ""}`);
  },

  // ---- 请求链路追踪 ----
  requestLogs: (q?: string, page?: number, pageSize?: number, failed?: boolean | null, hours?: number | null, user?: string | null, model?: string | null, statuses?: number[] | null, fromTs?: number | null, toTs?: number | null): Promise<{ data: RequestLogRow[]; total: number; page: number; page_size: number; total_pages: number }> => {
    const qs = new URLSearchParams();
    if (q) qs.set("q", q);
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    if (typeof failed === "boolean") qs.set("failed", String(failed));
    if (typeof hours === "number") qs.set("hours", String(hours));
    if (user && user.trim()) qs.set("user", user.trim());
    if (model && model.trim()) qs.set("model", model.trim());
    if (statuses && statuses.length) qs.set("status", statuses.join(","));
    if (typeof fromTs === "number") qs.set("from_ts", String(fromTs));
    if (typeof toTs === "number") qs.set("to_ts", String(toTs));
    const s = qs.toString();
    return req(`/admin/api/request-logs${s ? "?" + s : ""}`);
  },

  // ---- 实时状态(5s 轮询):在途并发/排队/QPS/成功率/token 吞吐 + 并发用户列表 ----
  metricsRealtime: (): Promise<{
    ts: number; active: number; requests_5m: number; success_rate: number;
    qps: number; tokens_per_sec: number; tpm: number; avg_ms: number; p95_ms: number;
    queue: { waiting: number };
    users: { id: string; username: string; in_flight: number; limit: number; waiting: number }[];
  }> =>
    req("/admin/api/metrics/realtime"),

  // ---- 调用趋势聚合(数据源 = 请求日志全量历史;≤48h 按小时分桶,>48h 按天分桶) ----
  usageTrend: (opts: { hours?: number; fromTs?: number; toTs?: number }): Promise<UsageTrendResp> => {
    const qs = new URLSearchParams();
    if (typeof opts.hours === "number") qs.set("hours", String(opts.hours));
    if (typeof opts.fromTs === "number") qs.set("from_ts", String(opts.fromTs));
    if (typeof opts.toTs === "number") qs.set("to_ts", String(opts.toTs));
    // 天级分桶按本地零点切,后端需要时区偏移秒(UTC+8 = 28800)
    qs.set("tz_offset_secs", String(-new Date().getTimezoneOffset() * 60));
    return req(`/admin/api/usage/trend?${qs.toString()}`);
  },

  // ---- 套餐管理 ----
  plans: (): Promise<{ data: PlanRow[] }> => req("/admin/api/plans"),
  createPlan: (body: PlanBody): Promise<PlanRow> =>
    req("/admin/api/plans", { method: "POST", body: JSON.stringify(body) }),
  updatePlan: (id: string, body: PlanBody): Promise<{ ok: boolean }> =>
    req(`/admin/api/plans/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  deletePlan: (id: string): Promise<{ ok: boolean }> => req(`/admin/api/plans/${id}`, { method: "DELETE" }),
  userPlanQuota: (userId: string): Promise<{ data: PlanQuotaRow[] }> => req(`/admin/api/users/${userId}/plan-quota`),
  grantUserPlan: (userId: string, planId: string): Promise<PlanQuotaRow> =>
    req(`/admin/api/users/${userId}/plan-quota`, { method: "POST", body: JSON.stringify({ plan_id: planId }) }),
  revokeUserPlanBucket: (userId: string, bucketId: string): Promise<{ ok: boolean }> =>
    req(`/admin/api/users/${userId}/plan-quota/${bucketId}`, { method: "DELETE" }),

  // ---- 管理操作审计 ----
  auditLogs: (page?: number, pageSize?: number): Promise<{ data: AuditLogRow[]; total: number; page: number; page_size: number; total_pages: number }> => {
    const qs = new URLSearchParams();
    if (typeof page === "number") qs.set("page", String(page));
    if (typeof pageSize === "number") qs.set("page_size", String(pageSize));
    const s = qs.toString();
    return req(`/admin/api/audit-logs${s ? "?" + s : ""}`);
  },
};

export interface AuditLogRow {
  actor: string;
  method: string;
  path: string;
  status: number;
  ip: string;
  latency_ms: number;
  ts: number;
}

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

export interface RewardTaskRow {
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

export interface RewardTaskBody {
  title: string;
  description?: string;
  evidence_type: EvidenceType;
  variable: boolean;
  reward_tokens: number;
  reward_min: number;
  reward_max: number;
  link_url?: string;
  enabled: boolean;
  sort: number;
}

export interface RewardClaimRow {
  id: string;
  user_id: string;
  name: string | null;
  task_id: number | null;
  title: string | null;
  evidence_type: EvidenceType | null;
  variable: boolean;
  reward_min: number;
  reward_max: number;
  evidence: string | null;
  reward_tokens: number;
  status: number; // 0=pending 1=approved 2=rejected
  review_note: string | null;
  created_at: string;
  reviewed_at: string | null;
}

export interface RewardListResp {
  data: RewardClaimRow[];
  total: number;
  page: number;
  page_size: number;
  total_pages: number;
}

export interface EmailSettingsBody {
  smtp_host: string;
  smtp_port: number;
  username: string;
  password?: string; // 留空=保持不变
  from: string;
}

export interface EmailSettingsResp extends EmailSettingsBody {
  has_password: boolean;
  enabled: boolean;
}

export interface FallbackSettingsResp {
  /** failover 总开关:关闭后仅尝试首个候选 */
  fallback_enabled: boolean;
  /** 最多尝试的候选数(含首个;0 = 不限) */
  max_retries: number;
}

export interface FallbackSettingsBody extends FallbackSettingsResp {}

export interface BreakerSettingsResp {
  /** 连续 N 次 Unavailable 级失败后熔断(1-50) */
  fail_threshold: number;
  /** 熔断窗时长(秒):窗内跳过该上游,窗后半开探活 */
  open_window_secs: number;
  /** 半开探活在飞超时(秒) */
  probe_window_secs: number;
}

export interface BreakerSettingsBody extends BreakerSettingsResp {}

// ============================================================
// 语义缓存
// ============================================================

/** 5 分钟一桶的命中/未命中趋势(共 12 桶,oldest → newest) */
export interface CacheTrendPoint { ts: number; hits: number; misses: number }

export interface OverviewSeriesPoint { ts: number; tokens: number; calls: number; input_tokens?: number; output_tokens?: number; cost_usd?: number }

export interface OverviewToday { tokens: number; calls: number; input_tokens: number; output_tokens: number; cost_usd: number }

export interface OverviewResp {
  total_users: number;
  active_users: number;
  total_balance: number;
  total_used: number;
  total_requests: number;
  total_input_tokens?: number;
  total_output_tokens?: number;
  total_cost_usd?: number;
  /** 今日运营数据(按本地日切);旧版后端无此字段 */
  today?: OverviewToday;
  top_users: { user_id: string; name: string | null; used: number; calls: number }[];
  by_model: { model: string | null; used: number; calls: number }[];
}

export interface CacheStatsResp {
  hits: number;
  misses: number;
  /** 命中率 0~1,3 位小数 */
  hit_rate: number;
  /** 累计节省的 tokens(输入+输出) */
  tokens_saved: number;
  /** 当前缓存条数 */
  entries: number;
  trend: CacheTrendPoint[];
}

export interface CacheHitRow {
  id: string;
  ts: number;
  /** exact = 精确哈希命中;semantic = 语义相似命中(批 D) */
  hit_type: string;
  /** 语义命中时的相似度(0~1),精确命中为 null */
  similarity: number | null;
  model: string;
  provider: string;
  tokens_saved: number;
}

export interface CacheSettingsResp {
  enabled: boolean;
  /** 缓存有效期(秒) */
  ttl_secs: number;
  /** 语义相似度阈值 0.5~0.95 */
  similarity_threshold: number;
  /** 消息条数超过该值的多轮对话跳过缓存 */
  multi_turn_max: number;
  /** L3 命中计费折扣率 0.0~1.0(0=命中免费,1=照常计费) */
  billing_ratio: number;
}

export interface CacheSettingsBody extends CacheSettingsResp {}

export interface EmbeddingSettingsResp {
  enabled: boolean;
  /** OpenAI 兼容接口基础地址,如 https://api.openai.com/v1 */
  base_url: string;
  /** embedding 模型名,如 text-embedding-3-small */
  model: string;
  /** 是否已配置 api_key(不回显明文) */
  has_key: boolean;
}

export interface LoggingSettingsResp {
  /** 请求/响应体预览采集上限(字节);0=不采集 */
  body_preview_max_bytes: number;
  /** 日志保留天数;0=永久保留 */
  retention_days: number;
  /** 请求链路存储后端:"sqlite" | "elasticsearch"(切换后需重启生效) */
  store?: string;
  elasticsearch_url?: string;
  elasticsearch_index_prefix?: string;
  elasticsearch_username?: string;
  /** 是否已配置 ES 密码(不回显明文) */
  has_password?: boolean;
}

export interface LoggingSettingsBody extends LoggingSettingsResp {
  /** 明文密码;留空/不传 = 保持已存值,传空串 = 清除 */
  elasticsearch_password?: string;
}

export interface EmbeddingSettingsBody {
  enabled: boolean;
  base_url: string;
  model: string;
  /** api_key;留空/不传 = 保持已存值 */
  api_key?: string | null;
}

// ============================================================
// 上游治理仪表盘
// ============================================================

export interface BreakerStatus {
  fail_count: number;
  threshold: number;
  is_broken: boolean;
  /** 还剩多少毫秒进入自动恢复,0 = 不在熔断 */
  recover_remaining_ms: number;
  window_secs: number;
}

export interface ConcurrencyStatus {
  limit: number;
  in_flight: number;
  utilization_pct: number;
}

export interface UpstreamRow {
  kind: "openai" | "anthropic" | string;
  base_url: string;
  has_key: boolean;
  /** 16 hex 字符串, "" = 无 key */
  key_fingerprint: string;
  breaker: BreakerStatus;
  concurrency: ConcurrencyStatus;
}

export interface UpstreamsResp {
  total: number;
  broken_count: number;
  items: UpstreamRow[];
}

export interface FailureRow {
  ts_ms: number;
  kind: "openai" | "anthropic" | string;
  base_url: string;
  key_fingerprint: string;
  /** `kind|base_url|key_fingerprint`,与「清零单个」的 ID 格式一致 */
  upstream_id: string;
  requested_model: string;
  path: "chat" | "messages" | string;
  error_summary: string;
  fail_count_after: number;
  threshold: number;
  /** 这一条是否刚好触发了熔断(前端红色高亮) */
  triggered_break: boolean;
}

export interface AuditFailuresResp {
  /** 实际存储中的总条数(ring buffer 容量 ≤ capacity) */
  stored: number;
  /** 环形 buffer 总容量 */
  capacity: number;
  items: FailureRow[];
}

// ================== 接口指标仪表盘 ==================

/** 时间桶(秒或分钟)聚合结果 */
export interface MetricsSeriesPoint {
  /** 桶起点 unix 秒 */
  ts: number;
  /** 桶内总请求数 */
  requests: number;
  /** 桶内成功数 */
  success: number;
  /** 桶内不可用失败数 */
  fail_unavailable: number;
  /** 桶内 4xx 业务失败数 */
  fail_other: number;
  /** 桶内输入 tokens */
  input_tokens: number;
  /** 桶内输出 tokens */
  output_tokens: number;
  /** 延迟分位(毫秒):只有当 samples 非空时才有值 */
  avg_ms: number;
  p50_ms: number;
  p95_ms: number;
  p99_ms: number;
}

/** KPI 汇总 */
export interface MetricsSummary {
  /** 采样窗口长度(秒) */
  range_secs: number;
  /** 采样时间 */
  sampled_at: number;
  requests: number;
  success_rate: number;
  /** 请求速率(RPS) */
  rps: number;
  /** 吞吐量(TPM = (input+output) / range_secs * 60) */
  tpm: number;
  input_tokens: number;
  output_tokens: number;
  fail_unavailable: number;
  fail_other: number;
  avg_ms: number;
  p50_ms: number;
  p95_ms: number;
  p99_ms: number;
}

/** 单个上游排行条目 */
export interface MetricsUpstreamRow {
  /** 上游 key 展示 */
  kind: string;
  base_url: string;
  key_fingerprint: string;
  upstream_id: string;
  /** 核心指标 */
  requests: number;
  success_rate: number;
  tpm: number;
  avg_ms: number;
  p99_ms: number;
  fail_unavailable: number;
}

export interface MetricsDashboardResp {
  range_secs: number;
  sampled_at: number;
  summary: MetricsSummary;
  /** 全局时序(前端柱状图/折线图用) */
  series: MetricsSeriesPoint[];
  /** Top N 上游排行榜 */
  upstreams: MetricsUpstreamRow[];
  /** 每个 Top 上游对应的时序(可选,前端画多线对比) */
  upstream_series?: {
    upstream_id: string;
    series: MetricsSeriesPoint[];
  }[];
}

// ================== 调用趋势聚合 ==================

/** 趋势聚合单点(时间分桶,已按本地时区对齐) */
export interface UsageTrendPoint {
  /** 桶起点 unix 秒 */
  ts: number;
  requests: number;
  success: number;
  failed: number;
  input_tokens: number;
  output_tokens: number;
}

export interface UsageTrendResp {
  from_ts: number;
  to_ts: number;
  /** 分桶粒度(秒):3600 = 小时桶,86400 = 天桶 */
  bucket_secs: number;
  tz_offset_secs: number;
  /** 已补零的连续序列 */
  points: UsageTrendPoint[];
}

// ================== 请求链路追踪 ==================

export interface RequestAttempt {
  kind: string;
  /** 命中的供应商名(展示用);旧日志可能缺省 */
  provider?: string;
  base_url: string;
  upstream_model: string;
  weight: number;
  /** 200=成功; 503=不可用; -1=熔断跳过; 400/500=其它错误; 0=初始状态(候选列表) */
  status: number;
  latency_ms: number;
  error: string;
}


export type ResetPeriod = "none" | "daily" | "weekly" | "monthly";

export interface PlanRow {
  id: string;
  name: string;
  token_quota: number;
  validity_days: number;
  price_cents: number;
  description: string;
  enabled: boolean;
  reset_period?: ResetPeriod;
  purchase_limit?: number;
  upgrade_user_group_id?: number | null;
  downgrade_user_group_id?: number | null;
  group_count?: number;
  issued_count?: number;
  created_at?: string;
}

export interface PlanBody {
  name: string;
  token_quota: number;
  validity_days: number;
  price_cents?: number;
  description?: string;
  reset_period?: ResetPeriod;
  purchase_limit?: number;
  upgrade_user_group_id?: number | null;
  downgrade_user_group_id?: number | null;
  enabled?: boolean;
}

export interface PlanQuotaRow {
  id: string;
  plan_id: string;
  plan_name: string;
  remaining_tokens: number;
  expires_at: number;
  source: string;
  created_at?: number;
}

export interface RequestLogRow {
  request_id: string;
  user_id: string;
  path: string;
  requested_model: string;
  stream: boolean;
  candidates: RequestAttempt[];
  attempts: RequestAttempt[];
  final_kind: string | null;
  final_upstream_model: string | null;
  final_status: number;
  latency_ms: number;
  input_tokens: number;
  output_tokens: number;
  charged_tokens: number;
  /** unix 秒 */
  ts: number;
  /** 请求体预览(跟随存储后端:SQLite/PG 落列,ES 落文档字段;可能为 null) */
  req_body: string | null;
  /** 响应体预览(同 req_body;可能为 null) */
  resp_body: string | null;
  /** 流式:上游首块到达时刻(ms);非流式/旧数据为 null。生成耗时 = latency_ms - first_byte_ms */
  first_byte_ms: number | null;
}

// ================== 用量分布 ==================

/** 单个聚合行(按供应商/用户/密钥任一维度) */
export interface UsageBreakdownRow {
  label: string;
  calls: number;
  input_tokens: number;
  output_tokens: number;
  charged_tokens: number;
  /** 计费口径成本(USD),消费端折算;未定价为 0 */
  cost_usd: number;
}

export interface UsageBreakdownResp {
  providers: UsageBreakdownRow[];
  users: UsageBreakdownRow[];
  keys: UsageBreakdownRow[];
  models: UsageBreakdownRow[];
}
