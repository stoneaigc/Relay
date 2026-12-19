import React, { useEffect, useMemo, useRef, useState } from "react";
import { BrowserRouter, Routes, Route, NavLink, Navigate, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { Users as UsersIcon, UsersRound, KeyRound, Copy, Boxes, Layers, BarChart3, LayoutDashboard, LogOut, Plus, Power, Menu, X, Trash2, Pencil, TrendingUp, Activity, Star, Gift, Check, ExternalLink, Settings, Send, Zap, RefreshCw, Clock, ShieldAlert, ShieldCheck, Cpu, Search, RotateCcw, AlertTriangle, Link2, GitBranch, DollarSign, Database, Sparkles, Download, Upload, BookOpen, SlidersHorizontal, Undo2, Ban, ChevronRight, ArrowUp, ArrowDown, Inbox, PanelLeftClose, PanelLeftOpen } from "lucide-react";
import { api, getToken, clearToken, healthz, SITE_PREFIX, UserRow, UserGroupRow, ModelRow, ProviderRow, ProviderModelRow, ProviderHealthItem, GroupRow, RouteRow, RewardClaimRow, RewardTaskRow, RewardTaskBody, EvidenceType, EmailSettingsResp, UpstreamRow, UpstreamsResp, FailureRow, AuditFailuresResp, PlanBody, ResetPeriod, MetricsSeriesPoint, MetricsDashboardResp, MetricsUpstreamRow, RequestLogRow, RequestAttempt, TimeRuleRow, TimeRulePayload, CacheStatsResp, CacheTrendPoint, CacheHitRow, EmbeddingSettingsResp, UsageBreakdownResp, UsageBreakdownRow, ImportGroupPayload, ImportPreviewResp, AuditLogRow, OverviewResp, OverviewSeriesPoint, AdminKeyRow, AdminApiKeyRow, PlanRow, PlanQuotaRow, UsageTrendPoint } from "./api";
import { Button } from "@/components/ui/button";
import { RowActions } from "@/components/ui/row-actions";
import { Card, CardContent, CardHeader, CardTitle, CardDescription } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Badge } from "@/components/ui/badge";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription } from "@/components/ui/dialog";
import { Sheet, SheetContent, SheetHeader, SheetTitle, SheetDescription, SheetSection, SheetBody, SheetFooter } from "@/components/ui/sheet";
import { cn } from "@/lib/utils";
import { copyText } from "./clipboard";
import EChart, { cssVar } from "@/components/EChart";
import type { EChartsCoreOption } from "echarts/core";
import PaginationBar from "./PaginationBar";
import ApiDocsPanel from "./ApiDocs";
import { Toaster, toast } from "sonner";
import { Popover, PopoverTrigger, PopoverContent } from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import { PasswordInput } from "@/components/ui/password-input";

// 子路径反代兼容:部署在 https://host/relay/admin/ 这类前缀下时,路由 basename 探测为 "/relay/admin"。
const APP_BASE = (() => {
  const m = window.location.pathname.match(/^(.*)\/admin(?=\/|$)/);
  return (m?.[1] ?? "") + "/admin";
})();
// 统一登录页(与 /admin 同前缀):无登录态时跳转过去,本应用不再内置登录卡。
const LOGIN_URL = (() => {
  const m = window.location.pathname.match(/^(.*)\/admin(?=\/|$)/);
  return (m?.[1] ?? "") + "/login";
})();

// ---- 全局费用展示币种(设置页可切,启动时拉取一次) ----
// 仅影响展示单位与换算,计价口径仍是后端落库的 cost_usd。
let CURRENCY: "usd" | "cny" = "usd";
let CNY_RATE = 7.2;
/** 更新全局币种偏好(登录后与设置页保存后调用)。 */
export function setCurrencyPrefs(currency: "usd" | "cny", cnyRate: number) {
  CURRENCY = currency;
  CNY_RATE = cnyRate > 0 ? cnyRate : 7.2;
}
/** 按全局币种格式化费用:dynamic=true 时用高精度小数(小金额场景)。 */
export function fmtMoney(usd: number | null | undefined, dynamic = false): string {
  const v = usd ?? 0;
  const shown = CURRENCY === "cny" ? v * CNY_RATE : v;
  const sym = CURRENCY === "cny" ? "¥" : "$";
  if (dynamic) return `${sym}${v !== 0 && shown < 0.01 ? shown.toPrecision(3) : shown < 100 ? shown.toFixed(4) : shown.toFixed(2)}`;
  return `${sym}${shown >= 1 ? shown.toFixed(2) : shown.toFixed(6)}`;
}

export default function App() {
  const [authed, setAuthed] = useState(!!getToken());
  // 登录态下拉取一次币种设置,供各面板的费用格式化使用(失败静默按默认 $)。
  useEffect(() => {
    if (!authed) return;
    api.billingSettings().then((c) => setCurrencyPrefs(c.currency, c.cny_rate)).catch(() => {});
  }, [authed]);
  // 401 凭证失效统一登出:api 层清除 token 后广播此事件,这里跳回统一登录页。
  useEffect(() => {
    const onExpired = () => setAuthed(false);
    window.addEventListener("relay:auth-expired", onExpired);
    return () => window.removeEventListener("relay:auth-expired", onExpired);
  }, []);
  // 无登录态:一律跳转统一登录页(按身份分流,本应用不再内置第二张登录卡)。
  useEffect(() => {
    if (!authed) window.location.replace(LOGIN_URL);
  }, [authed]);
  if (!authed) return null;
  return (
    <>
      <Toaster position="top-center" richColors />
      <BrowserRouter basename={APP_BASE}>
        <Console onLogout={() => { clearToken(); localStorage.removeItem("relay_portal_token"); setAuthed(false); }} />
      </BrowserRouter>
    </>
  );
}

function NotFoundPanel() {
  const nav = useNavigate();
  return (
    <Card className="mx-auto mt-12 max-w-md">
      <CardContent className="flex flex-col items-center gap-3 py-10 text-center">
        <AlertTriangle className="h-8 w-8 text-amber-500" />
        <div className="text-lg font-semibold">404 · 页面不存在</div>
        <p className="text-sm text-muted-foreground">该地址没有对应的功能面板,请从左侧导航选择。</p>
        <Button variant="outline" size="sm" onClick={() => nav("/overview")}>返回概览</Button>
      </CardContent>
    </Card>
  );
}

// 侧边栏按「先看后配」排序:概览 → 监控 → 接入配置 → 运营 → 系统。
// 接入配置固定为 上游与模型 → 模型组 → 用户组 → 用户管理 的链路顺序,新人自上而下走一遍即可完成接入。
const NAV_GROUPS: { title: string; items: { path: string; label: string; icon: any }[] }[] = [
  {
    title: "",
    items: [
      { path: "/overview", label: "概览", icon: LayoutDashboard },
    ],
  },
  {
    title: "监控",
    items: [
      { path: "/metrics", label: "实时监控", icon: Activity },
      { path: "/upstreams", label: "上游监控", icon: Zap },
      { path: "/usage", label: "调用日志", icon: BarChart3 },
    ],
  },
  {
    title: "接入配置",
    items: [
      { path: "/models", label: "上游与模型", icon: Boxes },
      { path: "/groups", label: "模型组", icon: Layers },
      { path: "/user-groups", label: "用户组", icon: UsersRound },
      { path: "/users", label: "用户管理", icon: UsersIcon },
    ],
  },
  {
    title: "运营",
    items: [
      { path: "/plans", label: "套餐管理", icon: DollarSign },
      { path: "/keys", label: "API 密钥", icon: KeyRound },
      { path: "/rewards", label: "奖励审核", icon: Gift },
      { path: "/reward-tasks", label: "奖励设置", icon: Star },
    ],
  },
  {
    title: "系统",
    items: [
      { path: "/cache", label: "语义缓存", icon: Database },
      { path: "/audit", label: "操作审计", icon: ShieldCheck },
      { path: "/docs", label: "API 文档", icon: BookOpen },
      { path: "/settings", label: "设置", icon: Settings },
    ],
  },
];
const NAV = NAV_GROUPS.flatMap((g) => g.items);

function Console({ onLogout }: { onLogout: () => void }) {
  const [mobileOpen, setMobileOpen] = useState(false);
  // 桌面侧边栏收起态:收起后只显示图标竖条,偏好记入 localStorage 跨会话保留。
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem("relay_sidebar_collapsed") === "1");
  const [version, setVersion] = useState("");
  const loc = useLocation();
  useEffect(() => { healthz().then((h) => setVersion(h.version)).catch(() => {}); }, []);
  const toggleCollapsed = () =>
    setCollapsed((c) => {
      localStorage.setItem("relay_sidebar_collapsed", c ? "0" : "1");
      return !c;
    });
  // 取匹配最深的导航项,避免 /user-groups 误命中 /users。
  const activeNav = NAV.filter((n) => loc.pathname === n.path || loc.pathname.startsWith(n.path + "/")).sort(
    (a, b) => b.path.length - a.path.length
  )[0];
  const title = activeNav?.label ?? "";
  const groupTitle = activeNav ? NAV_GROUPS.find((g) => g.items.includes(activeNav))?.title ?? "" : "";
  const isGroups = loc.pathname.startsWith("/groups");
  // 导航项超过一屏时（1280×680 尤其明显），路由切换后把当前项滚进可视区。
  useEffect(() => {
    const scroll = () => {
      document.querySelectorAll<HTMLElement>('aside nav a[aria-current="page"]').forEach((el) => el.scrollIntoView({ block: "center" }));
    };
    // 字体/版本号等异步内容加载后布局可能再变一次，延迟再对齐一次。
    const t1 = window.setTimeout(scroll, 60);
    const t2 = window.setTimeout(scroll, 450);
    return () => { window.clearTimeout(t1); window.clearTimeout(t2); };
  }, [loc.pathname, mobileOpen]);

  // 侧边栏内容:collapsed=true 时为图标竖条(分组标题换成细分隔线,文字项转为 title 提示);
  // 移动端抽屉恒为展开态。整体沿用浮动卡片的设计语言(圆角 / 边框 / 阴影 / brand 高亮)。
  const renderSidebar = (collapsed: boolean) => (
    <>
      <div className={cn("flex h-16 shrink-0 items-center", collapsed ? "justify-center px-2" : "justify-between px-4")}>
        <div className={cn("flex items-center", collapsed ? "" : "gap-2.5")}>
          <svg viewBox="0 0 64 64" className="h-9 w-9 shrink-0 drop-shadow-[0_4px_10px_rgba(99,102,241,0.35)]">
            <defs><linearGradient id="ag" x1="0%" y1="0%" x2="100%" y2="100%"><stop offset="0%" style={{stopColor:'#6366f1'}}/><stop offset="100%" style={{stopColor:'#8b5cf6'}}/></linearGradient></defs>
            <rect width="64" height="64" rx="14" fill="url(#ag)"/>
            <path d="M10 32 L24 32" stroke="white" strokeWidth="4" strokeLinecap="round"/>
            <path d="M18 25 L10 32 L18 39" stroke="white" strokeWidth="3.5" strokeLinecap="round" strokeLinejoin="round" fill="none"/>
            <polygon points="32,16 44,24 44,40 32,48 20,40 20,24" fill="none" stroke="white" strokeWidth="3" strokeLinejoin="round"/>
            <path d="M35 22 L28 33 L34 33 L29 44" stroke="white" strokeWidth="2.8" strokeLinecap="round" strokeLinejoin="round" fill="none"/>
            <path d="M40 32 L54 32" stroke="white" strokeWidth="4" strokeLinecap="round"/>
            <path d="M46 25 L54 32 L46 39" stroke="white" strokeWidth="3.5" strokeLinecap="round" strokeLinejoin="round" fill="none"/>
          </svg>
          {!collapsed && (
            <div className="flex flex-col leading-none">
              <span className="text-[17px] font-bold tracking-tight text-foreground">Relay</span>
              <span className="mt-1 text-[0.75rem] font-medium tracking-[0.14em] text-subtle-foreground">ADMIN CONSOLE</span>
            </div>
          )}
        </div>
        {!collapsed && (
          <button className="rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted md:hidden" aria-label="关闭菜单" onClick={() => setMobileOpen(false)}><X className="h-5 w-5" /></button>
        )}
      </div>
      <nav className={cn("flex-1 space-y-0.5 overflow-y-auto pb-1 pt-1", collapsed ? "px-2" : "px-2.5")}>
        {NAV_GROUPS.map((g, gi) => (
          <div key={gi} className={cn(gi > 0 && (collapsed ? "mt-2" : "mt-2.5"))}>
            {g.title ? (
              collapsed ? (
                // 收起态:分组标题换成分隔线,保留分组节奏。
                <div className="mx-1.5 my-2 border-t border-border" />
              ) : (
                <div className="px-3 pb-1 pt-1 text-[0.85rem] font-semibold tracking-wide text-subtle-foreground">{g.title}</div>
              )
            ) : null}
            {g.items.map((n) => (
              <NavLink key={n.path} to={n.path} onClick={() => setMobileOpen(false)} title={collapsed ? n.label : undefined}
                className={({ isActive }) => cn("relative flex w-full items-center rounded-lg text-[0.95rem] transition-colors duration-150",
                  collapsed ? "justify-center px-0 py-2" : "gap-3 px-3 py-2",
                  isActive
                    ? "bg-brand-50 font-semibold text-brand-700 before:absolute before:left-0 before:top-1/2 before:h-4 before:w-[3px] before:-translate-y-1/2 before:rounded-r-full before:bg-primary before:content-['']"
                    : "font-medium text-muted-foreground hover:bg-muted hover:text-foreground")}>
                {({ isActive }) => (
                  <>
                    <n.icon className={cn("shrink-0 h-[18px] w-[18px]", isActive ? "text-brand-600" : "text-subtle-foreground")} />
                    {!collapsed && n.label}
                  </>
                )}
              </NavLink>
            ))}
          </div>
        ))}
      </nav>
      <div className={cn("space-y-0.5 border-t border-border py-3", collapsed ? "px-2" : "px-2.5")}>
        {/* 一键切换门户:首次自动创建同名门户账号,成功后带独立 portal 令牌直达。 */}
        <Button variant="ghost" size="sm" title={collapsed ? "进入用户门户" : undefined}
          className={cn("w-full justify-start gap-3 text-[0.9rem] text-muted-foreground", collapsed && "justify-center px-0")}
          onClick={async () => {
            try {
              const r = await api.portalSso();
              if (r.token) {
                localStorage.setItem("relay_portal_token", r.token);
                if (r.created) toast.success(`已自动创建门户账号 ${r.username}`);
                window.location.href = SITE_PREFIX + "/portal/";
              }
            } catch (e: any) { toast.error(e.message || "进入用户门户失败"); }
          }}>
          <ExternalLink className="h-[18px] w-[18px] shrink-0" />{!collapsed && "进入用户门户"}
        </Button>
        <Button variant="ghost" size="sm" title={collapsed ? "退出登录" : undefined}
          className={cn("w-full justify-start gap-3 text-[0.9rem] text-muted-foreground hover:text-destructive", collapsed && "justify-center px-0")} onClick={onLogout}>
          <LogOut className="h-[18px] w-[18px] shrink-0" />{!collapsed && "退出登录"}
        </Button>
        {version && (
          collapsed
            ? <div className="pt-1.5 text-center text-[0.75rem] tracking-wide text-subtle-foreground">v{version}</div>
            : <div className="px-3 pt-2 text-[0.8rem] tracking-wide text-subtle-foreground">Relay v{version}</div>
        )}
      </div>
    </>
  );
  const sidebar = renderSidebar(collapsed);

  return (
    // 经典全幅分区布局:侧边栏上下顶天立地、贴住视口左缘,右侧仅一条分隔线;
    // 内容区紧贴侧栏、上下与右缘顶满,顶栏固定,只有下方内容随路由切换。
    <div className="flex h-screen overflow-hidden bg-background">
      <aside className={cn("hidden shrink-0 flex-col overflow-hidden border-r border-border bg-card transition-[width] duration-200 ease-in-out md:flex", collapsed ? "w-[68px]" : "w-60")}>
        {sidebar}
      </aside>
      {mobileOpen && (
        <div className="fixed inset-0 z-40 md:hidden">
          <div className="absolute inset-0 bg-[#0b0d18]/40 backdrop-blur-[3px]" onClick={() => setMobileOpen(false)} />
          <aside className="absolute inset-y-0 left-0 flex w-64 flex-col overflow-hidden rounded-r-2xl border-r border-border bg-card shadow-drawer animate-[relay-sheet-in_0.34s_var(--ease-spring)_both]">{renderSidebar(false)}</aside>
        </div>
      )}
      <main className="flex min-w-0 flex-1 flex-col overflow-hidden bg-muted/50">
        <header className="flex h-16 shrink-0 items-center gap-3 border-b border-border bg-card px-4 md:px-6">
          <button className="rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted md:hidden" aria-label="打开菜单" onClick={() => setMobileOpen(true)}><Menu className="h-5 w-5" /></button>
          {/* 桌面侧边栏收起/展开开关:收起后侧边栏变纯图标竖条,偏好记 localStorage。 */}
          <button className="hidden rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted md:block" title={collapsed ? "展开菜单" : "收起菜单"} onClick={toggleCollapsed}>
            {collapsed ? <PanelLeftOpen className="h-5 w-5" /> : <PanelLeftClose className="h-5 w-5" />}
          </button>
          <div className="flex min-w-0 items-center gap-2">
            {groupTitle && (
              <>
                <span className="shrink-0 text-[0.85rem] text-subtle-foreground">{groupTitle}</span>
                <ChevronRight className="h-3.5 w-3.5 shrink-0 text-border-strong" />
              </>
            )}
            <h1 className="truncate text-[15px] font-semibold tracking-tight text-foreground">{title}</h1>
          </div>
        </header>
        {isGroups ? (
          <div className="min-h-0 flex-1 bg-muted/50 p-4 md:p-6">
            <Routes>
              <Route path="/groups" element={<GroupsPanel />} />
              {/* /groups 下的未知子路径(如 /groups/xxx)回落到上游池,避免整块空白。 */}
              <Route path="*" element={<Navigate to="/groups" replace />} />
            </Routes>
          </div>
        ) : (
          <div className="min-h-0 flex-1 overflow-auto bg-muted/50">
            <div className="p-4 md:p-6">
              <Routes>
                <Route path="/" element={<Navigate to="/metrics" replace />} />
                <Route path="/overview" element={<OverviewPanel />} />
                <Route path="/users" element={<UsersPanel onAuthErr={onLogout} />} />
                <Route path="/user-groups" element={<UserGroupsPanel />} />
                <Route path="/keys" element={<KeysPanel />} />
                <Route path="/models" element={<ModelsPanel />} />
                <Route path="/upstreams" element={<UpstreamsPanel />} />
                <Route path="/metrics" element={<MetricsPanel />} />
                <Route path="/request-logs" element={<Navigate to="/usage" replace />} />
                <Route path="/audit" element={<AuditPanel />} />
                <Route path="/rewards" element={<RewardsPanel />} />
                <Route path="/reward-tasks" element={<RewardTasksPanel />} />
                <Route path="/usage" element={<UsagePanel />} />
                <Route path="/plans" element={<PlansPanel />} />
                <Route path="/cache" element={<CachePanel />} />
                <Route path="/docs" element={<ApiDocsPanel />} />
                <Route path="/settings" element={<SettingsPanel />} />
                <Route path="*" element={<NotFoundPanel />} />
              </Routes>
            </div>
          </div>
        )}
      </main>
    </div>
  );
}

const SOURCE_LABEL: Record<string, string> = {
  admin: "管理员", phone: "手机号", wechat: "微信", alipay: "支付宝", email: "邮箱",
};

/// 用量趋势柱线图(ECharts):有输入/输出明细时为堆叠柱(输入=天蓝/输出=翠绿),否则单色计费柱;可选调用次数折线。供概览趋势卡与用户弹窗复用。
function LineChart({ points, fmtX }: { points: { ts: number; tokens: number; calls?: number; input_tokens?: number; output_tokens?: number }[]; fmtX?: (ts: number) => string }) {
  const border = cssVar("--color-border", "#e4e4e7");
  const muted = cssVar("--color-muted-foreground", "#71717a");
  const fmt = fmtX ?? ((ts: number) => { const d = new Date(ts * 1000); return `${d.getMonth() + 1}/${d.getDate()}`; });
  const compact = (v: number) => (v >= 1_000_000 ? `${(v / 1_000_000).toFixed(1)}M` : v >= 1_000 ? `${(v / 1_000).toFixed(0)}K` : String(v));
  const hasCalls = points.some((p) => p.calls != null);
  const hasInOut = points.some((p) => p.input_tokens != null || p.output_tokens != null);
  const option: EChartsCoreOption = {
    grid: { left: 8, right: 8, top: hasInOut ? 34 : 30, bottom: 0, containLabel: true },
    ...(hasInOut ? {
      legend: {
        top: 0, left: 0, itemWidth: 10, itemHeight: 10, icon: "roundRect",
        textStyle: { color: muted, fontSize: 11 },
      },
    } : {}),
    tooltip: {
      trigger: "axis",
      confine: true,
      formatter: (params: any) => {
        const list = Array.isArray(params) ? params : [params];
        const rows = list.map((p: any) => `${p.marker} ${p.seriesName} <b>${Number(p.value).toLocaleString()}</b>`);
        return `${list[0]?.axisValue ?? ""}<br/>${rows.join("<br/>")}`;
      },
    },
    xAxis: {
      type: "category", data: points.map((p) => fmt(p.ts)), boundaryGap: true,
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 11 },
    },
    yAxis: [
      { type: "value", splitLine: { lineStyle: { type: "dashed", color: border } }, axisLabel: { color: muted, fontSize: 11, formatter: compact } },
      ...(hasCalls ? [{ type: "value", show: false }] : []),
    ],
    series: [
      ...(hasInOut ? [
        { name: "输入", type: "bar", stack: "tok", data: points.map((p) => p.input_tokens ?? 0), barMaxWidth: 20, itemStyle: { color: "#38bdf8" } },
        { name: "输出", type: "bar", stack: "tok", data: points.map((p) => p.output_tokens ?? 0), barMaxWidth: 20, itemStyle: { color: "#34d399", borderRadius: [3, 3, 0, 0] } },
      ] : [
        { name: "tokens", type: "bar", data: points.map((p) => p.tokens), barMaxWidth: 20, itemStyle: { color: "#6366f1", borderRadius: [3, 3, 0, 0] } },
      ]),
      ...(hasCalls ? [{ name: "调用次数", type: "line", yAxisIndex: 1, data: points.map((p) => p.calls), smooth: true, symbol: "circle", symbolSize: 5, itemStyle: { color: "#f59e0b" }, lineStyle: { width: 2, color: "#f59e0b" } }] : []),
    ],
  };
  return <EChart option={option} height={220} />;
}

function UserChartDialog({ user, onClose }: { user: UserRow | null; onClose: () => void }) {
  const [data, setData] = useState<{ ts: number; tokens: number; calls: number }[]>([]);
  const [days, setDays] = useState(30);
  useEffect(() => {
    if (user) {
      setData([]);
      api.userSeries(user.id, days).then((r) => setData(r.data));
    }
  }, [user, days]);
  const fmt = (ts: number) => { const d = new Date(ts * 1000); return `${d.getMonth() + 1}/${d.getDate()}`; };
  const total = data.reduce((a, p) => a + p.tokens, 0);
  const peak = Math.max(0, ...data.map((d) => d.tokens));
  return (
    <Dialog open={!!user} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-2xl">
        <DialogHeader>
          <DialogTitle>{user?.username || user?.phone || "用户"} · 用量趋势</DialogTitle>
          <DialogDescription>共 {total.toLocaleString()} tokens</DialogDescription>
        </DialogHeader>
        <div className="flex items-center justify-end gap-1">
          {[7, 30, 90].map((d) => (
            <button key={d} onClick={() => setDays(d)}
              className={cn("rounded-md px-2 py-0.5 text-xs transition-colors",
                d === days ? "bg-primary text-primary-foreground" : "bg-muted text-muted-foreground hover:text-foreground")}>
              {d}天
            </button>
          ))}
        </div>
        {data.length === 0 ? <p className="text-sm text-muted-foreground">加载中或暂无数据…</p> : (
          <div>
            <LineChart points={data} fmtX={fmt} />
            <div className="mt-1 flex justify-between text-xs text-muted-foreground">
              <span>{fmt(data[0].ts)}</span>
              <span>峰值 {peak.toLocaleString()} / 天</span>
              <span>{fmt(data[data.length - 1].ts)}</span>
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}

type Confirm = { title: string; desc?: string; action: () => void | Promise<void>; confirmLabel?: string };

function ConfirmDialog({ confirm, onClose }: { confirm: Confirm | null; onClose: () => void }) {
  return (
    <Dialog open={!!confirm} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-sm">
        <DialogHeader>
          <DialogTitle>{confirm?.title}</DialogTitle>
          {confirm?.desc && <DialogDescription>{confirm.desc}</DialogDescription>}
        </DialogHeader>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button variant="destructive" onClick={async () => { await confirm?.action(); onClose(); }}>
            <Trash2 className="h-4 w-4" />{confirm?.confirmLabel ?? "删除"}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Avatar({ name }: { name: string }) {
  const ch = (name || "?").trim().charAt(0).toUpperCase() || "?";
  const colors = ["#6366f1", "#16a34a", "#dc2626", "#d97706", "#0891b2", "#7c3aed", "#db2777", "#2563eb"];
  let h = 0;
  for (let i = 0; i < name.length; i++) h = (h * 31 + name.charCodeAt(i)) >>> 0;
  return (
    <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-xs font-medium text-white"
      style={{ background: colors[h % colors.length] }}>{ch}</span>
  );
}

function UserDialog({ dlg, groups, userGroups, defaults, onClose, onSaved }: { dlg: { edit: UserRow | null } | null; groups: GroupRow[]; userGroups: UserGroupRow[]; defaults: { concurrency_limit: number; rpm_limit: number; tpm_limit: number }; onClose: () => void; onSaved: () => void }) {
  const open = !!dlg;
  const edit = dlg?.edit ?? null;
  const [username, setUsername] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [password, setPassword] = useState("");
  const [groupId, setGroupId] = useState(0);
  const [userGroupId, setUserGroupId] = useState(0);
  const [email, setEmail] = useState("");
  const [phone, setPhone] = useState("");
  // 空串 = 继承用户组/全局(不写显式值);数字 = 显式限额,0 = 显式不限。
  const [conc, setConc] = useState("");
  const [rpm, setRpm] = useState("");
  const [tpm, setTpm] = useState("");
  const [amount, setAmount] = useState("");
  // 充值目标:balance=主余额;其余值=套餐 id(写入套餐余量桶,临期优先消耗)
  const [chargeTarget, setChargeTarget] = useState("balance");
  const [chargePlans, setChargePlans] = useState<PlanRow[]>([]);
  const [budgetDaily, setBudgetDaily] = useState("");
  const [budgetMonthly, setBudgetMonthly] = useState("");
  const [err, setErr] = useState("");
  const [created, setCreated] = useState<{ username: string; password: string } | null>(null);
  const [copied, setCopied] = useState(false);
  const [copiedHint, setCopiedHint] = useState(false);
  useEffect(() => {
    if (open) {
      api.plans().then((r) => setChargePlans(r.data)).catch(() => { /* 套餐加载失败不阻塞编辑 */ });
      setChargeTarget("balance");
      setUsername(edit?.username ?? ""); setPassword("");
      setDisplayName(edit?.display_name ?? "");
      setGroupId(edit ? (edit.group_id ?? 0) : (groups.find((g) => g.is_active)?.id ?? 0));
      setUserGroupId(edit ? (edit.user_group_id ?? 0) : (userGroups.find((g) => g.name === "default")?.id ?? 0));
      setEmail(edit?.email ?? ""); setPhone(edit?.phone ?? "");
      // 回显用原始显式值(raw):null(继承)显示空串,保存时发 -1 继续保持继承。
      // 不能用 concurrency_limit(生效值=解析链结果,继承时也非 null),否则继承被静默固化为显式值。
      setConc(edit?.concurrency_limit_raw == null ? "" : String(edit.concurrency_limit_raw));
      setRpm(edit?.rpm_limit == null ? "" : String(edit.rpm_limit));
      setTpm(edit?.tpm_limit == null ? "" : String(edit.tpm_limit));
      setAmount(edit ? "0" : "10000000"); setErr("");
      setBudgetDaily(edit?.budget_daily_tokens == null ? "" : String(edit.budget_daily_tokens));
      setBudgetMonthly(edit?.budget_monthly_tokens == null ? "" : String(edit.budget_monthly_tokens));
      setCreated(null); setCopied(false); setCopiedHint(false);
    }
  }, [dlg]);

  const submit = async () => {
    setErr("");
    // 用户名规则:仅英文(字母开头,可含数字/下划线/中划线,2-32 位);中文姓名等展示用「显示名」字段。
    if (!edit) {
      if (!/^[A-Za-z][A-Za-z0-9_-]{1,31}$/.test(username.trim())) {
        setErr("用户名需为英文:字母开头,可含数字/下划线/中划线,长度 2-32;中文姓名请填「显示名」");
        return;
      }
    }
    const numOrUndef = (s: string) => {
      const t = s.trim();
      if (t === "") return undefined;
      const n = Number(t);
      if (!Number.isFinite(n) || n < 0 || !Number.isInteger(n)) return NaN;
      return n;
    };
    const cl = numOrUndef(conc), rr = numOrUndef(rpm), tr = numOrUndef(tpm), bd = numOrUndef(budgetDaily), bm = numOrUndef(budgetMonthly);
    if (Number.isNaN(cl) || Number.isNaN(rr) || Number.isNaN(tr) || Number.isNaN(bd) || Number.isNaN(bm)) {
      setErr("并发/RPM/TPM/预算需为非负整数,留空 = 继承用户组/全局,0 = 显式不限");
      return;
    }
    try {
      if (edit) {
        // 语义:留空 = 清除显式限额(发 -1 哨兵,后端 bind NULL 回落继承);0 = 显式不限;正数 = 该值。
        const body: any = {
          email: email.trim(), phone: phone.trim(),
          display_name: displayName.trim(),
          group_id: groupId, user_group_id: userGroupId,
          concurrency_limit: cl === undefined ? -1 : cl,
          rpm_limit: rr === undefined ? -1 : rr,
          tpm_limit: tr === undefined ? -1 : tr,
          budget_daily_tokens: bd === undefined ? -1 : bd,
          budget_monthly_tokens: bm === undefined ? -1 : bm,
        };
        if (password) body.password = password;
        if (chargeTarget !== "balance") {
          // 充值到套餐:一次充入一份该套餐额度(额度与有效期由套餐定义)
          await api.grantUserPlan(edit.id, chargeTarget);
        } else if (Number(amount)) {
          body.add_tokens = Number(amount);
        }
        await api.patchUser(edit.id, body);
      } else {
        const r: any = await api.createUser({
          username: username.trim(), display_name: displayName.trim() || undefined, password,
          email: email.trim() || undefined, phone: phone.trim() || undefined,
          group_id: groupId, user_group_id: userGroupId, grant_tokens: Number(amount) || 0,
          concurrency_limit: cl, rpm_limit: rr, tpm_limit: tr,
          budget_daily_tokens: bd, budget_monthly_tokens: bm,
        });
        if (r?.initial_password) setCreated({ username: username.trim(), password: r.initial_password });
      }
      onSaved(); onClose();
    } catch (e: any) { setErr(e.message); }
  };
  const sel = "h-9 w-full rounded-lg border border-input bg-card px-2.5 text-sm shadow-card transition-[border-color,box-shadow] hover:border-border-strong focus:border-brand-400 focus:outline-none focus:ring-4 focus:ring-brand-500/15";
  const lbl = "mb-1.5 block text-xs font-medium text-muted-foreground";
  const limitHint = "留空 = 继承用户组/全局默认,0 = 显式不限";
  // 生效预览:用户显式 > 用户组 > 全局默认(预算无全局层,组未设即不限)。
  const selGroup = userGroups.find((g) => g.id === userGroupId);
  const effConc = conc.trim() === "" ? (selGroup?.max_concurrency ?? defaults.concurrency_limit) : Number(conc || 0);
  const effDaily = budgetDaily.trim() === "" ? selGroup?.budget_daily_tokens ?? null : Number(budgetDaily || 0);
  const effMonthly = budgetMonthly.trim() === "" ? selGroup?.budget_monthly_tokens ?? null : Number(budgetMonthly || 0);
  const effRpm = rpm.trim() === "" ? (selGroup?.rpm_limit ?? defaults.rpm_limit) : Number(rpm || 0);
  const effTpm = tpm.trim() === "" ? (selGroup?.tpm_limit ?? defaults.tpm_limit) : Number(tpm || 0);
  const fmtEff = (v: number | null | undefined) => (v == null || v === 0 ? "不限" : v.toLocaleString());
  const concPlaceholder = selGroup
    ? `继承用户组:${selGroup.name}(${selGroup.max_concurrency == null ? `全局 ${defaults.concurrency_limit}` : selGroup.max_concurrency})`
    : `继承全局(${defaults.concurrency_limit})`;
  const budgetPlaceholder = (gv: number | null) =>
    selGroup ? `继承用户组(${gv == null ? "不限" : gv.toLocaleString()})` : "留空或 0 = 不限";

  return (
    <>
      <Sheet open={open} onOpenChange={(o) => !o && onClose()}>
        <SheetContent>
          <SheetHeader>
            <SheetTitle>{edit ? "编辑用户" : "创建用户"}</SheetTitle>
            <SheetDescription>{edit ? `当前主余额 ${edit.balance.toLocaleString()} tokens（不含套餐余量）` : "密码留空将自动生成 16 位初始密码"}</SheetDescription>
          </SheetHeader>
          <SheetBody>
            {edit && edit.password_changed === false && edit.initial_password && (
              <div className="flex flex-wrap items-center gap-2 rounded-xl border border-brand-200 bg-brand-50 px-3.5 py-2.5 text-[0.85rem] text-brand-700">
                <ShieldAlert className="h-4 w-4 shrink-0" />
                <span>仍在使用初始密码:</span>
                <span className="mono font-semibold text-brand-700">{edit.initial_password}</span>
                <Button size="sm" variant="ghost" className="ml-auto h-7 gap-1 px-2 text-brand-700"
                  onClick={async () => { if (await copyText(edit.initial_password!)) { setCopiedHint(true); setTimeout(() => setCopiedHint(false), 1500); } }}>
                  {copiedHint ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}{copiedHint ? "已复制" : "复制"}
                </Button>
              </div>
            )}
            <SheetSection title="账号">
              <div className="grid grid-cols-2 gap-3.5">
                <div><label className={lbl}>用户名{edit ? "(不可改)" : " *"}</label>
                  <Input placeholder="仅英文,如 zhangsan" value={username} onChange={(e) => setUsername(e.target.value)} disabled={!!edit} autoFocus={!edit} />
                  {!edit && username.trim() && !/^[A-Za-z][A-Za-z0-9_-]{1,31}$/.test(username.trim()) && (
                    <p className="mt-1 text-[0.8rem] text-red-500">字母开头,可含数字/下划线/中划线,2-32 位</p>
                  )}</div>
                <div><label className={lbl}>显示名(中文,可选)</label>
                  <Input placeholder="如:张三 / 市场部-李四" value={displayName} onChange={(e) => setDisplayName(e.target.value)} /></div>
              </div>
              <div className="grid grid-cols-2 gap-3.5">
                <div><label className={lbl}>{edit ? "密码(留空不改)" : "密码(留空自动生成)"}</label>
                  <PasswordInput placeholder={edit ? "留空保持不变" : "自动生成 16 位"} value={password} onChange={(e) => setPassword(e.target.value)} /></div>
                <div><label className={lbl}>邮箱(可选)</label>
                  <Input placeholder="name@example.com" value={email} onChange={(e) => setEmail(e.target.value)} /></div>
              </div>
              <div className="grid grid-cols-2 gap-3.5">
                <div><label className={lbl}>手机号(可选)</label>
                  <Input placeholder="13800000000" value={phone} onChange={(e) => setPhone(e.target.value)} /></div>
              </div>
            </SheetSection>
            <SheetSection title="套餐" hint="决定能用什么 / 能用多少">
              <div className="grid grid-cols-2 gap-3.5">
                <div><label className={lbl}>模型组(兜底)</label>
                  <select value={groupId} onChange={(e) => setGroupId(Number(e.target.value))} className={sel}>
                    <option value={0}>未绑定</option>
                    {groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
                  </select></div>
                <div><label className={lbl}>用户组(优先)</label>
                  <select value={userGroupId} onChange={(e) => setUserGroupId(Number(e.target.value))} className={sel}>
                    <option value={0}>未挂组</option>
                    {userGroups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
                  </select></div>
              </div>
              <p className="mt-2 text-xs leading-5 text-muted-foreground">
                取值优先级:用户组绑定的模型组(非空时生效)&gt; 此处直属模型组(兜底)&gt; 都没有则无法调用。用户组已绑模型组时,下方直属模型组不生效。
              </p>
              {selGroup && selGroup.model_group_ids.length > 0 && (
                <p className="mt-2 text-xs leading-5 text-muted-foreground">
                  用户组「{selGroup.name}」已绑定 {selGroup.model_group_ids.length} 个模型组,将按绑定优先级接管「能用什么」;左侧直属模型组不再生效(仅作兜底)。
                </p>
              )}
            </SheetSection>
            <SheetSection title="限额与预算" hint={limitHint}>
              <div className="grid grid-cols-3 gap-3">
                <div><label className={lbl}>并发上限</label>
                  <Input placeholder={concPlaceholder} value={conc} onChange={(e) => setConc(e.target.value)} /></div>
                <div><label className={lbl}>RPM</label>
                  <Input placeholder={selGroup ? `继承用户组(${selGroup.rpm_limit ?? `全局 ${defaults.rpm_limit}`})` : `继承全局(${defaults.rpm_limit})`} value={rpm} onChange={(e) => setRpm(e.target.value)} /></div>
                <div><label className={lbl}>TPM</label>
                  <Input placeholder={selGroup ? `继承用户组(${selGroup.tpm_limit ?? `全局 ${defaults.tpm_limit}`})` : `继承全局(${defaults.tpm_limit})`} value={tpm} onChange={(e) => setTpm(e.target.value)} /></div>
              </div>
              <div className="grid grid-cols-2 gap-3.5">
                <div><label className={lbl}>日预算 tokens</label>
                  <Input placeholder={budgetPlaceholder(selGroup?.budget_daily_tokens ?? null)} value={budgetDaily} onChange={(e) => setBudgetDaily(e.target.value)} /></div>
                <div><label className={lbl}>月预算 tokens</label>
                  <Input placeholder={budgetPlaceholder(selGroup?.budget_monthly_tokens ?? null)} value={budgetMonthly} onChange={(e) => setBudgetMonthly(e.target.value)} /></div>
              </div>
              <div className="rounded-xl border border-brand-200/70 bg-brand-50/50 px-3.5 py-3">
                <p className="mb-2 flex items-center gap-1.5 text-[0.8rem] font-semibold text-brand-700">
                  <span className="brand-gradient h-1.5 w-1.5 rounded-full" aria-hidden />
                  生效预览{selGroup ? `(用户组:${selGroup.name})` : "(未挂组,按全局默认)"}
                </p>
                <div className="flex flex-wrap gap-x-4 gap-y-1.5 text-xs">
                  <span>并发 <b className="font-semibold tabular-nums text-foreground">{fmtEff(effConc)}</b></span>
                  <span>RPM <b className="font-semibold tabular-nums text-foreground">{fmtEff(effRpm)}</b><span className="ml-1 text-[0.75rem] text-subtle-foreground">{rpm.trim() ? "显式" : selGroup ? "组" : "全局"}</span></span>
                  <span>TPM <b className="font-semibold tabular-nums text-foreground">{fmtEff(effTpm)}</b><span className="ml-1 text-[0.75rem] text-subtle-foreground">{tpm.trim() ? "显式" : selGroup ? "组" : "全局"}</span></span>
                  <span>日预算 <b className="font-semibold tabular-nums text-foreground">{fmtEff(effDaily)}</b>{effDaily !== 0 && selGroup?.budget_daily_tokens != null && budgetDaily.trim() === "" && <span className="ml-1 text-[0.75rem] text-subtle-foreground">组</span>}</span>
                  <span>月预算 <b className="font-semibold tabular-nums text-foreground">{fmtEff(effMonthly)}</b>{effMonthly !== 0 && selGroup?.budget_monthly_tokens != null && budgetMonthly.trim() === "" && <span className="ml-1 text-[0.75rem] text-subtle-foreground">组</span>}</span>
                </div>
              </div>
            </SheetSection>
            <SheetSection title="额度">
              {edit && chargePlans.length > 0 && (
                <div className="mb-2"><label className={lbl}>充值到</label>
                  <select className={sel} value={chargeTarget} onChange={(e) => setChargeTarget(e.target.value)}>
                    <option value="balance">主余额(可增减)</option>
                    {chargePlans.filter((p) => p.enabled).map((p) => (
                      <option key={p.id} value={p.id}>套餐:{p.name}(一次充入 {p.token_quota.toLocaleString()} tokens / {p.validity_days} 天)</option>
                    ))}
                  </select>
                </div>
              )}
              <div><label className={lbl}>{edit ? (chargeTarget === "balance" ? "增减额度(可为负,0 不变)" : "充值份数(当前固定 1 份,填 0 或留空即充 1 份)") : "赠送 tokens"}</label>
                <Input value={amount} onChange={(e) => setAmount(e.target.value)} /></div>
            </SheetSection>
            {err && (
              <p className="flex items-start gap-1.5 rounded-lg bg-destructive/8 px-3 py-2 text-[0.85rem] text-destructive">
                <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />{err}
              </p>
            )}
          </SheetBody>
          <SheetFooter>
            <Button variant="ghost" onClick={onClose}>取消</Button>
            <Button onClick={submit} disabled={!username.trim()}>
              {edit ? <Check className="h-4 w-4" /> : <Plus className="h-4 w-4" />}{edit ? "保存" : "创建"}
            </Button>
          </SheetFooter>
        </SheetContent>
      </Sheet>

      {/* 创建成功结果:展示后端实际生效的初始密码明文 */}
      <Dialog open={!!created} onOpenChange={(o) => !o && setCreated(null)}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>用户已创建</DialogTitle>
            <DialogDescription>用户「{created?.username}」的初始密码如下。</DialogDescription>
          </DialogHeader>
          <div className="flex items-center gap-2 rounded-lg border bg-muted/40 px-3 py-2.5">
            <span className="mono flex-1 break-all text-sm font-semibold">{created?.password}</span>
            <Button size="sm" variant="outline" onClick={async () => { if (created && await copyText(created.password)) { setCopied(true); setTimeout(() => setCopied(false), 1500); } }}>
              {copied ? <Check className="h-4 w-4" /> : <Copy className="h-4 w-4" />}{copied ? "已复制" : "复制"}
            </Button>
          </div>
          <p className="text-xs text-muted-foreground">用户首次登录后请引导其修改密码。</p>
        </DialogContent>
      </Dialog>
    </>
  );
}

function StatCard({ label, value, sub }: { label: string; value: string; sub?: string }) {
  return (
    <Card>
      <CardContent className="pt-5">
        <div className="text-xs text-muted-foreground">{label}</div>
        <div className="mono mt-1 text-2xl font-bold tracking-tight">{value}</div>
        {sub && <div className="mt-0.5 text-xs text-muted-foreground">{sub}</div>}
      </CardContent>
    </Card>
  );
}

type Gran = "day" | "week" | "month";
const GRAN_LABEL: Record<Gran, string> = { day: "按天", week: "按周", month: "按月" };

function TrendCard() {
  const [gran, setGran] = useState<Gran>("day");
  const [data, setData] = useState<OverviewSeriesPoint[] | null>(null);
  const [err, setErr] = useState("");
  const load = () => {
    setErr(""); setData(null);
    api.overviewSeries(gran).then((r) => setData(r.data)).catch((e: any) => setErr(e?.message || "加载失败"));
  };
  useEffect(() => { load(); }, [gran]);

  const fmtX = (ts: number) => {
    const d = new Date(ts * 1000);
    if (gran === "month") return `${d.getFullYear()}/${d.getMonth() + 1}`;
    return `${d.getMonth() + 1}/${d.getDate()}`;
  };
  const total = (data ?? []).reduce((a, p) => a + p.tokens, 0);
  const sumIn = (data ?? []).reduce((a, p) => a + (p.input_tokens ?? 0), 0);
  const sumOut = (data ?? []).reduce((a, p) => a + (p.output_tokens ?? 0), 0);
  const sumCost = (data ?? []).reduce((a, p) => a + (p.cost_usd ?? 0), 0);
  const peak = Math.max(0, ...(data ?? []).map((p) => p.tokens));
  const peakUnit = gran === "day" ? "天" : gran === "week" ? "周" : "月";

  return (
    <Card>
      <CardHeader className="flex-row items-center justify-between space-y-0">
        <CardTitle className="text-base">📈 消耗趋势</CardTitle>
        <div className="flex items-center gap-1 rounded-lg bg-muted p-0.5">
          {(Object.keys(GRAN_LABEL) as Gran[]).map((g) => (
            <button key={g} onClick={() => setGran(g)}
              className={cn("rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
                gran === g ? "bg-background text-foreground shadow-sm" : "text-muted-foreground hover:text-foreground")}>
              {GRAN_LABEL[g]}
            </button>
          ))}
        </div>
      </CardHeader>
      <CardContent>
        {err ? (
          <div className="flex flex-col items-center gap-2 py-8">
            <p className="text-sm text-destructive">趋势数据加载失败:{err}</p>
            <Button size="sm" variant="outline" onClick={load}>重试</Button>
          </div>
        ) : data === null ? (
          <p className="py-10 text-center text-sm text-muted-foreground">加载中…</p>
        ) : total === 0 ? (
          <p className="py-10 text-center text-sm text-muted-foreground">该时间范围暂无消耗</p>
        ) : (
          <>
            <LineChart points={data} fmtX={fmtX} />
            <div className="mt-1 flex flex-wrap justify-between gap-x-3 text-xs text-muted-foreground">
              <span>{fmtX(data[0].ts)}</span>
              <span>
                共 {total.toLocaleString()} tokens
                {sumIn + sumOut > 0 ? `（输入 ${sumIn.toLocaleString()} · 输出 ${sumOut.toLocaleString()}）` : ""}
                {sumCost > 0 ? ` · 费用 ${fmtMoney(sumCost, true)}` : ""}
                {" "}· 峰值 {peak.toLocaleString()} / {peakUnit}
              </span>
              <span>{fmtX(data[data.length - 1].ts)}</span>
            </div>
          </>
        )}
      </CardContent>
    </Card>
  );
}

/// 概览排行条形图(ECharts 横向条形图,与「用量分布」同视觉语言);替代原统计表格,条尾直显 tokens 与调用次数。
/** ECharts HTML tooltip 使用 innerHTML；所有来自用户/配置/上游的标签必须先 HTML 转义，防止存储型 XSS。 */
function escHtml(v: unknown): string {
  return String(v ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c] as string));
}

function RankBars({ rows }: { rows: { label: string; used: number; calls: number }[] }) {
  const border = cssVar("--color-border", "#e4e4e7");
  const muted = cssVar("--color-muted-foreground", "#71717a");
  const compact = (v: number) => (v >= 1_000_000 ? `${(v / 1_000_000).toFixed(1)}M` : v >= 1_000 ? `${(v / 1_000).toFixed(0)}K` : String(Math.round(v)));
  // 排序后反转:ECharts 类目轴自下而上,反转让第一名显示在最上面。
  const sorted = [...rows].sort((a, b) => b.used - a.used);
  const option: EChartsCoreOption = {
    grid: { left: 8, right: 124, top: 10, bottom: 0, containLabel: true },
    tooltip: {
      trigger: "axis", axisPointer: { type: "shadow" }, confine: true,
      formatter: (params: any) => {
        const p = Array.isArray(params) ? params[0] : params;
        const r = sorted[p.dataIndex];
        if (!r) return "";
        return `<b>${escHtml(r.label)}</b><br/>${p.marker} ${r.used.toLocaleString()} tokens<br/><span style="color:${muted}">${r.calls.toLocaleString()} 次调用 · 占比 ${p.percent}%</span>`;
      },
    },
    xAxis: { type: "value", splitLine: { show: false }, axisLabel: { show: false }, axisLine: { show: false }, axisTick: { show: false } },
    yAxis: {
      type: "category",
      data: [...sorted].reverse().map((r) => r.label),
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 11, width: 96, overflow: "truncate" },
    },
    series: [{
      type: "bar",
      data: [...sorted].reverse().map((r, i, arr) => ({
        value: r.used,
        itemStyle: {
          // 浅→深横向渐变;第一名不透明强调,其余降透明度形成层次。
          color: { type: "linear", x: 0, y: 0, x2: 1, y2: 0, colorStops: [{ offset: 0, color: "#a5b4fc" }, { offset: 1, color: "#6366f1" }] },
          opacity: i === arr.length - 1 ? 1 : 0.62,
          borderRadius: [0, 3, 3, 0],
        },
      })),
      barMaxWidth: 14,
      showBackground: true,
      backgroundStyle: { color: "rgba(113,113,122,0.08)", borderRadius: [0, 3, 3, 0] },
      label: {
        show: true, position: "right", distance: 6, color: muted, fontSize: 11,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
        formatter: (p: any) => { const r = sorted[p.dataIndex]; return r ? `${compact(Number(p.value))} tokens · ${r.calls.toLocaleString()}次` : ""; },
      },
      emphasis: { itemStyle: { shadowBlur: 8, shadowColor: "rgba(99,102,241,0.35)", shadowOffsetX: 1 } },
    }],
  };
  return <EChart option={option} height={Math.max(150, sorted.length * 34 + 24)} />;
}

const KPI_TONES = {
  indigo: "bg-indigo-500/10 text-indigo-600",
  sky: "bg-sky-500/10 text-sky-600",
  emerald: "bg-emerald-500/10 text-emerald-600",
  amber: "bg-amber-500/10 text-amber-600",
} as const;

/// 概览 KPI 卡:彩色图标徽章 + 大数字 + 辅助说明。
function OverviewKpi({ label, value, sub, icon, tone }: { label: string; value: string; sub?: string; icon: React.ReactNode; tone: keyof typeof KPI_TONES }) {
  return (
    <Card>
      <CardContent className="pt-5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs text-muted-foreground">{label}</span>
          <span className={cn("flex h-7 w-7 items-center justify-center rounded-lg", KPI_TONES[tone])}>{icon}</span>
        </div>
        <div className="mono mt-1.5 text-2xl font-bold tracking-tight">{value}</div>
        {sub && <div className="mt-1 truncate text-xs text-muted-foreground">{sub}</div>}
      </CardContent>
    </Card>
  );
}

/// 累计一览单元:紧凑小统计块。
function MiniStat({ label, value, sub }: { label: string; value: string; sub?: string }) {
  return (
    <div className="min-w-0">
      <div className="text-xs text-muted-foreground">{label}</div>
      <div className="mono mt-0.5 truncate text-lg font-bold tracking-tight">{value}</div>
      {sub && <div className="mt-0.5 truncate text-[0.8rem] text-muted-foreground">{sub}</div>}
    </div>
  );
}

function OverviewPanel() {
  const [d, setD] = useState<OverviewResp | null>(null);
  const [cs, setCs] = useState<CacheStatsResp | null>(null);
  const [err, setErr] = useState("");
  const load = () => {
    setErr("");
    api.overview().then(setD).catch((e: any) => setErr(e?.message || "加载失败"));
    api.cacheStats().then(setCs).catch(() => { /* 缓存统计失败不阻塞概览 */ });
  };
  useEffect(() => { load(); }, []);
  const fmt = (n: number | undefined | null) => (n ?? 0).toLocaleString();
  // 费用动态精度:小于 1 分钱时保留 3 位有效数字(0.0000305 -> "$0.0000305"),避免被抹成 $0.0000。
  const money = (n: number | undefined | null) => fmtMoney(n, true);
  const t = d?.today;
  if (err) return (
    <div className="flex flex-col items-center gap-2 py-16">
      <p className="text-sm text-destructive">概览加载失败:{err}</p>
      <Button size="sm" variant="outline" onClick={load}>重试</Button>
    </div>
  );
  if (!d) return <p className="text-sm text-muted-foreground">加载中…</p>;
  return (
    <div className="space-y-5">
      {/* 今日运营 KPI:调用 / tokens(输入·输出) / 费用 / 缓存 */}
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <OverviewKpi tone="sky" icon={<Activity className="h-4 w-4" />} label="今日调用" value={`${fmt(t?.calls)} 次`} sub={`计费 ${fmt(t?.tokens)} tokens`} />
        {/* 主值用原始 tokens(输入+输出),与副标题口径一致;计费 tokens 是乘过倍率的折算值,单列在尾部避免"加起来对不上"。 */}
        <OverviewKpi tone="indigo" icon={<Zap className="h-4 w-4" />} label="今日 tokens" value={fmt((t?.input_tokens ?? 0) + (t?.output_tokens ?? 0))} sub={`输入 ${fmt(t?.input_tokens)} · 输出 ${fmt(t?.output_tokens)} · 计费 ${fmt(t?.tokens)}`} />
        <OverviewKpi tone="amber" icon={<DollarSign className="h-4 w-4" />} label="今日费用" value={money(t?.cost_usd)} sub={`累计 ${money(d?.total_cost_usd)}`} />
        <OverviewKpi tone="emerald" icon={<Database className="h-4 w-4" />} label="缓存命中率" value={cs ? `${(cs.hit_rate * 100).toFixed(1)}%` : "…"} sub={cs ? `命中 ${fmt(cs.hits)} 次 · 节省 ${fmt(cs.tokens_saved)} tokens` : "语义缓存统计"} />
      </div>

      {/* 累计一览 */}
      <Card>
        <CardContent className="grid grid-cols-2 gap-4 py-4 sm:grid-cols-4">
          <MiniStat label="用户数" value={fmt(d?.total_users)} sub={`活跃 ${fmt(d?.active_users)}`} />
          <MiniStat label="总调用" value={`${fmt(d?.total_requests)} 次`} />
          <MiniStat label="总消耗 tokens" value={fmt((d?.total_input_tokens ?? 0) + (d?.total_output_tokens ?? 0))} sub={`输入 ${fmt(d?.total_input_tokens)} · 输出 ${fmt(d?.total_output_tokens)} · 计费 ${fmt(d?.total_used)}`} />
          <MiniStat label="总余额 tokens" value={fmt(d?.total_balance)} />
        </CardContent>
      </Card>

      <TrendCard />

      <div className="grid gap-5 lg:grid-cols-2">
        <Card>
          <CardHeader><CardTitle className="text-base">用户消耗排行</CardTitle></CardHeader>
          <CardContent>
            {d.top_users.length === 0 ? <p className="text-sm text-muted-foreground">暂无消耗</p> : (
              <RankBars rows={d.top_users.map((u) => ({ label: u.name || String(u.user_id).slice(0, 8), used: u.used, calls: u.calls }))} />
            )}
          </CardContent>
        </Card>

        <Card>
          <CardHeader><CardTitle className="text-base">按模型统计</CardTitle></CardHeader>
          <CardContent>
            {d.by_model.length === 0 ? <p className="text-sm text-muted-foreground">暂无消耗</p> : (
              <RankBars rows={d.by_model.map((m) => ({ label: m.model || "—", used: m.used, calls: m.calls }))} />
            )}
          </CardContent>
        </Card>
      </div>
    </div>
  );
}

// 行内预算进度条:80% 转黄、95% 转红,耗尽显示「已耗尽」pill。
function BudgetBar({ label, used, budget }: { label: string; used: number; budget: number | null }) {
  if (!budget || budget <= 0) {
    return (
      <div className="flex items-center gap-1.5 whitespace-nowrap">
        <span className="w-3 text-[0.75rem] leading-none text-muted-foreground">{label}</span>
        <span className="text-xs leading-none text-muted-foreground">不限</span>
      </div>
    );
  }
  const pct = Math.min(100, Math.round((used / budget) * 100));
  const exhausted = used >= budget;
  const danger = exhausted || pct >= 95;
  const warn = pct >= 80;
  return (
    <div className="flex items-center gap-1.5 whitespace-nowrap">
      <span className="w-3 text-[0.75rem] leading-none text-muted-foreground">{label}</span>
      <div className="h-1.5 w-20 overflow-hidden rounded-full bg-muted">
        <div
          className={`h-full rounded-full transition-all ${danger ? "bg-destructive" : warn ? "bg-amber-500" : "bg-primary"}`}
          style={{ width: `${pct}%` }}
        />
      </div>
      {exhausted ? (
        <Badge variant="destructive" className="px-1.5 py-0 text-[0.75rem] leading-tight">已耗尽</Badge>
      ) : (
        <span className={`text-[0.75rem] leading-none ${danger ? "text-destructive" : warn ? "text-amber-500" : "text-muted-foreground"}`}>{pct}%</span>
      )}
    </div>
  );
}

function UsersPanel({ onAuthErr }: { onAuthErr: () => void }) {
  const [rows, setRows] = useState<UserRow[]>([]);
  const [groups, setGroups] = useState<GroupRow[]>([]);
  const [userGroups, setUserGroups] = useState<UserGroupRow[]>([]);
  const [defaults, setDefaults] = useState<{ concurrency_limit: number; rpm_limit: number; tpm_limit: number }>({ concurrency_limit: 16, rpm_limit: 0, tpm_limit: 0 });
  const [q, setQ] = useState("");
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [total, setTotal] = useState(0);
  const [userDlg, setUserDlg] = useState<{ edit: UserRow | null } | null>(null);
  const [chart, setChart] = useState<UserRow | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [pwdDlg, setPwdDlg] = useState<{ username: string; password: string } | null>(null);
  const [err, setErr] = useState("");
  const qRef = useRef("");
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const load = async () => {
    setErr("");
    try {
      const [u, g, ug] = await Promise.all([api.users(page, pageSize, qRef.current || undefined), api.groups(), api.userGroups()]);
      setRows(u.data); setGroups(g.data); setUserGroups(ug.data); setDefaults(ug.defaults); setTotal(u.total);
    } catch (e: any) {
      if (String(e.message).includes("auth")) onAuthErr();
      else setErr(e.message || "加载失败");
    }
  };
  useEffect(() => { load(); }, [page, pageSize]);
  // 卸载时清掉搜索防抖定时器,避免组件销毁后 setState。
  useEffect(() => () => { if (timerRef.current) clearTimeout(timerRef.current); }, []);

  // 服务端搜索:500ms 防抖,搜索范围覆盖全部用户(跨页),而非仅当前页。
  const onSearch = (v: string) => {
    setQ(v);
    qRef.current = v;
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      if (page !== 1) setPage(1);
      else load();
    }, 500);
  };
  const toggle = async (u: UserRow) => { await api.patchUser(u.id, { status: u.status === 0 ? 1 : 0 }); load(); };
  const bindGroup = async (u: UserRow, gid: number) => { await api.patchUser(u.id, { group_id: gid }); load(); };
  const bindUserGroup = async (u: UserRow, gid: number) => { await api.patchUser(u.id, { user_group_id: gid }); load(); };
  const resetPwd = async (u: UserRow) => {
    const r = await api.resetUserPassword(u.id);
    setPwdDlg({ username: u.username || u.phone || u.id.slice(0, 8), password: r.initial_password });
  };
  const del = (u: UserRow) => setConfirm({
    title: `删除用户「${u.username || u.phone || u.id.slice(0, 8)}」?`,
    desc: "该用户及其 API Key 将被删除,无法恢复。",
    action: async () => { await api.deleteUser(u.id); load(); },
  });

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <CardTitle className="whitespace-nowrap text-base">所有用户({total})</CardTitle>
            <div className="flex flex-wrap items-center gap-2">
              <Input className="w-full sm:w-56" placeholder="搜索用户名 / 手机号 / ID" value={q} onChange={(e) => onSearch(e.target.value)} />
              <Button size="sm" onClick={() => setUserDlg({ edit: null })}><Plus className="h-4 w-4" />创建用户</Button>
            </div>
          </div>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>用户</TableHead><TableHead>来源</TableHead><TableHead>总量</TableHead><TableHead>已用</TableHead>
                <TableHead>今日</TableHead><TableHead>预算</TableHead><TableHead title="可用余额 = 主余额 + 套餐余量(与门户概览一致)">可用余额</TableHead><TableHead>并发</TableHead>
                <TableHead>模型组</TableHead><TableHead>用户组</TableHead><TableHead>状态</TableHead><TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((u) => (
                <TableRow key={u.id}>
                  <TableCell>
                    <div className="flex items-center gap-2.5">
                      <Avatar name={u.display_name || u.username || u.phone || "?"} />
                      <div className="leading-tight">
                        <div>{u.display_name
                          ? <span>{u.display_name} <span className="text-xs text-muted-foreground">({u.username || "—"})</span></span>
                          : (u.username || <span className="text-muted-foreground">—</span>)}</div>
                        {u.phone && <div className="text-xs text-muted-foreground">{u.phone}</div>}
                      </div>
                    </div>
                  </TableCell>
                  <TableCell><Badge variant="muted">{SOURCE_LABEL[u.source ?? ""] ?? "—"}</Badge></TableCell>
                  <TableCell className="mono text-muted-foreground">{u.granted.toLocaleString()}</TableCell>
                  <TableCell className="mono">{u.used.toLocaleString()}</TableCell>
                  <TableCell className="mono">{u.today > 0 ? <span className="text-primary">{u.today.toLocaleString()}</span> : "0"}</TableCell>
                  <TableCell>
                    <div className="space-y-1">
                      <BudgetBar label="日" used={u.today} budget={u.budget_daily_tokens} />
                      <BudgetBar label="月" used={u.used_month} budget={u.budget_monthly_tokens} />
                    </div>
                  </TableCell>
                  <TableCell className="mono">
                    {(() => {
                      const avail = u.available_balance ?? u.balance;
                      const plan = u.plan_balance ?? 0;
                      return (
                        <span title={`主余额 ${u.balance.toLocaleString()} + 套餐余量 ${plan.toLocaleString()}`} className={cn(avail < 0 && "font-semibold text-destructive")}>
                          {avail.toLocaleString()}
                        </span>
                      );
                    })()}
                  </TableCell>
                  <TableCell>
                    {u.concurrency_limit == null
                      ? <span className="text-xs text-muted-foreground">默认</span>
                      : u.concurrency_limit === 0
                        ? <span className="text-xs text-muted-foreground">不限</span>
                        : <span className="mono">{u.concurrency_limit}</span>}
                  </TableCell>
                  <TableCell>
                    <select value={u.group_id || 0} onChange={(e) => bindGroup(u, Number(e.target.value))}
                      className="h-8 rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring">
                      <option value={0}>未绑定</option>
                      {groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
                    </select>
                  </TableCell>
                  <TableCell>
                    <select value={u.user_group_id ?? 0} onChange={(e) => bindUserGroup(u, Number(e.target.value))}
                      className="h-8 rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring">
                      <option value={0}>未挂组</option>
                      {userGroups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
                    </select>
                  </TableCell>
                  <TableCell>
                    {/* 欠费以「可用余额(主余额+套餐余量)」为准；只看主余额会在有套餐余量时误报欠费。 */}
                    {(u.available_balance ?? u.balance) <= 0
                      ? <Badge variant="destructive" title="可用余额（主余额 + 套餐余量）已用完，继续调用会被拒绝">欠费</Badge>
                      : u.status === 0 ? <Badge variant="success">正常</Badge> : <Badge variant="muted">禁用</Badge>}
                  </TableCell>
                  <TableCell>
                    <RowActions actions={[
                      { label: "趋势", icon: <TrendingUp className="h-4 w-4" />, onClick: () => setChart(u) },
                      { label: "编辑", icon: <Pencil className="h-4 w-4" />, onClick: () => setUserDlg({ edit: u }) },
                      { label: "重置密码", icon: <KeyRound className="h-4 w-4" />, onClick: () => resetPwd(u) },
                      { label: u.status === 0 ? "禁用" : "启用", icon: <Power className="h-4 w-4" />, onClick: () => toggle(u) },
                      { label: "删除", icon: <Trash2 className="h-4 w-4" />, variant: "destructive", onClick: () => del(u) },
                    ]} />
                  </TableCell>
                </TableRow>
              ))}
              {err && (
                <TableRow><TableCell colSpan={12} className="py-10 text-center text-sm text-destructive">
                  加载失败:{err} <Button size="sm" variant="outline" className="ml-2 h-7" onClick={load}>重试</Button>
                </TableCell></TableRow>
              )}
              {!err && rows.length === 0 && (
                <TableRow><TableCell colSpan={12} className="py-10 text-center text-sm text-muted-foreground">
                  {q.trim() ? `没有匹配「${q.trim()}」的用户` : "还没有用户,点击右上角创建"}
                </TableCell></TableRow>
              )}
            </TableBody>
          </Table>
          <PaginationBar page={page} pageSize={pageSize} total={total} onPageChange={setPage} onPageSizeChange={(s) => { setPage(1); setPageSize(s); }} />
        </CardContent>
      </Card>

      <UserDialog dlg={userDlg} groups={groups} userGroups={userGroups} defaults={defaults} onClose={() => setUserDlg(null)} onSaved={load} />
      <UserChartDialog user={chart} onClose={() => setChart(null)} />
      <PasswordResultDialog info={pwdDlg} onClose={() => setPwdDlg(null)} />
      <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
    </div>
  );
}

/// 重置/创建用户后的初始密码展示:明文 + 一键复制(密码已存档,后台可随时查看)。
function PasswordResultDialog({ info, onClose }: { info: { username: string; password: string } | null; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => { if (info) setCopied(false); }, [info]);
  return (
    <Dialog open={!!info} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>重置密码成功</DialogTitle>
          <DialogDescription>用户「{info?.username}」的新密码已生成。</DialogDescription>
        </DialogHeader>
        <div className="flex items-center gap-2 rounded-lg border bg-muted/40 px-3 py-2.5">
          <span className="mono flex-1 break-all text-sm font-semibold">{info?.password}</span>
          <Button size="sm" variant="outline" onClick={async () => { if (info && await copyText(info.password)) { setCopied(true); setTimeout(() => setCopied(false), 1500); } }}>
            {copied ? <Check className="h-4 w-4" /> : <Copy className="h-4 w-4" />}{copied ? "已复制" : "复制"}
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">请立即复制,该密码已存档可随时查看。</p>
      </DialogContent>
    </Dialog>
  );
}

/** 限额单元格:null = 继承全局(灰字+悬浮提示默认值),0 = 不限。 */
// 大数紧凑展示(K/M):用户组预算列防宽表,悬浮 title 看全值。
const compactTokens = (v: number) =>
  v >= 1_000_000 ? `${(v / 1_000_000).toFixed(v % 1_000_000 ? 1 : 0)}M` : v >= 1_000 ? `${(v / 1_000).toFixed(0)}K` : String(v);

function LimitCell({ v, def, compact }: { v: number | null; def?: number; compact?: boolean }) {
  if (v == null) return <span className="text-xs text-muted-foreground" title={def != null ? `继承全局(默认 ${def.toLocaleString()})` : "继承全局默认"}>继承全局</span>;
  if (v === 0) return <Badge variant="muted" className="text-[0.75rem]">不限</Badge>;
  const shown = v.toLocaleString();
  return <span className="mono" title={compact ? shown : undefined}>{compact ? compactTokens(v) : shown}</span>;
}

// ---- 套餐管理:定义 token 套餐(额度/有效期/售价预留),绑定到用户组后供充值选择 ----
function PlansPanel() {
  const [rows, setRows] = useState<PlanRow[]>([]);
  const [dlg, setDlg] = useState<{ edit: PlanRow | null } | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [err, setErr] = useState("");

  const load = async () => {
    setErr("");
    try { setRows((await api.plans()).data); }
    catch (e: any) { setErr(e.message || "加载失败"); }
  };
  useEffect(() => { load(); }, []);

  const del = (p: PlanRow) => setConfirm({
    title: `删除套餐「${p.name}」?`,
    desc: "组绑定与默认引用会一并清除;已发放的余量桶保留,存量用户不受影响。",
    action: async () => { await api.deletePlan(p.id); load(); },
  });

  const fmtTokens = (n: number) => (n >= 1_000_000 ? `${(n / 1_000_000).toFixed(n % 1_000_000 === 0 ? 0 : 1)}M` : n >= 1000 ? `${(n / 1000).toFixed(n % 1000 === 0 ? 0 : 1)}k` : String(n));

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="space-y-1">
              <CardTitle className="text-base">套餐管理</CardTitle>
              <CardDescription>套餐 = 一次发放的 token 额度包(含有效期)。绑定到用户组后,该组成员可充值对应套餐;扣费时优先消耗临期套餐,耗尽后回落主余额。</CardDescription>
            </div>
            <Button size="sm" onClick={() => setDlg({ edit: null })}><Plus className="h-4 w-4" />创建套餐</Button>
          </div>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>名称</TableHead>
                <TableHead className="text-right">含 tokens</TableHead>
                <TableHead className="text-right">有效期(天)</TableHead>
                <TableHead className="text-right">重置周期</TableHead>
                <TableHead className="text-right">购买上限</TableHead>
                <TableHead className="text-right">售价(元)</TableHead>
                <TableHead>说明</TableHead>
                <TableHead className="text-right">绑定组</TableHead>
                <TableHead className="text-right">已发放</TableHead>
                <TableHead>状态</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((p) => {
                const periodLabel: Record<string, string> = { none: "—", daily: "每日", weekly: "每周", monthly: "每月" };
                return (
                <TableRow key={p.id}>
                  <TableCell className="font-medium">{p.name}</TableCell>
                  <TableCell className="mono text-right" title={p.token_quota.toLocaleString()}>{fmtTokens(p.token_quota)}{p.reset_period && p.reset_period !== "none" && <span className="ml-0.5 text-[0.75rem] text-muted-foreground">/周期</span>}</TableCell>
                  <TableCell className="mono text-right">{p.validity_days}</TableCell>
                  <TableCell className="text-right text-xs">{periodLabel[p.reset_period ?? "none"]}</TableCell>
                  <TableCell className="mono text-right">{p.purchase_limit ? `${p.purchase_limit} 次` : "不限"}</TableCell>
                  <TableCell className="mono text-right">{p.price_cents > 0 ? (p.price_cents / 100).toFixed(2) : "—"}</TableCell>
                  <TableCell className="max-w-[240px] truncate text-xs text-muted-foreground" title={p.description}>{p.description || "—"}</TableCell>
                  <TableCell className="mono text-right">{p.group_count ?? 0}</TableCell>
                  <TableCell className="mono text-right">{p.issued_count ?? 0}</TableCell>
                  <TableCell>
                    {p.enabled
                      ? <Badge className="bg-emerald-500/10 text-emerald-700 ring-1 ring-inset ring-emerald-500/20">启用</Badge>
                      : <Badge variant="muted">停用</Badge>}
                  </TableCell>
                  <TableCell>
                    <RowActions actions={[
                      { label: "编辑", icon: <Pencil className="h-4 w-4" />, onClick: () => setDlg({ edit: p }) },
                      { label: "删除", icon: <Trash2 className="h-4 w-4" />, variant: "destructive", onClick: () => del(p) },
                    ]} />
                  </TableCell>
                </TableRow>
                );
              })}
              {rows.length === 0 && !err && (
                <TableRow><TableCell colSpan={11} className="py-10 text-center text-sm text-muted-foreground">还没有套餐;创建后到「用户组」里绑定默认套餐与可充值范围</TableCell></TableRow>
              )}
              {err && (
                <TableRow><TableCell colSpan={11} className="py-10 text-center text-sm text-destructive">
                  加载失败:{err} <Button size="sm" variant="outline" className="ml-2 h-7" onClick={load}>重试</Button>
                </TableCell></TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      <PlanDialog dlg={dlg} onClose={() => setDlg(null)} onSaved={load} />
      <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
    </div>
  );
}

function PlanDialog({ dlg, onClose, onSaved }: { dlg: { edit: PlanRow | null } | null; onClose: () => void; onSaved: () => void }) {
  const open = !!dlg;
  const edit = dlg?.edit ?? null;
  const [name, setName] = useState("");
  const [quota, setQuota] = useState("");
  const [days, setDays] = useState("30");
  const [price, setPrice] = useState("");
  const [desc, setDesc] = useState("");
  const [enabled, setEnabled] = useState(true);
  const [resetPeriod, setResetPeriod] = useState<ResetPeriod>("none");
  const [purchaseLimit, setPurchaseLimit] = useState("");
  const [upgradeGid, setUpgradeGid] = useState(0);
  const [downgradeGid, setDowngradeGid] = useState(0);
  const [userGroups, setUserGroups] = useState<UserGroupRow[]>([]);
  const [err, setErr] = useState("");
  // tokens 单位选择:避免手输长串零。mult 为该单位对应的 token 倍数。
  const QUOTA_UNITS = [
    { label: "万", mult: 1e4 },
    { label: "百万", mult: 1e6 },
    { label: "千万", mult: 1e7 },
    { label: "亿", mult: 1e8 },
  ];
  const [quotaUnit, setQuotaUnit] = useState(1e6);
  const [daysPreset, setDaysPreset] = useState<string>("30");
  useEffect(() => {
    if (open) {
      setName(edit?.name ?? ""); setErr("");
      const q = edit ? edit.token_quota : 0;
      // 从已有额度反推最合适的单位(能整除的最大单位)。
      const u = [...QUOTA_UNITS].reverse().find((x) => q > 0 && q % x.mult === 0);
      setQuotaUnit(q > 0 ? (u ? u.mult : 1) : 1e6); // 新建默认「百万」,编辑按能整除的最大单位反推。
      setQuota(q > 0 && u ? String(q / u.mult) : q > 0 ? String(q) : "");
      const d = edit ? edit.validity_days : 30;
      const preset = ["30", "90", "180", "365"].find((p) => Number(p) === d);
      setDaysPreset(preset ?? "custom");
      setDays(String(d));
      setPrice(edit && edit.price_cents > 0 ? (edit.price_cents / 100).toFixed(2) : "");
      setDesc(edit?.description ?? "");
      setEnabled(edit?.enabled ?? true);
      setResetPeriod(edit?.reset_period ?? "none");
      setPurchaseLimit(edit?.purchase_limit ? String(edit.purchase_limit) : "");
      setUpgradeGid(edit?.upgrade_user_group_id ?? 0);
      setDowngradeGid(edit?.downgrade_user_group_id ?? 0);
      api.userGroups().then((r) => setUserGroups(r.data)).catch(() => setUserGroups([]));
    }
  }, [dlg]);

  const submit = async () => {
    setErr("");
    if (!name.trim()) { setErr("请输入套餐名称"); return; }
    const qNum = Number(quota);
    const q = Math.round(qNum * quotaUnit);
    const d = Number(days);
    if (!Number.isFinite(qNum) || qNum <= 0) { setErr("token 额度需为正数"); return; }
    if (!Number.isSafeInteger(q) || q <= 0) { setErr("token 额度超出可表示范围"); return; }
    if (!Number.isInteger(d) || d <= 0) { setErr("有效期需为正整数(天)"); return; }
    const pc = price.trim() === "" ? 0 : Math.round(Number(price) * 100);
    if (!Number.isFinite(pc) || pc < 0) { setErr("售价格式不正确"); return; }
    const pl = purchaseLimit.trim() === "" ? 0 : Number(purchaseLimit);
    if (!Number.isInteger(pl) || pl < 0) { setErr("购买上限需为非负整数(0 = 不限)"); return; }
    if (downgradeGid > 0 && upgradeGid === 0) { setErr("配置了到期降级分组时,需先选择购买升级分组(降级仅在用户处于升级组时触发)"); return; }
    const body: PlanBody = {
      name: name.trim(), token_quota: q, validity_days: d, price_cents: pc, description: desc.trim(),
      reset_period: resetPeriod, purchase_limit: pl,
      upgrade_user_group_id: upgradeGid > 0 ? upgradeGid : null,
      downgrade_user_group_id: downgradeGid > 0 ? downgradeGid : null,
    };
    try {
      if (edit) await api.updatePlan(edit.id, { ...body, enabled });
      else await api.createPlan(body);
      onSaved(); onClose();
    } catch (e: any) { setErr(e.message); }
  };

  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="pt-0 pb-0">
        <DialogHeader className="sticky top-0 z-10 -mx-6 -mb-4 border-b border-border bg-card px-6 pb-3 pt-6">
          <DialogTitle>{edit ? "编辑套餐" : "创建套餐"}</DialogTitle>
          <DialogDescription>套餐是面向付费的额度包:扣费优先消耗临期套餐余量,耗尽后扣主余额。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div><label className="mb-1 block text-xs text-muted-foreground">名称 *</label>
            <Input placeholder="如:体验版 / 标准版 / 旗舰版" value={name} maxLength={32} onChange={(e) => setName(e.target.value)} autoFocus /></div>
          <div className="grid grid-cols-3 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">含 tokens *</label>
              <div className="flex gap-1.5">
                <Input placeholder="如 100" value={quota} onChange={(e) => setQuota(e.target.value)} inputMode="decimal" />
                <select value={quotaUnit} onChange={(e) => setQuotaUnit(Number(e.target.value))}
                  className="h-9 w-20 shrink-0 rounded-lg border border-input bg-card px-2 text-sm shadow-card focus:border-brand-400 focus:outline-none focus:ring-4 focus:ring-brand-500/15">
                  {QUOTA_UNITS.map((u) => <option key={u.mult} value={u.mult}>{u.label}</option>)}
                  <option value={1}>精确</option>
                </select>
              </div>
              {Number(quota) > 0 && (
                <p className="mt-1 text-[0.8rem] text-muted-foreground">= {(Number(quota) * quotaUnit).toLocaleString()} tokens</p>
              )}</div>
            <div><label className="mb-1 block text-xs text-muted-foreground">有效期 *</label>
              <select value={daysPreset} onChange={(e) => {
                const v = e.target.value; setDaysPreset(v);
                if (v !== "custom") setDays(v);
              }} className="h-9 w-full rounded-lg border border-input bg-card px-2.5 text-sm shadow-card focus:border-brand-400 focus:outline-none focus:ring-4 focus:ring-brand-500/15">
                <option value="30">1 个月(30 天)</option>
                <option value="90">3 个月(90 天)</option>
                <option value="180">半年(180 天)</option>
                <option value="365">一年(365 天)</option>
                <option value="custom">自定义…</option>
              </select>
              {daysPreset === "custom" && (
                <Input className="mt-1.5" placeholder="天数" value={days} onChange={(e) => setDays(e.target.value)} inputMode="numeric" />
              )}</div>
            <div><label className="mb-1 block text-xs text-muted-foreground">售价(元,预留)</label>
              <Input placeholder="如 9.90" value={price} onChange={(e) => setPrice(e.target.value)} /></div>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">额度重置周期</label>
              <select value={resetPeriod} onChange={(e) => setResetPeriod(e.target.value as ResetPeriod)}
                className="h-9 w-full rounded-lg border border-input bg-card px-2.5 text-sm shadow-card focus:border-brand-400 focus:outline-none focus:ring-4 focus:ring-brand-500/15">
                <option value="none">不重置(一次性额度,用完即止)</option>
                <option value="daily">每日重置</option>
                <option value="weekly">每周重置</option>
                <option value="monthly">每月重置(按 30 天)</option>
              </select>
              <p className="mt-1 text-[0.8rem] text-muted-foreground">选了周期后,「含 tokens」= 每个周期的额度;到重置点自动补满,总有效期到即套餐终止。</p></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">购买上限(0 = 不限)</label>
              <Input placeholder="同一用户最多可获取次数" value={purchaseLimit} onChange={(e) => setPurchaseLimit(e.target.value)} />
              <p className="mt-1 text-[0.8rem] text-muted-foreground">仅约束门户购买/自助充值;管理端手动发放不受限。统计含已过期的历史发放。</p></div>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">购买升级分组(可选)</label>
              <select value={upgradeGid} onChange={(e) => { const v = Number(e.target.value); setUpgradeGid(v); if (v === 0) setDowngradeGid(0); }}
                className="h-9 w-full rounded-lg border border-input bg-card px-2.5 text-sm shadow-card focus:border-brand-400 focus:outline-none focus:ring-4 focus:ring-brand-500/15">
                <option value={0}>不变更</option>
                {userGroups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
              </select>
              <p className="mt-1 text-[0.8rem] text-muted-foreground">购买/充值该套餐后,用户自动切换到该用户组(享受其模型组绑定与限额)。付费套餐选此项即「升级」。</p></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">到期降级分组(可选)</label>
              <select value={downgradeGid} onChange={(e) => setDowngradeGid(Number(e.target.value))} disabled={upgradeGid === 0}
                className="h-9 w-full rounded-lg border border-input bg-card px-2.5 text-sm shadow-card focus:border-brand-400 focus:outline-none focus:ring-4 focus:ring-brand-500/15 disabled:opacity-50">
                <option value={0}>不变更</option>
                {userGroups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
              </select>
              <p className="mt-1 text-[0.8rem] text-muted-foreground">该套餐全部到期后,用户自动降回所选用户组(通常选挂了标准套餐的默认组,每小时检查一次)。</p></div>
          </div>
          <div><label className="mb-1 block text-xs text-muted-foreground">说明</label>
            <Input placeholder="套餐说明(展示给用户)" value={desc} maxLength={100} onChange={(e) => setDesc(e.target.value)} /></div>
          {edit && (
            <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
              启用(停用后不可再充值,已有余量仍可消耗)
            </label>
          )}
        </div>
        {/* 底栏吸底:额度/周期/升降级组字段较多,保存按钮不能随内容滚出视野。 */}
        <div className="sticky bottom-0 -mx-6 flex shrink-0 items-center justify-end gap-2 border-t border-border bg-card px-6 py-3.5">
          {err && <p className="mr-auto text-sm text-destructive">{err}</p>}
          <Button variant="outline" onClick={onClose}>取消</Button>
          <Button onClick={submit}>{edit ? "保存" : "创建"}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function UserGroupsPanel() {
  const [rows, setRows] = useState<UserGroupRow[]>([]);
  const [groups, setGroups] = useState<GroupRow[]>([]);
  const [plansCache, setPlansCache] = useState<PlanRow[]>([]);
  const [defaults, setDefaults] = useState<{ concurrency_limit: number; rpm_limit: number; tpm_limit: number }>({ concurrency_limit: 0, rpm_limit: 0, tpm_limit: 0 });
  const [dlg, setDlg] = useState<{ edit: UserGroupRow | null } | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [err, setErr] = useState("");
  // 客户端分页(用户组数量有限,无服务端分页端点)
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  // 手动刷新态:组列表、全局默认限额、模型组名、套餐名一次拉齐。
  const [refreshing, setRefreshing] = useState(false);

  const load = async () => {
    setErr("");
    try {
      const [r, g, pl] = await Promise.all([api.userGroups(), api.groups(), api.plans()]);
      setRows(r.data); setDefaults(r.defaults); setGroups(g.data); setPlansCache(pl.data);
    } catch (e: any) {
      // 401 已由 api 层广播全局跳登录;其余错误就地展示,避免整页静默空白。
      setErr(e.message || "加载失败");
    }
  };
  useEffect(() => { load(); }, []);
  // 手动刷新:在别处改了模型组/套餐后无需切换菜单即可对齐名称与限额。
  const reload = async () => {
    setRefreshing(true);
    try { await load(); } finally { setRefreshing(false); }
  };

  const del = (g: UserGroupRow) => setConfirm({
    title: `删除用户组「${g.name}」?`,
    desc: g.member_count > 0
      ? `组内 ${g.member_count} 个用户将解挂并回落全局默认限额。`
      : "该组暂无成员,删除后不可恢复。",
    action: async () => { await api.deleteUserGroup(g.id); load(); },
  });

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="space-y-1">
              <CardTitle className="text-base">用户组(限额模板)</CardTitle>
              <CardDescription>控制并发 / 速率 / 预算;绑定模型组后决定可调用的模型。</CardDescription>
            </div>
            <div className="flex items-center gap-2">
              <Button variant="outline" size="sm" onClick={reload} disabled={refreshing} title="重新拉取用户组列表、全局默认限额与模型组/套餐名称">
                <RefreshCw className={cn("h-4 w-4", refreshing && "animate-spin")} />刷新
              </Button>
              <Button size="sm" onClick={() => setDlg({ edit: null })}><Plus className="h-4 w-4" />创建用户组</Button>
            </div>
          </div>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>名称</TableHead><TableHead>模型组绑定(优先级)</TableHead><TableHead>套餐</TableHead><TableHead>并发上限</TableHead><TableHead>RPM</TableHead><TableHead>TPM</TableHead>
                <TableHead>日预算</TableHead><TableHead>月预算</TableHead><TableHead>成员数</TableHead><TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.slice((page - 1) * pageSize, page * pageSize).map((g) => (
                <TableRow key={g.id}>
                  <TableCell className="max-w-[160px] truncate font-medium" title={g.name}>{g.name}</TableCell>
                  <TableCell className="max-w-[220px]">
                    {g.model_group_ids.length > 0 ? (
                      <div className="flex flex-wrap gap-1">
                        {g.model_group_ids.map((gid, i) => (
                          <span key={gid} className="inline-flex items-center gap-1 rounded-md bg-muted/60 px-1.5 py-0.5 text-xs">
                            <span className="mono text-[0.75rem] text-muted-foreground">{i + 1}</span>
                            {groups.find((x) => x.id === gid)?.name ?? `#${gid}`}
                          </span>
                        ))}
                      </div>
                    ) : (
                      <span className="text-xs text-muted-foreground" title="组内用户沿用其直属模型组(users.group_id)">未绑定 · 沿用用户直属组</span>
                    )}
                  </TableCell>
                  <TableCell className="max-w-[160px]">
                    {g.default_plan_id || g.plan_ids.length > 0 ? (
                      <div className="flex flex-wrap gap-1">
                        {g.default_plan_id && (
                          <span className="rounded-md bg-brand-100 px-1.5 py-0.5 text-xs font-medium text-brand-700 dark:bg-brand-950/40 dark:text-brand-300" title="默认套餐:注册/入组自动发放">
                            ★ {plansCache.find((p) => p.id === g.default_plan_id)?.name ?? "默认套餐"}
                          </span>
                        )}
                        {g.plan_ids.filter((pid) => pid !== g.default_plan_id).map((pid) => (
                          <span key={pid} className="rounded-md bg-muted/60 px-1.5 py-0.5 text-xs">{plansCache.find((p) => p.id === pid)?.name ?? "套餐"}</span>
                        ))}
                      </div>
                    ) : (
                      <span className="text-xs text-muted-foreground">未绑定</span>
                    )}
                  </TableCell>
                  <TableCell><LimitCell v={g.max_concurrency} def={defaults.concurrency_limit} /></TableCell>
                  <TableCell><LimitCell v={g.rpm_limit} def={defaults.rpm_limit} /></TableCell>
                  <TableCell><LimitCell v={g.tpm_limit} def={defaults.tpm_limit} /></TableCell>
                  <TableCell><LimitCell v={g.budget_daily_tokens} compact /></TableCell>
                  <TableCell><LimitCell v={g.budget_monthly_tokens} compact /></TableCell>
                  <TableCell>
                    {g.member_count > 0
                      ? <span className="mono font-medium">{g.member_count}</span>
                      : <span className="text-xs text-muted-foreground">0</span>}
                  </TableCell>
                  <TableCell>
                    <RowActions actions={[
                      { label: "编辑", icon: <Pencil className="h-4 w-4" />, onClick: () => setDlg({ edit: g }) },
                      { label: "删除", icon: <Trash2 className="h-4 w-4" />, variant: "destructive", onClick: () => del(g) },
                    ]} />
                  </TableCell>
                </TableRow>
              ))}
              {rows.length === 0 && !err && (
                <TableRow><TableCell colSpan={10} className="py-10 text-center text-sm text-muted-foreground">还没有用户组,创建后可在用户管理里批量套用限额</TableCell></TableRow>
              )}
              {err && (
                <TableRow><TableCell colSpan={10} className="py-10 text-center text-sm text-destructive">
                  加载失败:{err} <Button size="sm" variant="outline" className="ml-2 h-7" onClick={load}>重试</Button>
                </TableCell></TableRow>
              )}
            </TableBody>
          </Table>
          <PaginationBar page={page} pageSize={pageSize} total={rows.length} onPageChange={setPage} onPageSizeChange={(s) => { setPage(1); setPageSize(s); }} />
        </CardContent>
      </Card>

      <UserGroupDialog dlg={dlg} defaults={defaults} groups={groups} onClose={() => setDlg(null)} onSaved={load} />
      <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
    </div>
  );
}

function UserGroupDialog({ dlg, defaults, groups, onClose, onSaved }: { dlg: { edit: UserGroupRow | null } | null; defaults: { concurrency_limit: number; rpm_limit: number; tpm_limit: number }; groups: GroupRow[]; onClose: () => void; onSaved: () => void }) {
  const open = !!dlg;
  const edit = dlg?.edit ?? null;
  const [name, setName] = useState("");
  const [conc, setConc] = useState("");
  const [rpm, setRpm] = useState("");
  const [tpm, setTpm] = useState("");
  const [daily, setDaily] = useState("");
  const [monthly, setMonthly] = useState("");
  // 绑定的有序模型组(下标即优先级,0=最高)。
  const [mgIds, setMgIds] = useState<number[]>([]);
  const [mgPick, setMgPick] = useState("0");
  // 套餐:默认套餐(单选) + 绑定套餐(多选)
  const [plans, setPlans] = useState<PlanRow[]>([]);
  const [defPlan, setDefPlan] = useState<string>("");
  const [planIds, setPlanIds] = useState<string[]>([]);
  const [err, setErr] = useState("");
  useEffect(() => {
    api.plans().then((r) => setPlans(r.data)).catch(() => { /* 套餐加载失败不阻塞组编辑 */ });
  }, []);
  useEffect(() => {
    if (open) {
      setName(edit?.name ?? ""); setErr("");
      setDefPlan(edit?.default_plan_id ?? ""); setPlanIds(edit?.plan_ids ?? []);
      setConc(edit?.max_concurrency == null ? "" : String(edit.max_concurrency));
      setRpm(edit?.rpm_limit == null ? "" : String(edit.rpm_limit));
      setTpm(edit?.tpm_limit == null ? "" : String(edit.tpm_limit));
      setDaily(edit?.budget_daily_tokens == null ? "" : String(edit.budget_daily_tokens));
      setMonthly(edit?.budget_monthly_tokens == null ? "" : String(edit.budget_monthly_tokens));
      setMgIds(edit?.model_group_ids ?? []); setMgPick("0");
    }
  }, [dlg]);

  // 空串 = null(继承全局默认),数字 = 显式限额,0 = 不限
  const num = (s: string) => (s.trim() === "" ? null : Number(s));
  const nameOf = (id: number) => groups.find((g) => g.id === id)?.name ?? `#${id}`;
  const move = (i: number, d: -1 | 1) => {
    const j = i + d;
    if (j < 0 || j >= mgIds.length) return;
    const next = [...mgIds];
    [next[i], next[j]] = [next[j], next[i]];
    setMgIds(next);
  };

  const submit = async () => {
    setErr("");
    if (!name.trim()) { setErr("请输入用户组名称"); return; }
    const vals = {
      max_concurrency: num(conc), rpm_limit: num(rpm), tpm_limit: num(tpm),
      budget_daily_tokens: num(daily), budget_monthly_tokens: num(monthly),
      model_group_ids: mgIds,
      default_plan_id: defPlan || null,
      plan_ids: planIds,
    };
    for (const v of [vals.max_concurrency, vals.rpm_limit, vals.tpm_limit, vals.budget_daily_tokens, vals.budget_monthly_tokens]) {
      if (v != null && (!Number.isFinite(v) || v < 0)) { setErr("限额需为非负数字,留空 = 继承全局,0 = 不限"); return; }
      if (v != null && !Number.isInteger(v)) { setErr("限额需为整数"); return; }
    }
    try {
      if (edit) await api.patchUserGroup(edit.id, { name: name.trim(), ...vals });
      else await api.addUserGroup({ name: name.trim(), ...vals });
      onSaved(); onClose();
    } catch (e: any) { setErr(e.message); }
  };

  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="pt-0 pb-0">
        {/* 长表单:标题吸顶,滚动到中部也知道自己在改哪个对象 */}
        <DialogHeader className="sticky top-0 z-10 -mx-6 -mb-4 border-b border-border bg-card px-6 pb-3 pt-6">
          <DialogTitle>{edit ? "编辑用户组" : "创建用户组"}</DialogTitle>
          <DialogDescription>留空 = 继承全局默认,0 = 显式不限;改完组限额会自动重算组内用户的生效限额。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div><label className="mb-1 block text-xs text-muted-foreground">名称 *</label>
            <Input placeholder="如:基础版 / 专业版 / 旗舰版" value={name} maxLength={32} onChange={(e) => setName(e.target.value)} autoFocus /></div>
          <div className="rounded-lg border border-border p-3">
            <div className="mb-2 flex items-center justify-between gap-2">
              <label className="text-xs font-medium text-muted-foreground">模型组绑定(自上而下 = 优先级从高到低)</label>
            </div>
            {mgIds.length === 0 && (
              <p className="mb-2 text-xs text-muted-foreground">未绑定模型组:组内用户沿用其「直属模型组」。</p>
            )}
            <div className="space-y-1.5">
              {mgIds.map((gid, i) => (
                <div key={gid} className="flex items-center gap-2 rounded-md bg-muted/50 px-2 py-1.5 text-sm">
                  <span className="mono w-5 text-center text-xs text-muted-foreground">{i + 1}</span>
                  <span className="min-w-0 flex-1 truncate font-medium">{nameOf(gid)}</span>
                  {i === 0 && <span className="rounded bg-brand-100 px-1.5 py-0.5 text-[0.75rem] font-medium text-brand-700">主用</span>}
                  {i > 0 && <span className="rounded bg-muted px-1.5 py-0.5 text-[0.75rem] text-muted-foreground">容灾</span>}
                  <button type="button" aria-label="上移" disabled={i === 0} onClick={() => move(i, -1)}
                    className="rounded p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-30"><ArrowUp className="h-3.5 w-3.5" /></button>
                  <button type="button" aria-label="下移" disabled={i === mgIds.length - 1} onClick={() => move(i, 1)}
                    className="rounded p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-30"><ArrowDown className="h-3.5 w-3.5" /></button>
                  <button type="button" aria-label="移除" onClick={() => setMgIds(mgIds.filter((x) => x !== gid))}
                    className="rounded p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-destructive"><X className="h-3.5 w-3.5" /></button>
                </div>
              ))}
            </div>
            <div className="mt-2 flex gap-2">
              <select value={mgPick} onChange={(e) => setMgPick(e.target.value)}
                className="h-9 min-w-0 flex-1 rounded-lg border border-input bg-card px-2.5 text-sm shadow-card transition-[border-color,box-shadow] hover:border-border-strong focus:border-brand-400 focus:outline-none focus:ring-4 focus:ring-brand-500/15">
                <option value="0">选择要添加的模型组…</option>
                {groups.filter((g) => !mgIds.includes(g.id)).map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
              </select>
              <Button size="sm" variant="outline" disabled={mgPick === "0"}
                onClick={() => { setMgIds([...mgIds, Number(mgPick)]); setMgPick("0"); }}>
                <Plus className="h-4 w-4" />添加
              </Button>
            </div>
            {groups.length === 0 && (
              <p className="mt-2 text-xs text-destructive">还没有模型组,请先到「模型组」页创建,再回来绑定。</p>
            )}
            <p className="mt-2 text-xs leading-5 text-muted-foreground">
              请求先命中高优先级组;同名对外模型在组内按<b>该组自己的负载策略</b>分流,全部失败才跨组容灾到下一组。
            </p>
          </div>
          <div className="rounded-lg border border-border p-3">
            <label className="mb-2 block text-xs font-medium text-muted-foreground">套餐绑定(充值可选范围;默认套餐在成员注册/入组时自动发放)</label>
            {plans.length === 0 ? (
              <p className="text-xs text-muted-foreground">还没有套餐,请先到「套餐管理」创建。</p>
            ) : (
              <>
                <div className="mb-2">
                  <select value={defPlan} onChange={(e) => setDefPlan(e.target.value)}
                    className="h-9 w-full rounded-lg border border-input bg-card px-2.5 text-sm">
                    <option value="">无默认套餐(注册只发系统赠送额度)</option>
                    {plans.filter((p) => p.enabled || p.id === defPlan).map((p) => (
                      <option key={p.id} value={p.id}>{p.name}(含 {p.token_quota.toLocaleString()} tokens / {p.validity_days} 天)</option>
                    ))}
                  </select>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {plans.filter((p) => p.enabled || planIds.includes(p.id)).map((p) => {
                    const on = planIds.includes(p.id);
                    return (
                      <button key={p.id} type="button"
                        className={cn("rounded-md border px-2 py-1 text-xs transition", on ? "border-brand-400 bg-brand-50 text-brand-700 dark:bg-brand-950/40 dark:text-brand-300" : "border-border text-muted-foreground hover:bg-muted/60")}
                        onClick={() => setPlanIds(on ? planIds.filter((x) => x !== p.id) : [...planIds, p.id])}>
                        {on ? "✓ " : ""}{p.name}
                      </button>
                    );
                  })}
                </div>
              </>
            )}
          </div>
          <div className="grid grid-cols-3 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">并发上限</label>
              <Input placeholder={`继承全局(${defaults.concurrency_limit})`} value={conc} onChange={(e) => setConc(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">RPM(次/分)</label>
              <Input placeholder={`继承全局(${defaults.rpm_limit})`} value={rpm} onChange={(e) => setRpm(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">TPM(tokens/分)</label>
              <Input placeholder={`继承全局(${defaults.tpm_limit})`} value={tpm} onChange={(e) => setTpm(e.target.value)} /></div>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">日预算 tokens</label>
              <Input placeholder="继承全局" value={daily} onChange={(e) => setDaily(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">月预算 tokens</label>
              <Input placeholder="继承全局" value={monthly} onChange={(e) => setMonthly(e.target.value)} /></div>
          </div>
        </div>
        {/* 底部操作区吸底:模型组绑定 + 套餐 + 5 项限额叠起来常超一屏,「保存」必须常驻可见。 */}
        <div className="sticky bottom-0 -mx-6 flex shrink-0 items-center justify-end gap-2 border-t border-border bg-card px-6 py-3.5">
          {err && <p className="mr-auto text-sm text-destructive">{err}</p>}
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={!name.trim()}>
            {edit ? <Check className="h-4 w-4" /> : <Plus className="h-4 w-4" />}{edit ? "保存" : "创建"}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}


// ============================================================
// API 密钥(用户 Key 集中管控:审批 / 模型范围 / 吊销)
// ============================================================

/** 时间列展示:兼容 "@unix秒" / 纯数字秒 / ISO 字符串,输出 YYYY-MM-DD HH:mm。 */
function fmtDateTime(v: string | null | undefined): string {
  if (!v) return "—";
  const raw = String(v).replace(/^@/, "");
  const tsMs = /^\d+$/.test(raw) ? Number(raw) * 1000 : NaN;
  const d = isFinite(tsMs) ? new Date(tsMs) : new Date(raw);
  if (isNaN(d.getTime())) return "—";
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

type KeyStatusFilter = "all" | "enabled" | "pending" | "revoked";
const KEY_STATUS_TABS: { v: KeyStatusFilter; label: string }[] = [
  { v: "all", label: "全部" },
  { v: "enabled", label: "启用" },
  { v: "pending", label: "待审批" },
  { v: "revoked", label: "已吊销" },
];

function KeysPanel() {
  const [rows, setRows] = useState<AdminKeyRow[]>([]);
  const [err, setErr] = useState("");
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [scope, setScope] = useState<AdminKeyRow | null>(null);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [total, setTotal] = useState(0);
  const [statusFilter, setStatusFilter] = useState<KeyStatusFilter>("all");
  const [kw, setKw] = useState("");

  const load = async (p?: number, size?: number) => {
    setErr("");
    const pg = p ?? page;
    try {
      const r = await api.allKeys(pg, size ?? pageSize, statusFilter === "all" ? undefined : statusFilter, kw);
      setRows(r.data);
      setTotal(r.total);
      setPage(pg);
    } catch (e: any) {
      // 401 已由 api 层广播全局跳登录;其余错误就地展示。
      setErr(e.message || "加载失败");
    }
  };
  useEffect(() => { load(1); }, [statusFilter]);
  // 关键字防抖:300ms 后回第 1 页服务端搜索。
  const firstKw = useRef(true);
  useEffect(() => {
    if (firstKw.current) { firstKw.current = false; return; }
    const t = setTimeout(() => load(1), 300);
    return () => clearTimeout(t);
    /* eslint-disable-next-line react-hooks/exhaustive-deps */
  }, [kw]);

  // 撤销审批:Key 状态回到「待审批」并立即从内存摘除 → 不可用;批准后恢复。
  const setApproved = async (k: AdminKeyRow, approved: boolean) => {
    try { await api.patchKey(k.id, { approved }); await load(); }
    catch (e: any) { setErr(e.message); }
  };
  // 吊销:硬删除该密钥(行移除,不可恢复)。
  const revoke = (k: AdminKeyRow) => setConfirm({
    title: "吊销并删除该 Key?",
    desc: "密钥将立即删除,使用它的应用会中断,且不可恢复。",
    confirmLabel: "吊销删除",
    action: async () => { await api.revokeKey(k.id); await load(); },
  });

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="space-y-1">
            <CardTitle className="text-base">API 密钥</CardTitle>
            <CardDescription>全部用户 Key 的集中管控:审批、模型范围与吊销,操作即时生效。</CardDescription>
          </div>
        </CardHeader>
        <CardContent>
          <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
            <div className="inline-flex rounded-lg border border-input bg-card p-0.5 text-xs">
              {KEY_STATUS_TABS.map(({ v, label }) => (
                <button key={v} onClick={() => setStatusFilter(v)}
                  className={cn("rounded-md px-3 py-1 transition-colors",
                    statusFilter === v ? "bg-primary font-medium text-primary-foreground" : "text-muted-foreground hover:text-foreground")}>
                  {label}
                </button>
              ))}
            </div>
            <div className="relative w-64">
              <Search className="absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input className="h-8 pl-8" placeholder="搜索属主(用户名/手机号)" value={kw} onChange={(e) => setKw(e.target.value)} />
            </div>
          </div>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>属主</TableHead><TableHead>接口</TableHead><TableHead>Key</TableHead>
                <TableHead>状态</TableHead><TableHead>模型范围</TableHead><TableHead>创建时间</TableHead><TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((k) => {
                const models = k.allowed_models ?? [];
                return (
                  <TableRow key={k.id}>
                    <TableCell className="max-w-[160px] truncate font-medium" title={k.username || k.phone || k.user_id}>
                      {k.username || k.phone || k.user_id.slice(0, 8)}
                    </TableCell>
                    <TableCell><Badge variant="muted">{k.interface_kind}</Badge></TableCell>
                    <TableCell><span className="mono text-xs" title={`完整前缀 ${k.key_prefix}`}>{k.key_masked || k.key_prefix}</span></TableCell>
                    <TableCell>
                      {k.revoked ? <Badge variant="muted">已吊销</Badge>
                        : k.status === 1 ? <Badge variant="muted" className="border-amber-500/30 bg-amber-500/10 text-amber-600">待审批</Badge>
                        : <Badge variant="success">启用</Badge>}
                    </TableCell>
                    <TableCell>
                      {models.length === 0
                        ? <span className="text-xs text-muted-foreground">组内全部</span>
                        : <span className="text-xs" title={models.join("\n")}>
                            {models.slice(0, 3).join(", ")}{models.length > 3 ? ` +${models.length - 3}` : ""}
                          </span>}
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">{fmtDateTime(k.created_at)}</TableCell>
                    <TableCell>
                      {!k.revoked && (
                        <RowActions max={3} actions={[
                          { label: "配置范围", icon: <SlidersHorizontal className="h-4 w-4" />, onClick: () => setScope(k) },
                          ...(k.status === 1 ? [{ label: "批准", icon: <Check className="h-4 w-4" />, onClick: () => setApproved(k, true) }] : []),
                          ...(k.status !== 1 ? [{ label: "撤销审批", icon: <Undo2 className="h-4 w-4" />, onClick: () => setApproved(k, false) }] : []),
                          { label: "吊销", icon: <Ban className="h-4 w-4" />, variant: "destructive" as const, onClick: () => revoke(k) },
                        ]} />
                      )}
                    </TableCell>
                  </TableRow>
                );
              })}
              {rows.length === 0 && !err && (
                <TableRow><TableCell colSpan={7} className="py-10 text-center text-sm text-muted-foreground">暂无符合条件的 API Key</TableCell></TableRow>
              )}
              {err && (
                <TableRow><TableCell colSpan={7} className="py-10 text-center text-sm text-destructive">
                  加载失败:{err} <Button size="sm" variant="outline" className="ml-2 h-7" onClick={() => load()}>重试</Button>
                </TableCell></TableRow>
              )}
            </TableBody>
          </Table>
          <PaginationBar page={page} pageSize={pageSize} total={total} onPageChange={(p) => load(p)} onPageSizeChange={(s) => { setPageSize(s); load(1, s); }} />
        </CardContent>
      </Card>

      <KeyScopeDialog keyRow={scope} onClose={() => setScope(null)} onSaved={() => load()} />
      <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
    </div>
  );
}

function KeyScopeDialog({ keyRow, onClose, onSaved }: { keyRow: AdminKeyRow | null; onClose: () => void; onSaved: () => void }) {
  const open = !!keyRow;
  const [text, setText] = useState("");
  const [err, setErr] = useState("");
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    if (open) { setText((keyRow?.allowed_models ?? []).join("\n")); setErr(""); }
  }, [keyRow]);

  const submit = async () => {
    if (!keyRow) return;
    const models = text.split("\n").map((s) => s.trim()).filter(Boolean);
    if (models.join("\n") === (keyRow.allowed_models ?? []).join("\n")) { onClose(); return; }
    setSaving(true); setErr("");
    try {
      await api.patchKey(keyRow.id, { allowed_models: models });
      onSaved(); onClose();
    } catch (e: any) { setErr(e.message); } finally { setSaving(false); }
  };

  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>配置模型范围</DialogTitle>
          <DialogDescription>留空 = 不限(用户组内全部模型);每行一个模型名。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <textarea rows={6} placeholder={"gpt-4o\nclaude-sonnet-4"}
            className="w-full rounded-lg border border-input bg-card p-2 font-mono text-xs focus:outline-none focus:ring-2 focus:ring-ring"
            value={text} onChange={(e) => setText(e.target.value)} />
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={saving}>{saving ? "保存中…" : "保存"}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

const HEALTH_META: Record<ProviderHealthItem["status"], { label: string; cls: string; dot: string; pulse?: boolean }> = {
  ok:       { label: "健康",   cls: "bg-success/10 text-success", dot: "bg-success" },
  degraded: { label: "有失败", cls: "bg-warning/10 text-warning-foreground ring-1 ring-warning/20", dot: "bg-warning" },
  down:     { label: "异常",   cls: "bg-destructive/10 text-destructive ring-1 ring-destructive/20", dot: "bg-destructive" },
  broken:   { label: "熔断中", cls: "bg-destructive/10 text-destructive ring-1 ring-destructive/20", dot: "bg-destructive", pulse: true },
  idle:     { label: "无请求", cls: "bg-muted text-muted-foreground", dot: "bg-muted-foreground/60" },
};

// 校验过但存在失败:独立于「无请求」展示,避免刚跑完失败校验还显示成从未测过的样子。
const TEST_FAIL_META: { label: string; cls: string; dot: string; pulse?: boolean } = { label: "校验未过", cls: "bg-warning/10 text-warning-foreground ring-1 ring-warning/20", dot: "bg-warning" };

function HealthBadge({ h, name, lastTestOk }: { h?: ProviderHealthItem; name?: string; lastTestOk?: number | null }) {
  if (!h) return null;
  // 无请求但最近一次连通性校验全部通过 → 展示「健康」而非「无请求」。
  const testHealthy = h.status === "idle" && lastTestOk === 1;
  const testFailed = h.status === "idle" && lastTestOk === 0;
  const meta = testHealthy ? HEALTH_META.ok : testFailed ? TEST_FAIL_META : (HEALTH_META[h.status] ?? HEALTH_META.idle);
  const br = h.breaker;
  const display = name || h.provider;
  const stat = "flex items-center justify-between gap-2";
  const k = "text-muted-foreground";
  const v = "mono font-medium";
  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={`查看 ${display} 健康详情`}
          onClick={(e) => e.stopPropagation()}
          className={cn("inline-flex shrink-0 items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium transition-opacity hover:opacity-80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring", meta.cls)}
        >
          <span className={cn("h-1.5 w-1.5 rounded-full", meta.dot, meta.pulse && "animate-pulse")} />
          {meta.label}
        </button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-64">
        <div className="space-y-3">
          <div className="flex items-center justify-between gap-2">
            <span className="mono truncate text-sm font-semibold">{display}</span>
            <span className={cn("inline-flex shrink-0 items-center gap-1 rounded-full px-1.5 py-0.5 text-[0.75rem] font-semibold", meta.cls)}>
              <span className={cn("h-1 w-1 rounded-full", meta.dot, meta.pulse && "animate-pulse")} />
              {meta.label}
            </span>
          </div>
          {h.status === "idle" ? (
            <p className="text-xs text-muted-foreground">
              统计窗口内无请求。
              {lastTestOk != null && (
                lastTestOk === 1
                  ? " 最近一次连通性校验已全部通过,上游可用。"
                  : " 最近一次连通性校验存在失败,建议重新「测试全部」。"
              )}
              {lastTestOk == null && " 尚未执行过连通性校验。"}
            </p>
          ) : (
            <>
              <div className="grid grid-cols-2 gap-x-4 gap-y-1.5 text-xs">
                <div className={stat}><span className={k}>请求数</span><span className={v}>{h.requests.toLocaleString()}</span></div>
                <div className={stat}><span className={k}>成功率</span><span className={v}>{(h.success_rate * 100).toFixed(1)}%</span></div>
                <div className={stat}><span className={k}>平均延迟</span><span className={v}>{Math.round(h.avg_ms)}ms</span></div>
                <div className={stat}><span className={k}>P95</span><span className={v}>{h.p95_ms}ms</span></div>
                <div className={stat}><span className={k}>P99</span><span className={v}>{h.p99_ms}ms</span></div>
                <div className={stat}><span className={k}>不可用/其它</span><span className={v}>{h.fail_unavailable}/{h.fail_other}</span></div>
              </div>
              {br && (br.is_broken || br.fail_count > 0) && (
                <div className={cn("rounded-lg px-2.5 py-2 text-xs", br.is_broken ? "bg-destructive/10 text-destructive" : "bg-muted/60 text-muted-foreground")}>
                  {br.is_broken ? (
                    <>
                      <span className="font-semibold">熔断中</span>
                      <span className="ml-1">· 半开恢复探测约 {Math.max(1, Math.ceil(br.recover_remaining_ms / 1000))}s 后放行</span>
                    </>
                  ) : (
                    <>熔断计数 <span className="mono font-semibold">{br.fail_count}/{br.threshold}</span> · 连续失败达阈值即熔断</>
                  )}
                </div>
              )}
            </>
          )}
          <p className="text-[0.75rem] leading-relaxed text-muted-foreground">统计窗口内该上游 key 的聚合指标;熔断后自动半开探测恢复。</p>
        </div>
      </PopoverContent>
    </Popover>
  );
}

function ModelsPanel() {
  const [providers, setProviders] = useState<ProviderRow[]>([]);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [providerModels, setProviderModels] = useState<Record<string, ProviderModelRow[]>>({});
  const [addDlg, setAddDlg] = useState(false);
  const [editProvider, setEditProvider] = useState<ProviderRow | null>(null);
  const [editModel, setEditModel] = useState<ModelRow | null>(null);
  const [priceTarget, setPriceTarget] = useState<{ p: ProviderRow; m: ProviderModelRow } | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [test, setTest] = useState<Record<number, "loading" | { ok: boolean; msg: string }>>({});
  // 供应商级一键测试结果(卡片行内展示,免逐个模型手测);running = 批量进行中(防重入)。
  const [provTest, setProvTest] = useState<Record<string, { ok: boolean; msg: string; running?: boolean }>>({});
  const testJobs = useRef<Record<string, { cancelled: boolean }>>({});
  const [page, setPage] = useState(1);
  const [pageMeta, setPageMeta] = useState({ total: 0, total_pages: 1 });
  const [providerSearch, setProviderSearch] = useState("");
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [provSelected, setProvSelected] = useState<Set<string>>(new Set());
  const [health, setHealth] = useState<Record<string, ProviderHealthItem>>({});
  // 对外模型映射:组路由(public_name) ↔ 上游模型(model_id),双向透明
  const [routeMap, setRouteMap] = useState<Record<number, { group: string; public_name: string }[]>>({});
  // 手动刷新态:一次拉齐供应商列表 + 健康徽标 + 已展开行的模型清单。
  const [refreshing, setRefreshing] = useState(false);

  const loadRouteMap = async () => {
    try {
      const g = await api.groups();
      const pairs = await Promise.all(g.data.map(async (grp) => ({ name: grp.name, routes: (await api.routes(grp.id)).data })));
      const m: Record<number, { group: string; public_name: string }[]> = {};
      for (const { name, routes } of pairs) {
        for (const r of routes) (m[r.model_id] ??= []).push({ group: name, public_name: r.public_name });
      }
      setRouteMap(m);
    } catch { /* 静默:映射展示为空不阻断主列表 */ }
  };
  useEffect(() => { loadRouteMap(); }, []);

  const loadProviders = async (p?: number, kw?: string) => {
    const pg = p ?? page;
    const search = (kw ?? providerSearch).trim();
    const r = await api.providers(pg, undefined, search || undefined);
    setProviders(r.data);
    setPageMeta({ total: r.total, total_pages: r.total_pages });
    setPage(pg);
  };
  useEffect(() => { loadProviders(1); }, []);
  // 搜索词变化:防抖后回到第 1 页从服务端搜索(覆盖全部供应商,而非只过滤当前页)。
  const firstSearch = useRef(true);
  useEffect(() => {
    if (firstSearch.current) { firstSearch.current = false; return; }
    const t = setTimeout(() => { loadProviders(1, providerSearch); }, 300);
    return () => clearTimeout(t);
    /* eslint-disable-next-line react-hooks/exhaustive-deps */
  }, [providerSearch]);

  // 供应商健康徽标:30s 轮询;失败不打断主列表
  const loadHealth = async () => {
    try {
      const r = await api.providerHealth();
      setHealth(Object.fromEntries(r.items.map((it) => [it.provider, it])));
    } catch { /* 忽略 */ }
  };
  useEffect(() => {
    loadHealth();
    const t = setInterval(loadHealth, 30000);
    return () => clearInterval(t);
  }, []);

  // 手动刷新:新增/删除供应商后无需切换菜单即可看到最新列表。
  const reloadProviders = async () => {
    setRefreshing(true);
    try {
      await loadProviders();
      await loadHealth();
      await Promise.all([...expanded].map((n) => refreshProviderModels(n).catch(() => {})));
    } catch { /* 错误由各自加载函数就地提示 */ }
    setRefreshing(false);
  };

  const refreshProviderModels = async (name: string) => {
    const models = (await api.providerModels(name)).data;
    setProviderModels((prev) => ({ ...prev, [name]: models }));
  };

  const toggleExpand = async (name: string) => {
    const next = new Set(expanded);
    if (next.has(name)) { next.delete(name); }
    else {
      next.add(name);
      if (!providerModels[name]) {
        const models = (await api.providerModels(name)).data;
        setProviderModels((prev) => ({ ...prev, [name]: models }));
      }
    }
    setExpanded(next);
  };

  const delProvider = (p: ProviderRow) => setConfirm({
    title: `删除上游「${providerDisplayName(p)}」?`,
    desc: `将删除该上游下的 ${p.model_count} 个模型及其所有路由，不可恢复。`,
    action: async () => { await api.deleteProvider(p.name); loadProviders(); loadRouteMap(); },
  });

  // 供应商级多选批量删除:卡片头部复选框勾选,头部"删除所选"一键级联删除。
  const toggleProviderSelect = (name: string, checked: boolean) =>
    setProvSelected((s) => { const n = new Set(s); if (checked) n.add(name); else n.delete(name); return n; });

  const delSelectedProviders = () => {
    const ps = providers.filter((p) => provSelected.has(p.name));
    if (ps.length === 0) return;
    const total = ps.reduce((acc, p) => acc + p.model_count, 0);
    const names = ps.map((p) => providerDisplayName(p)).join("、");
    setConfirm({
      title: `批量删除 ${ps.length} 个上游?`,
      desc: `将删除：${names}，共 ${total} 个模型及其所有组内路由，不可恢复。`,
      action: async () => {
        for (const p of ps) await api.deleteProvider(p.name);
        // 同步清理已勾选的模型行选择,避免残留失效 id。
        const ids = ps.flatMap((p) => (providerModels[p.name] || []).map((m) => m.id));
        setSelected((s) => { const n = new Set(s); ids.forEach((id) => n.delete(id)); return n; });
        setProvSelected(new Set());
        await loadProviders();
        loadRouteMap();
      },
    });
  };

  const delModel = (provider: string, m: { id: number; upstream_model: string }) => setConfirm({
    title: `删除模型「${m.upstream_model}」?`,
    desc: "引用该模型的组内路由会一并删除。",
    action: async () => {
      await api.deleteModel(m.id);
      setSelected((s) => { const n = new Set(s); n.delete(m.id); return n; });
      await loadProviders();
      loadRouteMap();
      if (expanded.has(provider)) await refreshProviderModels(provider);
    },
  });

  const toggleSelect = (id: number, checked: boolean) =>
    setSelected((s) => { const n = new Set(s); if (checked) n.add(id); else n.delete(id); return n; });

  const toggleSelectAll = (name: string, checked: boolean) => {
    const ids = (providerModels[name] || []).map((m) => m.id);
    setSelected((s) => {
      const n = new Set(s);
      ids.forEach((id) => (checked ? n.add(id) : n.delete(id)));
      return n;
    });
  };

  const selectedInProvider = (name: string) =>
    (providerModels[name] || []).filter((m) => selected.has(m.id));

  const delSelected = (name: string, ms: { id: number; upstream_model: string }[]) => {
    const ids = ms.map((m) => m.id);
    setConfirm({
      title: `批量删除 ${ids.length} 个模型?`,
      desc: `将删除：${ms.map((m) => m.upstream_model).join("、")}。引用它们的组内路由会一并删除，若供应商下模型被删空则供应商也会一并删除，不可恢复。`,
      action: async () => {
        await api.deleteModelsBatch(ids);
        setSelected((s) => { const n = new Set(s); ids.forEach((id) => n.delete(id)); return n; });
        await loadProviders();
        loadRouteMap();
        if (expanded.has(name)) await refreshProviderModels(name);
      },
    });
  };

  const runTest = async (id: number) => {
    setTest((t) => ({ ...t, [id]: "loading" }));
    try {
      const r = await api.testModel(id);
      setTest((t) => ({ ...t, [id]: { ok: r.ok, msg: r.ok ? (r.note || `${r.latency_ms}ms · ${r.probe_kind || "chat"}`) : (r.error || "失败") } }));
    } catch (e: any) { setTest((t) => ({ ...t, [id]: { ok: false, msg: e.message } })); }
  };

  // 供应商级批量测试支持全部/仅勾选；取消会停止领取新任务，已发出的请求等待自然结束。
  const runProvTest = async (p: ProviderRow, selectedOnly = false) => {
    if (testJobs.current[p.name] && provTest[p.name]?.running) return;
    const job = { cancelled: false };
    testJobs.current[p.name] = job;
    setProvTest((t) => ({ ...t, [p.name]: { ok: true, msg: "准备中", running: true } }));
    try {
      let models = providerModels[p.name];
      if (!models) {
        models = (await api.providerModels(p.name)).data;
        setProviderModels((prev) => ({ ...prev, [p.name]: models! }));
      }
      const ids = models.filter((m) => !selectedOnly || selected.has(m.id)).map((m) => m.id);
      if (!ids.length) {
        setProvTest((t) => ({ ...t, [p.name]: { ok: false, msg: selectedOnly ? "请先勾选模型" : "该供应商下没有模型" } }));
        return;
      }
      setExpanded((s) => { const n = new Set(s); n.add(p.name); return n; });
      let done = 0, okCount = 0;
      const queue = [...ids];
      const worker = async () => {
        while (!job.cancelled && queue.length) {
          const id = queue.shift()!;
          try {
            const r = await api.testModel(id);
            if (r.ok) okCount++;
            setTest((t) => ({ ...t, [id]: { ok: r.ok, msg: r.ok ? (r.note || `${r.latency_ms}ms · ${r.probe_kind || "chat"}`) : (r.error || "失败") } }));
          } catch (e: any) { setTest((t) => ({ ...t, [id]: { ok: false, msg: e.message } })); }
          done++;
          setProvTest((t) => ({ ...t, [p.name]: { ok: true, msg: `${done}/${ids.length}`, running: true } }));
        }
      };
      await Promise.all(Array.from({ length: Math.min(5, ids.length) }, worker));
      const allPass = !job.cancelled && okCount === ids.length;
      setProvTest((t) => ({ ...t, [p.name]: {
        ok: allPass,
        msg: job.cancelled ? `已取消 · ${okCount}/${done} 已测通过` : `${okCount}/${ids.length} 通过`,
      } }));
      // 持久化整批校验结果:无请求窗口内徽标可据此显示「健康」而非「无请求」。
      if (!job.cancelled) {
        api.providerTestResult(p.name, allPass)
          .then(() => loadProviders(page))
          .catch(() => {});
      }
      loadHealth();
    } catch (e: any) {
      setProvTest((t) => ({ ...t, [p.name]: { ok: false, msg: e.message } }));
    } finally {
      if (testJobs.current[p.name] === job) delete testJobs.current[p.name];
    }
  };

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <CardTitle className="whitespace-nowrap text-base">上游供应商({pageMeta.total})</CardTitle>
            <div className="flex flex-wrap items-center gap-2">
              <Button variant="outline" size="sm" onClick={reloadProviders} disabled={refreshing} title="重新拉取供应商、健康状态与已展开的模型清单">
                <RefreshCw className={cn("h-4 w-4", refreshing && "animate-spin")} />刷新
              </Button>
              {/* 常显:配合卡片头部复选框做供应商级批量删除,未勾选时置灰。 */}
              <Button variant="destructive" size="sm" disabled={provSelected.size === 0} onClick={delSelectedProviders}>
                <Trash2 className="h-4 w-4" />删除所选({provSelected.size})
              </Button>
              <Button size="sm" onClick={() => setAddDlg(true)}><Plus className="h-4 w-4" />添加上游</Button>
            </div>
          </div>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="relative">
            <Search className="absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
            <input value={providerSearch} onChange={(e) => setProviderSearch(e.target.value)} placeholder="搜索供应商名称或地址..." className="h-8 w-full rounded-lg border border-input bg-card pl-7 pr-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring" />
          </div>
          {providers.length === 0 && (
            <p className="text-sm text-muted-foreground">
              {providerSearch.trim() ? `没有匹配「${providerSearch.trim()}」的上游` : "暂无上游供应商，点击「添加上游」开始"}
            </p>
          )}
          {providers.map((p) => (
            <div key={p.name} className="rounded-lg border">
              {/* Provider 头部 */}
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 cursor-pointer hover:bg-muted/50" onClick={() => toggleExpand(p.name)}>
                <div className="flex min-w-0 items-center gap-3">
                  <input type="checkbox" className="h-4 w-4 shrink-0 rounded border-input"
                    title="勾选该上游(配合顶部删除所选批量删除)"
                    aria-label={`选择上游: ${providerDisplayName(p)}`}
                    checked={provSelected.has(p.name)}
                    onClick={(e) => e.stopPropagation()}
                    onChange={(e) => toggleProviderSelect(p.name, e.target.checked)} />
                  <Zap className="h-4 w-4 text-primary" />
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 text-sm font-medium">
                      {providerDisplayName(p)}
                      <HealthBadge h={health[p.name]} name={providerDisplayName(p)} lastTestOk={p.last_test_ok ?? null} />
                    </div>
                    <div className="break-all text-xs text-muted-foreground">{p.base_url}</div>
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {/* 元信息组 + 操作组:三个操作(测试/编辑/删除)连续排列,不隔断 */}
                  <Badge variant="muted">{p.kind}</Badge>
                  <span className="text-xs text-muted-foreground">{p.model_count} 个模型</span>
                  {(() => {
                    const st = provTest[p.name];
                    if (st?.running) return (
                      <span className="inline-flex h-7 items-center gap-1.5 rounded-md border border-input bg-card px-2.5 text-xs tabular-nums text-muted-foreground" data-testid="provider-test-result">
                        <RefreshCw className="h-3 w-3 animate-spin" />{st.msg}
                      </span>
                    );
                    if (st) {
                      const m = st.msg.match(/(\d+)\s*\/\s*(\d+)/);
                      const passed = m ? +m[1] : null, total = m ? +m[2] : null;
                      const tone = st.ok ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-600"
                        : total != null && passed! > 0 ? "border-amber-500/30 bg-amber-500/10 text-amber-600"
                        : "border-destructive/30 bg-destructive/10 text-destructive";
                      return (
                        <span className={cn("inline-flex h-7 items-center gap-1 rounded-md border px-2.5 text-xs font-medium tabular-nums", tone)}
                          title={st.ok ? `全部通过: ${st.msg}` : `部分/全部失败: ${st.msg}`} data-testid="provider-test-result">
                          {st.ok ? <Check className="h-3 w-3" /> : <AlertTriangle className="h-3 w-3" />}
                          {passed != null ? `${passed}/${total}` : (st.ok ? "通过" : "失败")}
                        </span>
                      );
                    }
                    return null;
                  })()}
                  {selectedInProvider(p.name).length > 0 && !provTest[p.name]?.running && (
                    <Button variant="outline" size="sm" className="h-7 gap-1.5 px-2.5"
                      title="仅测试该供应商下已勾选的模型"
                      onClick={(e) => { e.stopPropagation(); runProvTest(p, true); }}>
                      <Activity className="h-3.5 w-3.5" />测试所勾选({selectedInProvider(p.name).length})
                    </Button>
                  )}
                  <Button variant="outline" size="sm" className="h-7 gap-1.5 px-2.5"
                    title={provTest[p.name]?.running ? "停止领取新的测试任务；已发出的请求会自然结束" : "批量测试该供应商下全部模型(结果逐行显示)"}
                    onClick={(e) => {
                      e.stopPropagation();
                      if (provTest[p.name]?.running) {
                        const job = testJobs.current[p.name];
                        if (job) job.cancelled = true;
                      } else runProvTest(p);
                    }}>
                    {provTest[p.name]?.running ? <X className="h-3.5 w-3.5" /> : <Activity className="h-3.5 w-3.5" />}
                    {provTest[p.name]?.running ? "取消测试" : "测试全部"}
                  </Button>
                  <button className="text-xs text-primary hover:underline" onClick={(e) => { e.stopPropagation(); setEditProvider(p); }}>编辑</button>
                  <button className="text-xs text-destructive hover:underline" onClick={(e) => { e.stopPropagation(); delProvider(p); }}>删除</button>
                </div>
              </div>
              {/* 展开的模型列表 */}
              {expanded.has(p.name) && (
                <div className="border-t">
                  {providerModels[p.name]?.length === 0 && (
                    <p className="px-4 py-2 text-xs text-muted-foreground">该供应商下暂无模型</p>
                  )}
                  {(providerModels[p.name]?.length ?? 0) > 0 && (
                    <div className="flex items-center justify-between px-4 py-2 bg-muted/30">
                      <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                        <input type="checkbox" className="h-4 w-4 rounded border-input"
                          checked={selectedInProvider(p.name).length === (providerModels[p.name]?.length ?? 0)}
                          onChange={(e) => toggleSelectAll(p.name, e.target.checked)} />
                        全选
                      </label>
                      {/* 常显:让"可多选批量删除"一眼可见,未勾选时置灰。 */}
                      <Button variant="destructive" size="sm" className="h-7 text-xs" disabled={selectedInProvider(p.name).length === 0}
                        onClick={() => delSelected(p.name, selectedInProvider(p.name))}>
                        <Trash2 className="h-3 w-3" />删除所选({selectedInProvider(p.name).length})
                      </Button>
                    </div>
                  )}
                  {providerModels[p.name]?.map((m) => (
                    <div key={m.id} className="flex items-center justify-between px-4 py-2 border-t first:border-t-0">
                      <div className="flex items-center gap-3">
                        <input type="checkbox" className="h-4 w-4 rounded border-input"
                          checked={selected.has(m.id)} onChange={(e) => toggleSelect(m.id, e.target.checked)} />
                        <Boxes className="h-3.5 w-3.5 text-muted-foreground" />
                        <span className="text-sm">{m.label || m.upstream_model}</span>
                        {m.label && <span className="text-xs text-muted-foreground">{m.upstream_model}</span>}
                        {m.input_price != null && m.output_price != null ? (
                          <span className="font-mono text-xs text-muted-foreground" title="每 1M tokens 输入/输出单价">${m.input_price.toFixed(2)} / ${m.output_price.toFixed(2)}</span>
                        ) : (
                          <Badge variant="muted" className="border-amber-500/30 bg-amber-500/15 text-amber-600" title="未定价模型默认被拒绝转发;请点击右侧 $ 设置输入/输出单价。仅显式 allow_unpriced_models=true 时才允许零成本统计转发">未定价</Badge>
                        )}
                        {/* 对外映射:该上游模型被哪些「组/对外模型名」引用 */}
                        <span className="hidden items-center gap-1 xl:flex" title="对外模型映射:模型组/对外模型名">
                          {(routeMap[m.id] ?? []).slice(0, 2).map((x, i) => (
                            <Badge key={i} variant="muted" className="text-[0.75rem] font-normal">{x.group}/{x.public_name}</Badge>
                          ))}
                          {(routeMap[m.id] ?? []).length > 2 && (
                            <span className="text-[0.75rem] text-muted-foreground" title={(routeMap[m.id] ?? []).map((x) => `${x.group}/${x.public_name}`).join("\n")}>
                              +{(routeMap[m.id] ?? []).length - 2}
                            </span>
                          )}
                          {(routeMap[m.id] ?? []).length === 0 && <span className="text-[0.75rem] text-muted-foreground/70">未加入路由</span>}
                        </span>
                      </div>
                      <div className="flex items-center gap-2">
                        {(() => {
                          const r = test[m.id];
                          if (r === "loading") return <span className="text-xs text-muted-foreground">校验中…</span>;
                          if (r) return <span className={cn("text-xs", r.ok ? "text-success" : "text-destructive")} title={r.msg}>{r.ok ? `✓ ${r.msg}` : `✗ ${r.msg}`}</span>;
                          return null;
                        })()}
                        <Button variant="ghost" size="sm" className="h-7 px-2" title="测试连通性" onClick={() => runTest(m.id)}><Activity className="h-3 w-3" /></Button>
                        <Button variant="ghost" size="sm" className="h-7 px-2" title="模型定价" onClick={() => setPriceTarget({ p, m })}><DollarSign className="h-3 w-3" /></Button>
                        <Button variant="ghost" size="sm" className="h-7 px-2" title="编辑模型" onClick={() => setEditModel({ id: m.id, label: m.label, kind: p.kind, base_url: p.base_url, upstream_model: m.upstream_model, provider: p.name, input_price: m.input_price, output_price: m.output_price, context_length: m.context_length, tags: m.tags, description: m.description })}><Pencil className="h-3 w-3" /></Button>
                        <Button variant="ghost" size="sm" className="h-7 px-2 text-destructive" title="删除模型" onClick={() => delModel(p.name, m)}><Trash2 className="h-3 w-3" /></Button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          ))}
          {pageMeta.total_pages > 1 && (
            <div className="flex items-center justify-center gap-2 pt-3">
              <Button variant="outline" size="sm" disabled={page <= 1} onClick={() => loadProviders(page - 1)}>上一页</Button>
              <span className="text-xs text-muted-foreground">{page}/{pageMeta.total_pages}</span>
              <Button variant="outline" size="sm" disabled={page >= pageMeta.total_pages} onClick={() => loadProviders(page + 1)}>下一页</Button>
            </div>
          )}
        </CardContent>
      </Card>
      <AddProviderDialog open={addDlg} onClose={() => setAddDlg(false)} onSaved={loadProviders} />
      {editProvider && <EditProviderDialog provider={editProvider}
        onClose={() => setEditProvider(null)}
        onChanged={loadProviders}
        onSaved={() => {
          const name = editProvider.name;
          setEditProvider(null);
          loadProviders();
          // 关闭时同步展开行内的模型清单,否则外层仍显示添加前的模型数。
          if (expanded.has(name)) refreshProviderModels(name);
        }} />}
      {editModel && <EditModelDialog model={editModel} onClose={() => setEditModel(null)} onSaved={() => {
        // 保存成功后必须同步刷新展开中的模型列表,否则界面停留在旧数据,看起来像"修改不生效"。
        const prov = editModel.provider;
        setEditModel(null);
        loadProviders();
        if (prov && expanded.has(prov)) refreshProviderModels(prov);
      }} />}
      {priceTarget && <PricingDialog provider={priceTarget.p} model={priceTarget.m} onClose={() => setPriceTarget(null)} onSaved={() => { setPriceTarget(null); if (expanded.has(priceTarget.p.name)) refreshProviderModels(priceTarget.p.name); }} />}
      <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
    </div>
  );
}

// ---- 模型挑选列表(添加上游/编辑上游共用):筛选 + 全选 + 已存在标记 ----
function ModelPickList({ models, selected, setSelected, existing }: {
  models: string[];
  selected: Set<string>;
  setSelected: React.Dispatch<React.SetStateAction<Set<string>>>;
  existing?: Set<string>;
}) {
  const [filter, setFilter] = useState("");
  const shown = models.filter((m) => m.toLowerCase().includes(filter.trim().toLowerCase()));
  const toggle = (m: string) => setSelected((prev) => { const n = new Set(prev); if (n.has(m)) n.delete(m); else n.add(m); return n; });
  const toggleAll = () => {
    const allSel = shown.length > 0 && shown.every((m) => selected.has(m));
    setSelected((prev) => { const n = new Set(prev); for (const m of shown) { if (allSel) n.delete(m); else n.add(m); } return n; });
  };
  return (
    <div className="rounded-lg border bg-card">
      <div className="flex items-center justify-between gap-2 border-b px-3 py-2">
        <span className="shrink-0 text-sm font-medium">勾选模型 ({selected.size}/{models.length})</span>
        <Input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="筛选模型名…" className="h-7 flex-1 text-xs" />
        <button className="shrink-0 text-xs text-primary hover:underline" onClick={toggleAll}>{shown.length > 0 && shown.every((m) => selected.has(m)) ? "取消全选" : "全选"}</button>
      </div>
      <div className="max-h-72 overflow-y-auto">
        {shown.map((m) => (
          <label key={m} className="flex cursor-pointer items-center gap-2 px-3 py-1.5 text-sm hover:bg-accent">
            <input type="checkbox" checked={selected.has(m)} onChange={() => toggle(m)} className="h-4 w-4 rounded border-input" />
            <span className="flex-1">{m}</span>
            {existing?.has(m) && <span className="shrink-0 text-[0.75rem] text-muted-foreground">已存在</span>}
            {selected.has(m) && <Check className="h-4 w-4 text-primary" />}
          </label>
        ))}
        {shown.length === 0 && <p className="px-3 py-2 text-xs text-muted-foreground">无匹配模型</p>}
      </div>
    </div>
  );
}

// ---- 编辑供应商对话框 ----
function EditProviderDialog({ provider, onClose, onSaved, onChanged }: { provider: ProviderRow; onClose: () => void; onSaved: () => void; onChanged?: () => void }) {
  const [dn, setDn] = useState(provider.display_name || "");
  const [baseUrl, setBaseUrl] = useState(provider.base_url);
  const [apiKey, setApiKey] = useState("");
  const [headers, setHeaders] = useState("");
  const [maxConcurrency, setMaxConcurrency] = useState(provider.max_concurrency == null ? "" : String(provider.max_concurrency));
  const [err, setErr] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [fetchedModels, setFetchedModels] = useState<string[]>([]);
  const [existing, setExisting] = useState<Set<string>>(new Set());
  const [pickSelected, setPickSelected] = useState<Set<string>>(new Set());
  const [fetching, setFetching] = useState(false);
  const [adding, setAdding] = useState(false);
  const [pickMsg, setPickMsg] = useState("");

  const submit = async () => {
    setErr("");
    const limit = maxConcurrency.trim() === "" ? null : Number(maxConcurrency);
    if (limit != null && (!Number.isInteger(limit) || limit < 0)) { setErr("并发需为非负整数,留空继承全局,0 = 不限"); return; }
    setSubmitting(true);
    try {
      await api.updateProvider(provider.name, { base_url: baseUrl.trim(), api_key: apiKey.trim() || undefined, display_name: dn.trim(), headers: headers.trim() || undefined, max_concurrency: limit });
      onSaved();
    } catch (e: any) { setErr(e.message); }
    setSubmitting(false);
  };

  // 从上游拉取最新模型列表;key 留空时后端自动回退用该供应商存储的密钥。
  const doFetchModels = async () => {
    setFetching(true); setPickMsg(""); setPickSelected(new Set());
    try {
      const r = await api.fetchModelList({ kind: provider.kind, base_url: baseUrl.trim(), api_key: apiKey.trim() || undefined, provider: provider.name });
      if (r.ok && r.models) {
        setFetchedModels(r.models);
        const cur = await api.providerModels(provider.name);
        setExisting(new Set(cur.data.map((m) => m.upstream_model)));
      } else { setPickMsg(r.error || "获取失败"); setFetchedModels([]); }
    } catch (e: any) { setPickMsg(e.message); setFetchedModels([]); }
    setFetching(false);
  };

  // 把勾选的模型增量添加到本供应商(已存在的自动跳过)。
  const addPicked = async () => {
    if (pickSelected.size === 0) return;
    setAdding(true); setPickMsg("");
    try {
      const items = [...pickSelected].map((m) => ({ upstream_model: m, label: m }));
      const r = await api.addModelsToProvider(provider.name, items);
      setPickMsg(`已添加 ${r.added ?? 0} 个,跳过已存在 ${r.skipped ?? 0} 个`);
      setPickSelected(new Set());
      const cur = await api.providerModels(provider.name);
      setExisting(new Set(cur.data.map((m) => m.upstream_model)));
      // 只通知外层刷新列表,不关闭弹窗——才能连续多轮「获取→勾选→添加」。
      onChanged?.();
    } catch (e: any) { setPickMsg(e.message); }
    setAdding(false);
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="pb-0">
        <DialogHeader><DialogTitle>编辑供应商</DialogTitle><DialogDescription>{provider.name}</DialogDescription></DialogHeader>
        <div className="space-y-3">
          <div><label className="mb-1 block text-xs text-muted-foreground">名称 (留空按域名显示)</label>
            <Input value={dn} onChange={(e) => setDn(e.target.value)} placeholder="如: 生产网关 / fit2cloud 主力" /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">Base URL</label>
            <Input value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">API Key</label>
            <Input type="password" value={apiKey} onChange={(e) => setApiKey(e.target.value)} placeholder="留空保持原密钥" /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">自定义请求头 (JSON 对象,随上游请求附带)</label>
            <Input value={headers} onChange={(e) => setHeaders(e.target.value)} placeholder='留空保持不变;{} = 清除;如 {"x-opencode-session":"..."}' /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">供应商并发上限</label>
            <Input type="number" min="0" step="1" value={maxConcurrency} onChange={(e) => setMaxConcurrency(e.target.value)} placeholder="留空继承全局,0 = 不限" /></div>
          {/* 上游模型清单:顺序上放在「保存」之前——先填连接参数,再拉取/挑选模型,最后统一提交。
              注意本区为即时操作(拉取与添加走独立接口),不随下方保存按钮提交。 */}
          <div className="border-t pt-3">
            <div className="mb-2 flex items-start justify-between gap-2">
              <div>
                <span className="text-sm font-medium">上游模型</span>
                <p className="mt-0.5 text-[0.8rem] text-muted-foreground">拉取与添加即时生效,不随下方保存提交。</p>
              </div>
              <Button type="button" variant="outline" size="sm" onClick={doFetchModels} disabled={fetching || !baseUrl.trim()} className="shrink-0">
                <Search className="h-3.5 w-3.5 mr-1" />{fetching ? "获取中..." : fetchedModels.length > 0 ? "重新获取" : "获取模型列表"}
              </Button>
            </div>
            {fetchedModels.length > 0 && (
              <>
                <ModelPickList models={fetchedModels} selected={pickSelected} setSelected={setPickSelected} existing={existing} />
                <div className="mt-2 flex items-center justify-between gap-2">
                  <span className="text-xs text-muted-foreground">{pickMsg || "已存在的模型会自动跳过"}</span>
                  <Button size="sm" onClick={addPicked} disabled={adding || pickSelected.size === 0}>
                    <Plus className="h-3.5 w-3.5 mr-1" />{adding ? "添加中..." : `添加所选 (${pickSelected.size})`}
                  </Button>
                </div>
              </>
            )}
            {pickMsg && fetchedModels.length === 0 && <p className="text-xs text-destructive">{pickMsg}</p>}
          </div>
        </div>
        {/* 底部操作区:吸底常驻(负边距抵消 DialogContent 的 p-6),模型列表再长也看得到「保存」。 */}
        <div className="sticky bottom-0 -mx-6 flex shrink-0 items-center justify-end gap-2 border-t border-border bg-card px-6 py-3.5">
          {err && <p className="mr-auto text-sm text-destructive">{err}</p>}
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={submitting}>{submitting ? "保存中..." : "保存"}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

// ---- 添加上游对话框 ----
function AddProviderDialog({ open, onClose, onSaved }: { open: boolean; onClose: () => void; onSaved: () => void }) {
  const [kind, setKind] = useState("openai");
  const [provName, setProvName] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [headers, setHeaders] = useState("");
  const [maxConcurrency, setMaxConcurrency] = useState("");
  const [fetchedModels, setFetchedModels] = useState<string[]>([]);
  const [selectedModels, setSelectedModels] = useState<Set<string>>(new Set());
  const [fetching, setFetching] = useState(false);
  const [err, setErr] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [inputPrice, setInputPrice] = useState("");
  const [outputPrice, setOutputPrice] = useState("");
  const [tpl, setTpl] = useState("custom");

  // 每次打开都重置为全新状态,避免上一次的填写与探测结果残留。
  useEffect(() => {
    if (!open) return;
    setProvName(""); setKind("openai"); setTpl("custom"); setBaseUrl(""); setApiKey(""); setHeaders(""); setMaxConcurrency("");
    setFetchedModels([]); setSelectedModels(new Set()); setErr(""); setInputPrice(""); setOutputPrice("");
  }, [open]);

  // 预置模板:国产主流厂商 + Coding Plan 套餐端点 + 国际/聚合 + 本地。选中即自动填 kind/base_url。
  const TEMPLATE_GROUPS: { group: string; items: { key: string; label: string; kind: string; base_url: string; note?: string }[] }[] = [
    {
      group: "国产 API",
      items: [
        { key: "deepseek", label: "DeepSeek", kind: "openai", base_url: "https://api.deepseek.com/v1" },
        { key: "qwen", label: "通义千问", kind: "openai", base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1" },
        { key: "zhipu", label: "智谱 GLM", kind: "openai", base_url: "https://open.bigmodel.cn/api/paas/v4" },
        { key: "moonshot", label: "Moonshot Kimi", kind: "openai", base_url: "https://api.moonshot.cn/v1" },
        { key: "minimax", label: "MiniMax", kind: "openai", base_url: "https://api.minimaxi.com/v1" },
        { key: "doubao", label: "豆包·火山方舟", kind: "openai", base_url: "https://ark.cn-beijing.volces.com/api/v3" },
        { key: "qianfan", label: "百度千帆", kind: "openai", base_url: "https://qianfan.baidubce.com/v2" },
        { key: "spark", label: "讯飞星火", kind: "openai", base_url: "https://spark-api-open.xf-yun.com/v1" },
        { key: "hunyuan", label: "腾讯混元", kind: "openai", base_url: "https://api.hunyuan.cloud.tencent.com/v1" },
        { key: "siliconflow", label: "硅基流动", kind: "openai", base_url: "https://api.siliconflow.cn/v1" },
      ],
    },
    {
      group: "Coding Plan 套餐",
      items: [
        { key: "glm-coding-a", label: "GLM Coding", kind: "anthropic", base_url: "https://open.bigmodel.cn/api/anthropic", note: "Anthropic" },
        { key: "glm-coding-o", label: "GLM Coding", kind: "openai", base_url: "https://open.bigmodel.cn/api/coding/paas/v4", note: "OpenAI" },
        { key: "kimi-code-cn", label: "Kimi Code 中国", kind: "anthropic", base_url: "https://api.kimi.com/coding", note: "Anthropic" },
        { key: "kimi-code-gl", label: "Kimi Code 海外", kind: "anthropic", base_url: "https://api.kimi.ai/coding", note: "Anthropic" },
      ],
    },
    {
      group: "国际 / 聚合",
      items: [
        { key: "openai", label: "OpenAI", kind: "openai", base_url: "https://api.openai.com/v1" },
        { key: "anthropic", label: "Anthropic", kind: "anthropic", base_url: "https://api.anthropic.com" },
        { key: "openrouter", label: "OpenRouter", kind: "openai", base_url: "https://openrouter.ai/api/v1" },
        { key: "groq", label: "Groq", kind: "openai", base_url: "https://api.groq.com/openai/v1" },
      ],
    },
    {
      group: "本地 / 私有",
      items: [
        { key: "ollama", label: "Ollama", kind: "openai", base_url: "http://localhost:11434/v1" },
        { key: "lmstudio", label: "LM Studio", kind: "openai", base_url: "http://localhost:1234/v1" },
        { key: "custom", label: "自定义", kind: "openai", base_url: "" },
      ],
    },
  ];
  const ALL_TPL: Record<string, { kind: string; base_url: string }> = Object.fromEntries(
    TEMPLATE_GROUPS.flatMap((g) => g.items.map((i) => [i.key, { kind: i.kind, base_url: i.base_url }])),
  );
  const applyTemplate = (key: string) => {
    setTpl(key);
    const t = ALL_TPL[key];
    if (t) { setKind(t.kind); setBaseUrl(t.base_url); }
  };

  const doFetch = async () => {
    if (!baseUrl.trim()) { setErr("请先填写 Base URL"); return; }
    setFetching(true); setErr(""); setSelectedModels(new Set());
    try {
      const r = await api.fetchModelList({ kind, base_url: baseUrl.trim(), api_key: apiKey.trim() || undefined });
      if (r.ok && r.models) setFetchedModels(r.models);
      else { setErr(r.error || "获取失败"); setFetchedModels([]); }
    } catch (e: any) { setErr(e.message); setFetchedModels([]); }
    setFetching(false);
  };

  const submit = async () => {
    setErr(""); setSubmitting(true);
    try {
      const ip = inputPrice.trim() === "" ? null : Number(inputPrice);
      const op = outputPrice.trim() === "" ? null : Number(outputPrice);
      const limit = maxConcurrency.trim() === "" ? null : Number(maxConcurrency);
      if ((ip != null && (!Number.isFinite(ip) || ip < 0)) || (op != null && (!Number.isFinite(op) || op < 0))) {
        setErr("单价必须是非负数字"); setSubmitting(false); return;
      }
      if (limit != null && (!Number.isInteger(limit) || limit < 0)) {
        setErr("并发需为非负整数,留空继承全局,0 = 不限"); setSubmitting(false); return;
      }
      // 统一走 batch 接口:未勾选模型时 models 为空,只创建供应商(不再写 custom-model 占位条目)。
      const items = [...selectedModels].map((m) => ({ upstream_model: m, label: m, input_price: ip, output_price: op }));
      await api.addModelsBatch({ kind, base_url: baseUrl.trim(), api_key: apiKey.trim() || undefined, display_name: provName.trim() || undefined, headers: headers.trim() || undefined, max_concurrency: limit, models: items });
      onSaved(); onClose();
    } catch (e: any) { setErr(e.message); }
    setSubmitting(false);
  };

  const sel = "h-9 w-full rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring";

  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      {/* 探测结果出现前后保持同一宽度,避免选供应商时弹窗跳变 */}
      <DialogContent className="max-w-2xl pb-0">
        <DialogHeader>
          <DialogTitle>添加上游</DialogTitle>
          <DialogDescription>选择供应商后可探测模型列表并批量添加</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div><label className="mb-1 block text-xs text-muted-foreground">名称 (可选,留空按域名显示)</label>
            <Input placeholder="如: 生产网关 / fit2cloud 主力" value={provName} onChange={(e) => setProvName(e.target.value)} /></div>
          {/* 模板选择:分组芯片网格,点选即自动填协议与 Base URL */}
          <div className="space-y-2.5">
            {TEMPLATE_GROUPS.map((g) => (
              <div key={g.group}>
                <div className="mb-1.5 text-[0.75rem] font-semibold uppercase tracking-wider text-subtle-foreground">{g.group}</div>
                <div className="grid grid-cols-2 gap-1.5 sm:grid-cols-3">
                  {g.items.map((i) => (
                    <button type="button" key={i.key}
                      className={cn("rounded-lg border p-2 text-left transition-colors",
                        tpl === i.key ? "border-primary bg-primary/5 ring-1 ring-primary" : "border-input hover:border-primary/40 hover:bg-muted/50")}
                      onClick={() => applyTemplate(i.key)}>
                      <div className="flex items-center justify-between gap-1">
                        <span className="text-xs font-semibold">{i.label}</span>
                        {i.note && <span className="rounded bg-muted px-1 py-px text-[0.75rem] text-muted-foreground">{i.note}</span>}
                      </div>
                      <div className="mono mt-0.5 truncate text-[0.75rem] text-muted-foreground" title={i.base_url}>
                        {i.base_url ? i.base_url.replace(/^https?:\/\//, "") : "手动填写"}
                      </div>
                    </button>
                  ))}
                </div>
              </div>
            ))}
          </div>
          <div><label className="mb-1 block text-xs text-muted-foreground">上游协议</label>
            <select value={kind} onChange={(e) => setKind(e.target.value)} className={sel}>
              <option value="openai">openai 兼容</option><option value="anthropic">anthropic</option>
            </select>
            <p className="mt-1 text-[0.8rem] text-muted-foreground">这里选择上游协议；客户端入口协议由网关自动互转。</p></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">Base URL (选模板自动填,可改)</label>
            <Input className="font-mono" placeholder="https://api.deepseek.com/v1" value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">供应商并发上限</label>
            <Input type="number" min="0" step="1" value={maxConcurrency} onChange={(e) => setMaxConcurrency(e.target.value)} placeholder="留空继承全局,0 = 不限" />
            <p className="mt-1 text-[0.8rem] text-muted-foreground">限制该供应商全部模型的在途请求总数；留空继承全局默认，0 表示不限。</p></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">API Key (可选)</label>
            <Input type="password" placeholder="sk-..." value={apiKey} onChange={(e) => setApiKey(e.target.value)} /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">自定义请求头 (可选,JSON 对象,随上游请求附带)</label>
            <Input placeholder='如 {"x-opencode-session":"..."}' value={headers} onChange={(e) => setHeaders(e.target.value)} /></div>
          <div className="grid grid-cols-2 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">输入单价 $/1M tokens (可选)</label>
              <Input type="number" min="0" step="0.000001" placeholder="留空用内置默认价表" value={inputPrice} onChange={(e) => setInputPrice(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">输出单价 $/1M tokens (可选)</label>
              <Input type="number" min="0" step="0.000001" placeholder="留空用内置默认价表" value={outputPrice} onChange={(e) => setOutputPrice(e.target.value)} /></div>
          </div>
          <Button type="button" variant="outline" size="sm" onClick={doFetch} disabled={fetching || !baseUrl.trim()} className="w-full">
            <Search className="h-4 w-4 mr-1" />{fetching ? "探测中..." : "探测模型列表"}
          </Button>
          {fetchedModels.length > 0 && <ModelPickList models={fetchedModels} selected={selectedModels} setSelected={setSelectedModels} />}
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        {/* 底部操作区吸底:模板网格 + 模型列表很长时也始终可见。 */}
        <div className="sticky bottom-0 -mx-6 flex shrink-0 items-center justify-end gap-2 border-t border-border bg-card px-6 py-3.5">
          <span className="mr-auto text-[0.8rem] text-muted-foreground">
            {!baseUrl.trim()
              ? "请先填写 Base URL（或点上方厂商模板自动填入）"
              : selectedModels.size > 0
                ? `将创建供应商并添加 ${selectedModels.size} 个模型`
                : "未勾选模型时仅创建供应商，模型可稍后在「编辑」里补充"}
          </span>
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={submitting || !baseUrl.trim()}>
            {submitting ? "提交中..." : selectedModels.size > 0 ? `创建并添加 ${selectedModels.size} 个模型` : "仅创建供应商"}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

// ---- 编辑单个模型对话框 ----
function EditModelDialog({ model, onClose, onSaved }: { model: ModelRow; onClose: () => void; onSaved: () => void }) {
  const [label, setLabel] = useState(model.label ?? "");
  const [upstream, setUpstream] = useState(model.upstream_model);
  const [ctxLen, setCtxLen] = useState(model.context_length != null ? String(model.context_length) : "");
  const [tags, setTags] = useState(model.tags ?? "");
  const [desc, setDesc] = useState(model.description ?? "");
  const [err, setErr] = useState("");
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<{ ok: boolean; msg: string } | null>(null);

  const submit = async () => {
    setErr("");
    const t = ctxLen.trim();
    if (t && (!isFinite(Number(t)) || Number(t) < 0)) { setErr("上下文长度必须是 ≥ 0 的整数"); return; }
    try {
      await api.updateModel(model.id, {
        kind: model.kind || "openai", base_url: model.base_url || "",
        upstream_model: upstream.trim(), label: label.trim() || undefined,
        context_length: t ? Number(t) : null,
        tags: tags.trim().replace(/,+$/, "") || undefined,
        description: desc.trim() || null,
      });
      onSaved();
    } catch (e: any) { setErr(e.message); }
  };

  const doTest = async () => {
    setTesting(true); setTestResult(null);
    try {
      const r = await api.testModel(model.id);
      setTestResult({ ok: r.ok, msg: r.ok ? (r.note || `${r.latency_ms}ms · ${r.probe_kind || "chat"}`) : (r.error || "失败") });
    } catch (e: any) { setTestResult({ ok: false, msg: e.message }); }
    setTesting(false);
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader><DialogTitle>编辑模型</DialogTitle></DialogHeader>
        <div className="space-y-3">
          <div><label className="mb-1 block text-xs text-muted-foreground">上游模型名</label>
            <Input value={upstream} onChange={(e) => setUpstream(e.target.value)} /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">备注(门户模型广场展示名)</label>
            <Input value={label} onChange={(e) => setLabel(e.target.value)} placeholder="留空则不显示备注" /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">模型描述(模型广场卡片展示)</label>
            <Input value={desc} onChange={(e) => setDesc(e.target.value)} maxLength={200} placeholder="一句话介绍模型特点,如:新一代生成式全模态模型,支持文本输入,可实时输入文本…" /></div>
          <div className="grid grid-cols-2 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">上下文长度 (tokens,可选)</label>
              <Input type="number" min="0" step="1" placeholder="如 128000" value={ctxLen} onChange={(e) => setCtxLen(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">标签 (逗号分隔,可选)</label>
              <Input placeholder="如 视觉,推理" value={tags} onChange={(e) => setTags(e.target.value)} /></div>
          </div>
          <p className="text-xs text-muted-foreground">标签与上下文长度展示在门户「模型广场」；标签留空时按模型名自动推断(视觉/推理/向量/语音/对话)。</p>
          <Button variant="outline" size="sm" onClick={doTest} disabled={testing} className="w-full">
            <Activity className="h-4 w-4 mr-1" />{testing ? "测试中..." : "测试连通性"}
          </Button>
          {testResult && <p className={`text-xs ${testResult.ok ? "text-green-600" : "text-destructive"}`}>{testResult.ok ? `连通正常 (${testResult.msg})` : testResult.msg}</p>}
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit}>保存</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

// ---- 模型定价对话框 ----
function PricingDialog({ provider, model, onClose, onSaved }: { provider: ProviderRow; model: ProviderModelRow; onClose: () => void; onSaved: () => void }) {
  const [inputPrice, setInputPrice] = useState(model.input_price != null ? String(model.input_price) : "");
  const [outputPrice, setOutputPrice] = useState(model.output_price != null ? String(model.output_price) : "");
  const [err, setErr] = useState("");
  const [submitting, setSubmitting] = useState(false);

  // 空串=清除定价(null);其余解析为数字,非法返回 "invalid"
  const parsePrice = (s: string): number | null | "invalid" => {
    const t = s.trim();
    if (!t) return null;
    const v = Number(t);
    return isFinite(v) && v >= 0 ? v : "invalid";
  };

  const submit = async () => {
    const i = parsePrice(inputPrice);
    const o = parsePrice(outputPrice);
    if (i === "invalid" || o === "invalid") { setErr("单价必须是 ≥ 0 的数字"); return; }
    setErr(""); setSubmitting(true);
    try {
      await api.updateModel(model.id, {
        kind: provider.kind, base_url: provider.base_url,
        upstream_model: model.upstream_model, label: model.label ?? undefined,
        input_price: i, output_price: o,
      });
      onSaved();
    } catch (e: any) { setErr(e.message); setSubmitting(false); }
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>模型定价</DialogTitle>
          <DialogDescription>为「{model.upstream_model}」设置单价，按每 1M tokens 计费</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">输入单价 ($/1M tokens)</label>
              <div className="relative">
                <span className="absolute left-2.5 top-1/2 -translate-y-1/2 text-sm text-muted-foreground">$</span>
                <Input className="pl-6" type="number" min="0" step="0.01" placeholder="未定价" value={inputPrice} onChange={(e) => setInputPrice(e.target.value)} />
              </div>
            </div>
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">输出单价 ($/1M tokens)</label>
              <div className="relative">
                <span className="absolute left-2.5 top-1/2 -translate-y-1/2 text-sm text-muted-foreground">$</span>
                <Input className="pl-6" type="number" min="0" step="0.01" placeholder="未定价" value={outputPrice} onChange={(e) => setOutputPrice(e.target.value)} />
              </div>
            </div>
          </div>
          <p className="text-xs text-muted-foreground">留空表示清除定价；未手动定价的模型按内置默认价表计费（仅对已知模型生效）。</p>
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={submitting}>{submitting ? "保存中..." : "保存"}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function GroupsPanel() {
  const [groups, setGroups] = useState<GroupRow[]>([]);
  const [models, setModels] = useState<ModelRow[]>([]);
  const [provMap, setProvMap] = useState<Record<string, string>>({});
  const [sel, setSel] = useState<number | null>(null);
  const [routes, setRoutes] = useState<RouteRow[]>([]);
  const [timeRules, setTimeRules] = useState<TimeRuleRow[]>([]);
  const [gq, setGq] = useState("");
  const [groupOpen, setGroupOpen] = useState(false);
  const [renameDlg, setRenameDlg] = useState<GroupRow | null>(null);
  const [routeDlg, setRouteDlg] = useState<{ edit: RouteRow | null } | null>(null);
  const [timeRuleDlg, setTimeRuleDlg] = useState<{ edit: TimeRuleRow | null } | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [checked, setChecked] = useState<Set<number>>(new Set());
  const [importOpen, setImportOpen] = useState(false);
  const [batchDlg, setBatchDlg] = useState<"multiplier" | "weight" | null>(null);
  // 路由表客户端分页(勾选跨页保留)
  const [routePage, setRoutePage] = useState(1);
  const routePageSize = 20;
  // 手动刷新态:左列表(组+模型+当前组路由)与右侧路由区各自转圈。
  const [refreshing, setRefreshing] = useState(false);
  const [routeBusy, setRouteBusy] = useState(false);

  // sel 的最新值快照:刷新/切组并发时用它判断响应是否已过期(渲染期同步,先于 effect)。
  const selRef = useRef<number | null>(null);
  selRef.current = sel;

  const loadGroups = async () => {
    const [g, m] = await Promise.all([api.groups(), api.models()]);
    setGroups(g.data); setModels(m.data);
    // 用函数式更新避免闭包捕获旧 sel:当前无选中(或选中已被删除)时自动落到首个组。
    setSel((cur) => (cur == null && g.data.length ? g.data[0].id : cur));
  };
  // 慢响应兜底:请求回来时若用户已切到别的组,丢弃结果,避免标题与路由表错配。
  const loadRoutes = async (gid: number) => {
    const data = (await api.routes(gid)).data;
    if (selRef.current === gid) setRoutes(data);
  };
  const loadTimeRules = async (gid: number) => {
    const data = (await api.timeRules(gid)).data;
    if (selRef.current === gid) setTimeRules(data);
  };
  useEffect(() => { loadGroups(); api.providers(1, 200).then((r) => setProvMap(Object.fromEntries(r.data.map((p) => [p.name, providerDisplayName(p)])))).catch(() => { /* 静默 */ }); }, []);
  useEffect(() => { if (sel != null) { loadRoutes(sel); loadTimeRules(sel); } setChecked(new Set()); setRoutePage(1); }, [sel]);

  // 手动刷新:模型组清单 + 模型清单 + 当前组路由/时段一次拉齐,不必切换菜单。
  const reloadAll = async () => {
    setRefreshing(true);
    try {
      await loadGroups();
      // loadGroups 可能刚把 sel 落到首个组(闭包里的 sel 还是 null),取渲染后的最新值。
      const gid = selRef.current;
      if (gid != null) await Promise.all([loadRoutes(gid), loadTimeRules(gid)]);
    } finally { setRefreshing(false); }
  };
  // 仅刷新右侧当前组的路由与时段规则。
  const reloadRoutes = async () => {
    const gid = selRef.current;
    if (gid == null) return;
    setRouteBusy(true);
    try { await Promise.all([loadRoutes(gid), loadTimeRules(gid)]); } finally { setRouteBusy(false); }
  };

  const createGroup = async (name: string, maxConcurrency: number) => { const r = await api.addGroup(name, maxConcurrency); await loadGroups(); setSel(r.id); };
  const setActive = async (g: GroupRow) => { if (!g.is_active) { await api.activateGroup(g.id); loadGroups(); } };
  const delGroup = (g: GroupRow) => setConfirm({
    title: `删除模型组「${g.name}」?`,
    desc: "组内路由与时段规则会一并删除;绑定该组的用户将被解绑(group_id 置空),需重新绑定模型组后才能调用。",
    action: async () => { await api.deleteGroup(g.id); if (sel === g.id) setSel(null); await loadGroups(); },
  });
  const delRoute = (id: number) => setConfirm({
    title: "删除该路由?",
    action: async () => { await api.deleteRoute(id); if (sel != null) loadRoutes(sel); },
  });
  const downloadJson = (data: unknown, filename: string) => {
    const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url; a.download = filename; a.click();
    URL.revokeObjectURL(url);
  };
  const exportAll = async () =>
    downloadJson(await api.groupsExport(), `relay-groups-${new Date().toISOString().slice(0, 10)}.json`);
  const exportGroup = async (gid: number) => {
    const g = groups.find((x) => x.id === gid);
    downloadJson(await api.groupExport(gid), `relay-group-${g?.name ?? gid}.json`);
  };
  const toggleChecked = (id: number) => setChecked((prev) => {
    const next = new Set(prev);
    if (next.has(id)) next.delete(id); else next.add(id);
    return next;
  });
  const delRoutesBatch = () => {
    const ids = [...checked];
    if (!ids.length) return;
    setConfirm({
      title: `删除选中的 ${ids.length} 条路由?`,
      desc: "删除后用户请求这些对外模型名将无法路由。",
      action: async () => { await api.batchDeleteRoutes(ids); setChecked(new Set()); if (sel != null) loadRoutes(sel); },
    });
  };
  const applyBatch = async (field: "multiplier" | "weight", val: number) => {
    await api.batchUpdateRoutes([...checked], field === "multiplier" ? { multiplier: val } : { weight: val });
    setChecked(new Set());
    if (sel != null) loadRoutes(sel);
  };
  const setStrategy = async (gid: number, strategy: string) => {
    await api.setGroupStrategy(gid, strategy);
    await loadGroups();
  };
  const delTimeRule = (id: number) => setConfirm({
    title: "删除该时段规则?",
    desc: "删除后该时段不再生效(回到默认倍率与权重)。",
    action: async () => { if (sel != null) { await api.deleteTimeRule(sel, id); loadTimeRules(sel); } },
  });
  const STRATEGY_LABEL: Record<string, string> = {
    weighted_random: "加权随机（默认）",
    weighted_round_robin: "加权轮询",
    auto: "智能自适应",
  };
  // 各负载策略的语义与配置指引(选中即提示,降低误配成本)。
  const STRATEGY_HINT: Record<string, string> = {
    auto: "自动挑「稳、快、省」的上游:近期失败/限流少的优先,再看响应快慢与单价;同一模型挂多家明显不同的上游时才划算,只有一路时等同于随机。",
    weighted_random: "默认策略。按「权重」随机分流,权重越大分到的请求越多;失败自动换下一个(failover)。适合要精确控制流量比例(如 70/30)的场景。",
    weighted_round_robin: "按「权重」轮流分流,分配严格按比例、无随机抖动。权重全填 1 就是简单轮询。",
  };
  // 路由决策链:让「优先级 → 策略 → 时段」三个层次一眼看清。
  const ROUTE_ORDER_HINT = "路由顺序:① 优先级分档(数值越大越优先,高档全部失败才降档)→ ② 档内按当前负载策略分流 → ③ 命中高峰/低谷时段时,按时段规则临时覆盖权重与计费倍率。";
  const curGroup = groups.find((g) => g.id === sel);
  const curStrategy = curGroup?.strategy ?? "weighted_random";
  const filteredGroups = groups.filter((g) => !gq.trim() || g.name.includes(gq.trim()));
  // 路由分页切片(始终按 优先级降序 → 权重降序 排列,便于查看故障转移链)
  const routeTotal = routes.length;
  const routeTotalPages = Math.max(1, Math.ceil(routeTotal / routePageSize));
  const curRoutePage = Math.min(routePage, routeTotalPages);
  const sortedRoutes = [...routes].sort((a, b) => b.priority - a.priority || b.weight - a.weight || a.id - b.id);
  const pageRows = sortedRoutes.slice((curRoutePage - 1) * routePageSize, curRoutePage * routePageSize);

  return (
    <div className="grid h-full min-h-0 gap-5 md:grid-cols-[260px_1fr]">
      <Card className="flex h-full min-h-0 min-w-0 flex-col">
        <CardHeader>
          <div className="flex items-center justify-between gap-2">
            <CardTitle className="text-base">模型组</CardTitle>
            <div className="flex items-center gap-0.5">
              <button className="rounded-md p-1.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-40" title="刷新模型组与模型清单(含当前组路由)" aria-label="刷新模型组" onClick={reloadAll} disabled={refreshing}>
                <RefreshCw className={cn("h-4 w-4", refreshing && "animate-spin")} />
              </button>
              <button className="rounded-md p-1.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground" title="导出全部模型组(JSON)" onClick={exportAll}><Download className="h-4 w-4" /></button>
              <button className="rounded-md p-1.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground" title="导入模型组(JSON)" onClick={() => setImportOpen(true)}><Upload className="h-4 w-4" /></button>
            </div>
          </div>
        </CardHeader>
        <CardContent className="min-h-0 flex-1 space-y-3 overflow-auto">
          <div className="flex gap-2">
            <Input placeholder="搜索模型组" value={gq} onChange={(e) => setGq(e.target.value)} />
            <Button size="icon" onClick={() => setGroupOpen(true)}><Plus className="h-4 w-4" /></Button>
          </div>
          <div className="space-y-1">
            {filteredGroups.map((g) => (
              <div key={g.id} className={cn("group flex items-center justify-between gap-2 rounded-lg px-3 py-2 text-sm cursor-pointer",
                sel === g.id ? "bg-accent font-medium" : "hover:bg-accent")} onClick={() => setSel(g.id)}>
                <span className="flex min-w-0 items-center gap-1.5">
                  <span className="truncate">{g.name}</span>
                  {g.is_active && <Badge variant="success" className="shrink-0 text-[0.75rem]">默认</Badge>}
                </span>
                <span className="flex shrink-0 items-center gap-1">
                  <button title={g.is_active ? "当前默认组" : "设为默认(新用户注册自动绑定)"} aria-label={`${g.is_active ? "当前默认组" : "设为默认"}: ${g.name}`}
                    className={cn("transition-colors", g.is_active ? "text-amber-500" : "text-muted-foreground hover:text-amber-500")}
                    onClick={(e) => { e.stopPropagation(); setActive(g); }}>
                    <Star className={cn("h-3.5 w-3.5", g.is_active && "fill-current")} />
                  </button>
                  <button title="重命名模型组" aria-label={`重命名模型组: ${g.name}`} className="text-muted-foreground hover:text-foreground"
                    onClick={(e) => { e.stopPropagation(); setRenameDlg(g); }}><Pencil className="h-3.5 w-3.5" /></button>
                  <button title="删除模型组" aria-label={`删除模型组: ${g.name}`} className="text-muted-foreground hover:text-destructive" onClick={(e) => { e.stopPropagation(); delGroup(g); }}><Trash2 className="h-3.5 w-3.5" /></button>
                </span>
              </div>
            ))}
            {filteredGroups.length === 0 && <p className="px-1 text-sm text-muted-foreground">{groups.length === 0 ? "还没有模型组" : "无匹配"}</p>}
          </div>
        </CardContent>
      </Card>

      <Card className="flex h-full min-h-0 min-w-0 flex-col">
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
            <CardTitle className="text-base">组内路由 {sel != null && `· ${groups.find((g) => g.id === sel)?.name ?? ""}`}</CardTitle>
            <div className="flex flex-wrap items-center gap-2">
              {sel != null && (
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-xs text-muted-foreground" title="模型组总并发,0 = 不限;点击重命名/编辑可修改">组并发 {curGroup?.max_concurrency || "不限"}</span>
                  <span className="text-xs text-muted-foreground">负载策略</span>
                  <select value={curStrategy} onChange={(e) => setStrategy(sel, e.target.value)} className="h-8 rounded-lg border border-input bg-card px-2 text-xs focus:outline-none focus:ring-2 focus:ring-ring">
                    <option value="weighted_random">加权随机</option>
                    <option value="weighted_round_robin">加权轮询</option>
                    <option value="auto">智能自适应</option>
                  </select>
                </div>
              )}
              {sel != null && (
                <>
                  <Button size="sm" variant="outline" title="重新拉取本组路由与时段规则" onClick={reloadRoutes} disabled={routeBusy}>
                    <RefreshCw className={cn("h-4 w-4", routeBusy && "animate-spin")} />
                  </Button>
                  <Button size="sm" variant="outline" title="导出该组(JSON)" onClick={() => exportGroup(sel)}><Download className="h-4 w-4" /></Button>
                  <Button size="sm" onClick={() => setRouteDlg({ edit: null })}><Plus className="h-4 w-4" />添加路由</Button>
                </>
              )}
            </div>
          </div>
          {sel != null && STRATEGY_HINT[curStrategy] && (
            <p className="mt-1.5 text-[0.8rem] leading-relaxed text-muted-foreground" title="负载策略说明">
              <span className="font-medium text-foreground/80">{STRATEGY_LABEL[curStrategy]}:</span>{STRATEGY_HINT[curStrategy]}
            </p>
          )}
          {sel != null && (
            <p className="mt-1 text-[0.8rem] leading-relaxed text-muted-foreground/80" title="路由决策链">
              {ROUTE_ORDER_HINT}
            </p>
          )}
        </CardHeader>
        <CardContent className="min-h-0 flex-1 overflow-auto">
          {sel == null ? <p className="text-sm text-muted-foreground">先选择左侧一个模型组</p> : (
            <>
              <div className="mb-4 rounded-lg border border-border/60 bg-card/40 p-3">
                <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Clock className="h-4 w-4 text-muted-foreground" />
                    <span className="text-sm font-medium">高峰/低谷时段策略</span>
                    <span className="hidden text-[0.8rem] text-muted-foreground sm:inline">按 星期+时间段 驱动 计费倍率 与 路由权重</span>
                  </div>
                  <Button size="sm" variant="outline" onClick={() => setTimeRuleDlg({ edit: null })}><Plus className="h-4 w-4" />添加时段</Button>
                </div>
                <p className="mb-2.5 text-[0.8rem] leading-relaxed text-muted-foreground">
                  执行顺序:先看是否命中时段规则 → 命中则<span className="text-foreground/75">计费倍率 = 模型倍率 × 时段倍率</span>(只影响计费);
                  再按组内负载策略(加权/随机/智能)分流,若该时段填了<span className="text-foreground/75">权重覆盖</span>,分流比例临时改写、策略本身不变。
                  典型用法:高峰 ×1.3 并把流量压向稳定上游;低谷 ×0.7 或调向便宜模型。
                </p>
                {timeRules.length === 0 ? (
                  <p className="text-xs text-muted-foreground">尚未配置时段规则。未命中时段时,使用默认倍率 ×1.0 与默认权重。</p>
                ) : (
                  <div className="space-y-1.5">
                    {timeRules.map((tr) => (
                      <div key={tr.id} className="flex items-center gap-2 rounded-md border border-border/60 px-2 py-1.5">
                        <span className={cn("h-2 w-2 shrink-0 rounded-full", tr.active ? "bg-emerald-500" : "bg-muted")} />
                        <span className="min-w-0 flex-1">
                          <span className="flex items-center gap-2">
                            <span className="text-sm font-medium">{tr.name}</span>
                            <Badge variant={tr.multiplier === 1 ? "muted" : "default"}>×{tr.multiplier}</Badge>
                          </span>
                          <span className="block truncate text-[0.8rem] text-muted-foreground">
                            {tr.weekdays === "0-6" ? "每天" : "星期" + tr.weekdays} {tr.start_time}~{tr.end_time}
                            {!tr.active && <span className="ml-1 text-destructive">(停用)</span>}
                          </span>
                        </span>
                        <span className="hidden shrink-0 text-[0.8rem] text-muted-foreground md:inline">
                          {tr.weight_map && tr.weight_map !== "{}" ? "含权重覆盖" : "仅倍率"}
                        </span>
                        <button className="text-muted-foreground transition-colors hover:text-foreground" title="编辑" onClick={() => setTimeRuleDlg({ edit: tr })}><Pencil className="h-3.5 w-3.5" /></button>
                        <button className="text-muted-foreground transition-colors hover:text-destructive" title="删除" onClick={() => delTimeRule(tr.id)}><Trash2 className="h-3.5 w-3.5" /></button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
              {/* 批量操作区:固定高度占位,勾选出现/消失不再引起下方表格跳动 */}
              <div className="mb-3 flex min-h-[44px] flex-wrap items-center gap-2 rounded-lg border border-transparent px-3 py-1.5">
                {checked.size > 0 ? (
                  <>
                    <Badge>已选 {checked.size} 条</Badge>
                    <Button size="sm" variant="outline" onClick={() => setBatchDlg("multiplier")}>批量改倍率</Button>
                    <Button size="sm" variant="outline" onClick={() => setBatchDlg("weight")}>批量改权重</Button>
                    <Button size="sm" variant="destructive" onClick={delRoutesBatch}><Trash2 className="h-4 w-4" />批量删除</Button>
                    <Button size="sm" variant="ghost" onClick={() => setChecked(new Set())}>取消选择</Button>
                  </>
                ) : (
                  <p className="text-xs text-muted-foreground">用户请求「对外模型名」→ 路由到指定模型;响应里保留用户传的名字。同名多条先按「优先级」分档(数值越大越优先),同档内再按「权重」分流。</p>
                )}
              </div>
              <Table>
                <TableHeader><TableRow>
                  <TableHead className="w-9 pr-0">
                    <input type="checkbox" className="h-3.5 w-3.5 accent-primary" title="全选本页路由"
                      checked={pageRows.length > 0 && pageRows.every((r) => checked.has(r.id))}
                      onChange={(e) => setChecked((prev) => {
                        const next = new Set(prev);
                        pageRows.forEach((r) => (e.target.checked ? next.add(r.id) : next.delete(r.id)));
                        return next;
                      })} />
                  </TableHead>
                  <TableHead>对外模型名</TableHead><TableHead>→ 实际模型</TableHead>
                  <TableHead>优先级</TableHead><TableHead>权重</TableHead>
                  <TableHead>倍率</TableHead><TableHead>缓存</TableHead><TableHead className="text-right">操作</TableHead>
                </TableRow></TableHeader>
                <TableBody>
                  {pageRows.map((r) => {
                      const provName = provMap[r.provider] ?? r.provider;
                      return (
                        <TableRow key={r.id} data-checked={checked.has(r.id) || undefined} className={cn(checked.has(r.id) && "bg-primary/5")}>
                          <TableCell>
                            <input type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={checked.has(r.id)} onChange={() => toggleChecked(r.id)} />
                          </TableCell>
                          <TableCell className="mono">
                            {r.public_name}
                          </TableCell>
                          <TableCell className="text-xs text-muted-foreground" title={`${provName} · ${r.provider}/${r.upstream_model}`}>
                            {(r.label ? r.label + " · " : "")}
                            <span className="font-medium text-foreground/80">{provName}</span>
                            <span className="mono">/{r.upstream_model}</span>
                          </TableCell>
                          <TableCell>
                            <Badge variant={r.priority > 0 ? "default" : "muted"} title="数值越大越优先;只有更高优先级档全部失败才会降档,同档内按当前负载策略分流">
                              {r.priority}
                            </Badge>
                          </TableCell>
                          <TableCell>{r.weight}</TableCell>
                          <TableCell><Badge variant={r.multiplier === 1 ? "muted" : "default"}>×{r.multiplier}</Badge></TableCell>
                          <TableCell>
                            {r.cache_enabled
                              ? <Badge variant="success" title="语义缓存已开启:精确/语义命中时按全局折扣率计费;x-relay-cache-control: no-cache 可跳过">缓存</Badge>
                              : <Badge variant="muted" title="该路由未启用语义缓存(全局缓存开启后仍需路由级 opt-in)">—</Badge>}
                          </TableCell>
                          <TableCell className="text-right">
                            <RowActions actions={[
                              { label: "编辑", icon: <Pencil className="h-4 w-4" />, onClick: () => setRouteDlg({ edit: r }) },
                              { label: "删除", icon: <Trash2 className="h-4 w-4" />, variant: "destructive", onClick: () => delRoute(r.id) },
                            ]} />
                          </TableCell>
                    </TableRow>
                  );
                  })}
                  {routes.length === 0 && <TableRow><TableCell colSpan={8} className="text-sm text-muted-foreground">该组暂无路由</TableCell></TableRow>}
                </TableBody>
              </Table>
              {routeTotal > routePageSize && (
                <PaginationBar page={curRoutePage} pageSize={routePageSize} total={routeTotal}
                  onPageChange={setRoutePage} onPageSizeChange={() => { /* 客户端分页,每页固定 20 */ }} />
              )}
            </>
          )}
        </CardContent>
      </Card>

      {sel != null && <AddRouteDialog dlg={routeDlg} groupId={sel} models={models} onClose={() => setRouteDlg(null)} onSaved={() => loadRoutes(sel)} />}
      {sel != null && <TimeRuleDialog dlg={timeRuleDlg} groupId={sel} onClose={() => setTimeRuleDlg(null)} onSaved={() => loadTimeRules(sel)} />}
      <AddGroupDialog open={groupOpen} onClose={() => setGroupOpen(false)} onCreate={createGroup} />
      {renameDlg && <RenameGroupDialog group={renameDlg} onClose={() => setRenameDlg(null)} onSaved={loadGroups} />}
      <ImportGroupsDialog open={importOpen} onClose={() => setImportOpen(false)} onImported={() => { loadGroups(); if (sel != null) loadRoutes(sel); }} />
      {batchDlg && <BatchEditDialog field={batchDlg} count={checked.size} onClose={() => setBatchDlg(null)} onApply={(v) => applyBatch(batchDlg, v)} />}
      <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
    </div>
  );
}

function RenameGroupDialog({ group, onClose, onSaved }: { group: GroupRow; onClose: () => void; onSaved: () => void }) {
  const [name, setName] = useState(group.name);
  const [maxConcurrency, setMaxConcurrency] = useState(String(group.max_concurrency));
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    const limit = Number(maxConcurrency);
    if (!name.trim()) return;
    if (!Number.isInteger(limit) || limit < 0) { setErr("组并发需为非负整数,0 = 不限"); return; }
    if (name.trim() === group.name && limit === group.max_concurrency) { onClose(); return; }
    setErr(""); setBusy(true);
    try { await api.renameGroup(group.id, name.trim(), limit); onSaved(); onClose(); } catch (e: any) { setErr(e.message); } finally { setBusy(false); }
  };
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-sm">
        <DialogHeader>
          <DialogTitle>编辑模型组</DialogTitle>
          <DialogDescription>修改名称或组级总并发;组内路由、用户绑定不受影响。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div><label className="mb-1 block text-xs text-muted-foreground">组名</label>
            <Input value={name} onChange={(e) => setName(e.target.value)} autoFocus onKeyDown={(e) => e.key === "Enter" && submit()} /></div>
          <div><label className="mb-1 block text-xs text-muted-foreground">组级总并发(0 = 不限)</label>
            <Input type="number" min="0" step="1" value={maxConcurrency} onChange={(e) => setMaxConcurrency(e.target.value)} onKeyDown={(e) => e.key === "Enter" && submit()} /></div>
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={busy || !name.trim()}>{busy ? "保存中..." : "保存"}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function AddGroupDialog({ open, onClose, onCreate }: { open: boolean; onClose: () => void; onCreate: (name: string, maxConcurrency: number) => Promise<void> }) {
  const [name, setName] = useState("");
  const [maxConcurrency, setMaxConcurrency] = useState("0");
  const [err, setErr] = useState("");
  useEffect(() => { if (open) { setName(""); setMaxConcurrency("0"); setErr(""); } }, [open]);
  const submit = async () => {
    const limit = Number(maxConcurrency);
    if (!name.trim()) return;
    if (!Number.isInteger(limit) || limit < 0) { setErr("组并发需为非负整数,0 = 不限"); return; }
    setErr("");
    try { await onCreate(name.trim(), limit); onClose(); } catch (e: any) { setErr(e.message); }
  };
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-sm">
        <DialogHeader><DialogTitle>新建模型组</DialogTitle></DialogHeader>
        <div className="space-y-3">
          <Input placeholder="组名,如 默认组 / VIP" value={name} onChange={(e) => setName(e.target.value)} autoFocus onKeyDown={(e) => e.key === "Enter" && submit()} />
          <div><label className="mb-1 block text-xs text-muted-foreground">组级总并发(0 = 不限)</label>
            <Input type="number" min="0" step="1" value={maxConcurrency} onChange={(e) => setMaxConcurrency(e.target.value)} onKeyDown={(e) => e.key === "Enter" && submit()} /></div>
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={!name.trim()}><Plus className="h-4 w-4" />创建</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function BatchEditDialog({ field, count, onClose, onApply }: {
  field: "multiplier" | "weight"; count: number; onClose: () => void; onApply: (v: number) => Promise<void>;
}) {
  const [val, setVal] = useState(field === "multiplier" ? "1.0" : "100");
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    const n = Number(val);
    if (!Number.isFinite(n) || n < 0) { setErr("请输入不小于 0 的数字"); return; }
    setErr(""); setBusy(true);
    try { await onApply(n); onClose(); } catch (e: any) { setErr(e.message); } finally { setBusy(false); }
  };
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-xs">
        <DialogHeader>
          <DialogTitle>{field === "multiplier" ? "批量改计费倍率" : "批量改权重"}</DialogTitle>
          <DialogDescription>将同时应用到选中的 {count} 条路由。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <Input value={val} onChange={(e) => setVal(e.target.value)} autoFocus
            onKeyDown={(e) => e.key === "Enter" && submit()} />
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={busy}>{busy ? "应用中..." : "应用"}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function ImportGroupsDialog({ open, onClose, onImported }: { open: boolean; onClose: () => void; onImported: () => void }) {
  const [step, setStep] = useState<1 | 2>(1);
  const [text, setText] = useState("");
  const [parsed, setParsed] = useState<ImportGroupPayload[] | null>(null);
  const [preview, setPreview] = useState<ImportPreviewResp | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  useEffect(() => { if (open) { setStep(1); setText(""); setParsed(null); setPreview(null); setErr(""); } }, [open]);

  const parseJson = async (raw: string) => {
    setErr("");
    let obj: any;
    try { obj = JSON.parse(raw); } catch { setErr("JSON 解析失败,请检查格式"); return; }
    const groups = Array.isArray(obj?.groups) ? obj.groups : Array.isArray(obj) ? obj : null;
    if (!groups || !groups.length) { setErr("未找到模型组数据(需要 groups 数组)"); return; }
    setParsed(groups);
    setBusy(true);
    try { setPreview(await api.importPreview({ groups })); setStep(2); }
    catch (e: any) { setErr(e.message); } finally { setBusy(false); }
  };
  const pickFile = (f: File | undefined) => {
    if (!f) return;
    const reader = new FileReader();
    reader.onload = () => setText(String(reader.result ?? ""));
    reader.readAsText(f);
  };
  const doImport = async () => {
    if (!parsed) return;
    setBusy(true); setErr("");
    try { await api.groupsImport({ groups: parsed }); onImported(); onClose(); }
    catch (e: any) { setErr(e.message); } finally { setBusy(false); }
  };

  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-2xl">
        <DialogHeader>
          <DialogTitle>导入模型组</DialogTitle>
          <DialogDescription>按组名匹配:同名组整组覆盖(路由与时段规则重建),新组名则创建。本机缺失的上游模型会跳过并提示。</DialogDescription>
        </DialogHeader>
        {step === 1 ? (
          <div className="space-y-3">
            <textarea
              className="min-h-[220px] w-full rounded-lg border border-input bg-card p-3 font-mono text-xs focus:outline-none focus:ring-2 focus:ring-ring"
              placeholder={'粘贴导出的 JSON,例如:\n{\n  "version": 1,\n  "groups": [{ "name": "默认组", "routes": [ ... ] }]\n}'}
              value={text} onChange={(e) => setText(e.target.value)} />
            <div className="flex items-center justify-between gap-2">
              <Button variant="outline" size="sm" onClick={() => fileRef.current?.click()}>选择 JSON 文件…</Button>
              <input ref={fileRef} type="file" accept=".json,application/json" className="hidden" onChange={(e) => pickFile(e.target.files?.[0])} />
              <div className="flex gap-2">
                <Button variant="ghost" onClick={onClose}>取消</Button>
                <Button size="sm" disabled={!text.trim() || busy} onClick={() => parseJson(text)}>{busy ? "解析中..." : "解析并预览"}</Button>
              </div>
            </div>
            {err && <p className="text-sm text-destructive">{err}</p>}
          </div>
        ) : preview && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center gap-1.5">
              <Badge>共 {preview.summary.groups} 组</Badge>
              {preview.summary.create > 0 && <Badge variant="success">新建 {preview.summary.create}</Badge>}
              {preview.summary.overwrite > 0 && <Badge>覆盖 {preview.summary.overwrite}</Badge>}
              <Badge variant="muted">路由 {preview.summary.routes} 条</Badge>
              {preview.summary.time_rules > 0 && <Badge variant="muted">时段规则 {preview.summary.time_rules} 条</Badge>}
              {preview.summary.skipped_routes > 0 && <Badge variant="destructive">跳过 {preview.summary.skipped_routes} 条</Badge>}
            </div>
            <div className="max-h-[260px] overflow-auto rounded-lg border border-border/60">
              <Table>
                <TableHeader><TableRow>
                  <TableHead>模型组</TableHead><TableHead>动作</TableHead>
                  <TableHead>路由</TableHead><TableHead>时段</TableHead><TableHead>缺失上游</TableHead>
                </TableRow></TableHeader>
                <TableBody>
                  {preview.data.map((row) => (
                    <TableRow key={row.name}>
                      <TableCell className="font-medium">{row.name}</TableCell>
                      <TableCell>
                        {row.action === "create"
                          ? <Badge variant="success">新建</Badge>
                          : <Badge>覆盖 · 替换现有 {row.existing_routes} 条</Badge>}
                      </TableCell>
                      <TableCell>{row.routes}</TableCell>
                      <TableCell>{row.time_rules}</TableCell>
                      <TableCell>
                        {row.missing_models.length === 0 ? <span className="text-xs text-muted-foreground">—</span> : (
                          <span className="text-xs text-destructive"
                            title={row.missing_models.map((m) => `${m.public_name} (${m.kind} ${m.base_url} ${m.upstream_model})`).join("\n")}>
                            {row.missing_models.length} 条
                          </span>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
            {err && <p className="text-sm text-destructive">{err}</p>}
            <div className="flex justify-between gap-2">
              <Button variant="ghost" onClick={() => { setStep(1); setPreview(null); }}>上一步</Button>
              <Button onClick={doImport} disabled={busy}>{busy ? "导入中..." : `确认导入 ${preview.summary.groups} 组`}</Button>
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}

function AddRouteDialog({ dlg, groupId, models, onClose, onSaved }: {
  dlg: { edit: RouteRow | null } | null; groupId: number; models: ModelRow[]; onClose: () => void; onSaved: () => void;
}) {
  const open = !!dlg;
  const edit = dlg?.edit ?? null;
  const [publicName, setPublicName] = useState("");
  const [modelId, setModelId] = useState<number | "">("");
  const [priority, setPriority] = useState("0");
  const [weight, setWeight] = useState("100");
  const [mult, setMult] = useState("1");
  const [useCache, setUseCache] = useState(false);
  const [batchCache, setBatchCache] = useState(false);
  const [err, setErr] = useState("");
  // 批量模式
  const [selectedModels, setSelectedModels] = useState<Set<number>>(new Set());
  const [routeRows, setRouteRows] = useState<Map<number, { public_name: string; priority: string; weight: string; multiplier: string }>>(new Map());
  const [submitting, setSubmitting] = useState(false);
  useEffect(() => {
    if (open) {
      if (edit) {
        setPublicName(edit.public_name); setModelId(edit.model_id);
        setPriority(String(edit.priority)); setWeight(String(edit.weight)); setMult(String(edit.multiplier));
        setUseCache(edit.cache_enabled);
      } else {
        setPublicName(""); setModelId(models[0]?.id ?? "");
        setPriority("0"); setWeight("100"); setMult("1"); setUseCache(false); setBatchCache(false);
        setSelectedModels(new Set()); setRouteRows(new Map()); setSelectedProvider("");
      }
      setErr("");
    }
  }, [dlg]);

  const toggleModel = (id: number) => {
    setSelectedModels(prev => {
      const next = new Set(prev);
      if (next.has(id)) { next.delete(id); routeRows.delete(id); }
      else {
        next.add(id);
        const m = models.find(x => x.id === id);
        routeRows.set(id, { public_name: m?.upstream_model || "", priority: "0", weight: "100", multiplier: "1" });
      }
      setRouteRows(new Map(routeRows));
      return next;
    });
  };

  const updateRow = (id: number, field: string, value: string) => {
    const row = routeRows.get(id);
    if (row) { routeRows.set(id, { ...row, [field]: value }); setRouteRows(new Map(routeRows)); }
  };

  // 编辑模式:单个提交;批量模式:多条提交
  const submit = async () => {
    setErr(""); setSubmitting(true);
    // 留空才用默认值;显式填 0 保留 0(优先级/权重/倍率 0 是合法值,不能被 || 吞掉)。
    const numOr = (s: string, def: number) => { const t = s.trim(); if (t === "") return def; const n = Number(t); return Number.isFinite(n) && n >= 0 ? n : def; };
    try {
      if (edit) {
        await api.updateRoute(edit.id, { public_name: publicName.trim(), model_id: Number(modelId), priority: numOr(priority, 0), weight: numOr(weight, 100), multiplier: numOr(mult, 1), cache: useCache });
      } else if (selectedModels.size > 0) {
        const routes = [...selectedModels].map(id => {
          const row = routeRows.get(id);
          return { public_name: row?.public_name || "", model_id: id, priority: numOr(row?.priority ?? "", 0), weight: numOr(row?.weight ?? "", 100), multiplier: numOr(row?.multiplier ?? "", 1) };
        }).filter(r => r.public_name.trim());
        if (routes.length === 0) { setErr("请至少填写一个对外模型名"); setSubmitting(false); return; }
        await api.addRoutesBatch(groupId, { routes, cache: batchCache });
      } else {
        await api.addRoute(groupId, { public_name: publicName.trim(), model_id: Number(modelId), priority: numOr(priority, 0), weight: numOr(weight, 100), multiplier: numOr(mult, 1), cache: useCache });
      }
      onSaved(); onClose();
    } catch (e: any) { setErr(e.message); }
    setSubmitting(false);
  };

  const batchMode = !edit && selectedModels.size > 0;
  const sel = "h-9 w-full rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring";

  // 按供应商分组的模型列表
  const modelGroups = (() => {
    const seen = new Map<string, { label: string; items: ModelRow[] }>();
    for (const m of models) {
      const key = m.base_url || "unknown";
      if (!seen.has(key)) {
        let name = key.replace(/^https?:\/\//, "").split("/")[0];
        if (name.includes("deepseek")) name = "DeepSeek";
        else if (name.includes("openai")) name = "OpenAI";
        else if (name.includes("anthropic")) name = "Anthropic";
        else if (name.includes("dashscope")) name = "通义千问";
        else if (name.includes("bigmodel")) name = "智谱 GLM";
        else if (name.includes("moonshot")) name = "Moonshot";
        else if (name.includes("localhost")) name = "本地(Ollama等)";
        seen.set(key, { label: name, items: [] });
      }
      seen.get(key)!.items.push(m);
    }
    return [...seen.values()];
  })();

  // 新建模式:当前选中的供应商
  const [selectedProvider, setSelectedProvider] = useState<string>("");
  const providerModels = modelGroups.find(g => g.label === selectedProvider)?.items ?? [];

  // 切换供应商时清空已选模型
  const onProviderChange = (label: string) => {
    setSelectedProvider(label);
    setSelectedModels(new Set());
    setRouteRows(new Map());
  };

  // 全选当前供应商下所有模型
  const selectAllProvider = () => {
    setSelectedModels(prev => {
      const next = new Set(prev);
      const newRows = new Map(routeRows);
      for (const m of providerModels) {
        if (!next.has(m.id)) {
          next.add(m.id);
          newRows.set(m.id, { public_name: m.upstream_model, priority: "0", weight: "100", multiplier: "1" });
        }
      }
      setRouteRows(newRows);
      return next;
    });
  };

  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      {/* 单选/批量两模式共用同一宽度,避免模式切换时弹窗宽度跳变 */}
      <DialogContent className="max-w-3xl pt-0 pb-0">
        <DialogHeader className="sticky top-0 z-10 -mx-6 -mb-4 border-b border-border bg-card px-6 pb-3 pt-6">
          <DialogTitle>{edit ? "编辑路由" : "添加路由"}</DialogTitle>
          <DialogDescription>对外模型名 → 实际模型;可多选模型批量添加。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          {edit ? (
            /* 编辑模式:单个路由 */
            <>
              <div><label className="mb-1 block text-xs text-muted-foreground">对外模型名</label>
                <Input value={publicName} onChange={(e) => setPublicName(e.target.value)} autoFocus /></div>
              <div><label className="mb-1 block text-xs text-muted-foreground">选择模型</label>
                <select value={modelId} onChange={(e) => setModelId(Number(e.target.value))} className={sel}>
                  {modelGroups.map((g) => (
                    <optgroup key={g.label} label={g.label}>
                      {g.items.map((m) => {
                        const disp = m.label || m.upstream_model;
                        return <option key={m.id} value={m.id}>{disp === m.upstream_model ? disp : `${disp} — ${m.upstream_model}`}</option>;
                      })}
                    </optgroup>
                  ))}
                </select></div>
              <div className="grid grid-cols-3 gap-3">
                <div><label className="mb-1 block text-xs text-muted-foreground" title="数值越大越优先;只有更高优先级档全部失败才会降档,同档内按当前负载策略分流">优先级</label><Input value={priority} onChange={(e) => setPriority(e.target.value)} /></div>
                <div><label className="mb-1 block text-xs text-muted-foreground">权重</label><Input value={weight} onChange={(e) => setWeight(e.target.value)} /></div>
                <div><label className="mb-1 block text-xs text-muted-foreground">倍率</label><Input value={mult} onChange={(e) => setMult(e.target.value)} /></div>
              </div>
              <div className="flex items-center justify-between gap-4 rounded-lg border bg-muted/30 px-3 py-2.5">
                <div className="space-y-0.5">
                  <p className="text-xs font-medium">语义缓存</p>
                  <p className="text-[0.8rem] text-muted-foreground">开启后该路由的确定性请求(temperature≤0.001 或带 seed)可命中缓存,按全局折扣率计费。</p>
                </div>
                <Switch checked={useCache} onCheckedChange={setUseCache} aria-label="切换语义缓存" />
              </div>
            </>
          ) : (
            /* 新建模式:选供应商 → 选模型 → 配置映射 */
            <>
              <div><label className="mb-1 block text-xs text-muted-foreground">选择供应商</label>
                <select value={selectedProvider} onChange={(e) => onProviderChange(e.target.value)} className={sel}>
                  <option value="">-- 请选择供应商 --</option>
                  {modelGroups.map((g) => <option key={g.label} value={g.label}>{g.label} ({g.items.length} 个模型)</option>)}
                </select>
                {models.length === 0 && <p className="mt-1 text-xs text-destructive">请先在「模型」页面添加上游供应商</p>}
              </div>
              {selectedProvider && (
                <div><label className="mb-1 flex items-center justify-between text-xs text-muted-foreground">
                  <span>选择模型(可多选)</span>
                  <button type="button" className="text-primary hover:underline" onClick={selectAllProvider}>全选该供应商</button>
                </label>
                  <div className="max-h-40 overflow-y-auto rounded-lg border bg-card">
                    {providerModels.map((m) => (
                      <label key={m.id} className="flex cursor-pointer items-center gap-2 px-3 py-1.5 text-sm hover:bg-accent">
                        <input type="checkbox" checked={selectedModels.has(m.id)} onChange={() => toggleModel(m.id)} className="h-4 w-4 rounded border-input" />
                        <span className="flex-1">{m.label || m.upstream_model}</span>
                        <span className="text-xs text-muted-foreground">{m.upstream_model}</span>
                      </label>
                    ))}
                  </div>
                </div>
              )}
              {/* 每个选中的模型生成一行配置 */}
              {batchMode && (
                <div className="space-y-2">
                  <label className="block text-xs font-medium text-muted-foreground">配置每条路由</label>
                  <div className="max-h-64 overflow-y-auto rounded-lg border p-3">
                    {/* 表头 */}
                    <div className="mb-1 grid grid-cols-[130px_16px_1fr_64px_64px_64px_32px] items-center gap-2 text-[0.75rem] text-muted-foreground">
                      <span>对外模型名</span><span/>
                      <span>→ 实际模型</span>
                      <span className="text-center" title="数值越大越优先;同档内才按负载策略分流">优先级</span>
                      <span className="text-center">权重</span><span className="text-center">倍率</span><span/>
                    </div>
                    {[...selectedModels].map(id => {
                      const m = models.find(x => x.id === id);
                      const row = routeRows.get(id);
                      if (!m || !row) return null;
                      return (
                        <div key={id} className="grid grid-cols-[130px_16px_1fr_64px_64px_64px_32px] items-center gap-2 py-1.5 text-sm">
                          <Input value={row.public_name} onChange={(e) => updateRow(id, "public_name", e.target.value)} placeholder="如 chat" className="h-8 text-xs" />
                          <span className="text-center text-muted-foreground">→</span>
                          <div className="flex items-center gap-1.5 rounded border border-border/50 bg-muted/30 px-2 py-1 text-xs" title={m.upstream_model}>
                            <Boxes className="h-3 w-3 shrink-0 text-muted-foreground" />
                            <span className="truncate">{m.label || m.upstream_model}</span>
                            <span className="shrink-0 text-[0.75rem] text-muted-foreground">/ {m.upstream_model}</span>
                          </div>
                          <Input value={row.priority} onChange={(e) => updateRow(id, "priority", e.target.value)} className="h-8 text-xs text-center" />
                          <Input value={row.weight} onChange={(e) => updateRow(id, "weight", e.target.value)} className="h-8 text-xs text-center" />
                          <Input value={row.multiplier} onChange={(e) => updateRow(id, "multiplier", e.target.value)} className="h-8 text-xs text-center" />
                          <button onClick={() => toggleModel(id)} className="text-xs text-destructive hover:underline">移除</button>
                        </div>
                      );
                    })}
                  </div>
                  <div className="flex items-center justify-between gap-4 rounded-lg border bg-muted/30 px-3 py-2.5">
                    <div className="space-y-0.5">
                      <p className="text-xs font-medium">语义缓存(本批全部路由)</p>
                      <p className="text-[0.8rem] text-muted-foreground">开启后本批路由均启用语义缓存,命中时按全局折扣率计费。</p>
                    </div>
                    <Switch checked={batchCache} onCheckedChange={setBatchCache} aria-label="切换本批语义缓存" />
                  </div>
                </div>
              )}
            </>
          )}
        </div>
        {/* 底部操作区吸底:模型清单 + 批量配置可能很长,提交按钮始终可见。 */}
        <div className="sticky bottom-0 -mx-6 flex shrink-0 items-center justify-end gap-2 border-t border-border bg-card px-6 py-3.5">
          {err && <p className="mr-auto text-sm text-destructive">{err}</p>}
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={submitting || (!edit && !batchMode && modelId === "") || (batchMode && selectedModels.size === 0)}>
            <Plus className="h-4 w-4" />{submitting ? "提交中..." : edit ? "保存" : batchMode ? `批量添加 (${selectedModels.size})` : "添加"}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function TimeRuleDialog({ dlg, groupId, onClose, onSaved }: {
  dlg: { edit: TimeRuleRow | null } | null; groupId: number; onClose: () => void; onSaved: () => void;
}) {
  const open = !!dlg;
  const edit = dlg?.edit ?? null;
  const WD = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
  const [name, setName] = useState("");
  const [days, setDays] = useState<boolean[]>([true, true, true, true, true, true, true]);
  const [start, setStart] = useState("09:00");
  const [end, setEnd] = useState("17:00");
  const [mult, setMult] = useState("1.0");
  const [weightMap, setWeightMap] = useState("");
  const [active, setActive] = useState(true);
  const [err, setErr] = useState("");
  useEffect(() => {
    if (open) {
      setName(edit?.name ?? "");
      setStart(edit?.start_time ?? "09:00");
      setEnd(edit?.end_time ?? "17:00");
      setMult(String(edit?.multiplier ?? 1));
      setWeightMap(edit?.weight_map && edit.weight_map !== "{}" ? edit.weight_map : "");
      setActive(edit ? edit.active : true);
      // 解析 weekdays:"0-6" 或 "1-5" / "0,6" / "5"
      const bits = [false, false, false, false, false, false, false];
      if (edit) {
        const spec = edit.weekdays || "0-6";
        for (const part of spec.split(",")) {
          if (part.includes("-")) {
            const [a, b] = part.split("-").map((x) => Number(x));
            for (let w = Math.min(a, b); w <= Math.max(a, b); w++) bits[w] = true;
          } else if (part !== "") bits[Number(part)] = true;
        }
      } else {
        bits.fill(true);
      }
      setDays(bits);
      setErr("");
    }
  }, [dlg]);
  const weekdaysFromBits = () => days.map((on, i) => (on ? String(i) : "")).filter(Boolean).join(",");
  const submit = async () => {
    setErr("");
    if (!name.trim()) { setErr("请填写时段名"); return; }
    const daysSpec = weekdaysFromBits();
    if (!daysSpec) { setErr("请至少选择一个星期"); return; }
    if (start === end) { setErr("开始与结束不能相同"); return; }
    // 留空才用默认 1;显式填 0 保留 0(倍率 0 合法,不能被 || 吞掉)。
    const mRaw = mult.trim();
    const mNum = mRaw === "" ? 1 : Number(mRaw);
    if (!Number.isFinite(mNum) || mNum < 0) { setErr("计费倍率需为非负数"); return; }
    // 权重覆盖格式:{"公开模型名":{"模型ID": 权重}},权重须为非负整数;{} 或留空 = 仅倍率生效。
    const wmRaw = weightMap.trim();
    let wm: string | null = null;
    if (wmRaw !== "" && wmRaw !== "{}") {
      try {
        const v = JSON.parse(wmRaw);
        if (!v || typeof v !== "object" || Array.isArray(v)) throw new Error();
        for (const inner of Object.values(v as Record<string, unknown>)) {
          if (!inner || typeof inner !== "object" || Array.isArray(inner)) throw new Error();
          for (const w of Object.values(inner as Record<string, unknown>)) {
            if (typeof w !== "number" || !Number.isInteger(w) || w < 0) throw new Error();
          }
        }
        wm = wmRaw;
      } catch { setErr('权重覆盖需为 JSON 对象,如 {"模型名":{"1":100}}(权重为非负整数)'); return; }
    }
    try {
      const body: TimeRulePayload = {
        name: name.trim(), weekdays: daysSpec, start_time: start, end_time: end,
        multiplier: mNum, active,
        weight_map: wm,
      };
      if (edit) await api.updateTimeRule(groupId, edit.id, body); else await api.addTimeRule(groupId, body);
      onSaved(); onClose();
    } catch (e: any) { setErr(e.message); }
  };
  const sel = "h-9 w-full rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring";
  const inp = "h-9 w-full rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring";
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-md pt-0 pb-0">
        <DialogHeader className="sticky top-0 z-10 -mx-6 -mb-4 border-b border-border bg-card px-6 pb-3 pt-6">
          <DialogTitle>{edit ? "编辑时段规则" : "添加时段规则"}</DialogTitle>
          <DialogDescription>命中该时间段时,计费倍率 = 模型倍率 × 这里填的倍率。下面的权重覆盖是高级选项,不填就只影响计费。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div className="grid grid-cols-3 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">时段名</label>
              <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="高峰" /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">开始 HH:MM</label>
              <input type="time" value={start} onChange={(e) => setStart(e.target.value)} className={inp} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">结束 HH:MM</label>
              <input type="time" value={end} onChange={(e) => setEnd(e.target.value)} className={inp} /></div>
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">生效星期</label>
            <div className="flex flex-wrap gap-1.5">
              {WD.map((w, i) => (
                <button key={w} type="button" onClick={() => setDays((d) => d.map((x, j) => (j === i ? !x : x)))}
                  className={cn("rounded-md border px-2 py-1 text-xs transition-colors", days[i] ? "border-primary bg-primary/10 text-primary" : "border-border text-muted-foreground")}>
                  {w}
                </button>
              ))}
            </div>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">计费倍率系数</label>
              <Input value={mult} onChange={(e) => setMult(e.target.value)} placeholder="如高峰 1.3 / 低谷 0.7" /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">启用</label>
              <button type="button" onClick={() => setActive(!active)} className={cn("mt-1 flex h-8 items-center gap-2 rounded-lg border px-3 text-xs", active ? "border-primary bg-primary/10 text-primary" : "border-input text-muted-foreground")}>
                <span className={cn("h-2.5 w-2.5 rounded-full", active ? "bg-emerald-500" : "bg-muted")} />{active ? "启用" : "停用"}
              </button></div>
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">路由权重覆盖(高级,可不填)</label>
            <textarea value={weightMap} onChange={(e) => setWeightMap(e.target.value)} rows={5}
              placeholder={'只想改计费倍率 → 这里留空不用管。\n\n想把流量多分给某家上游时才填,抄这个改数字:\n{\n  "deepseek-chat": {"101": 70, "102": 30}\n}'}
              className="w-full rounded-lg border border-input bg-card p-2 font-mono text-xs focus:outline-none focus:ring-2 focus:ring-ring" />
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
              例子含义:此时段内,deepseek-chat 的请求改由上游 101 接 70%、102 接 30%(数字只看大小比例)。
              外层填<b>模型名</b>,内层填<b>上游 ID</b>(「模型」页可见);没写到的模型维持原权重;留空 = 本时段只改计费。
            </p>
          </div>
        </div>
        <div className="sticky bottom-0 -mx-6 flex shrink-0 items-center justify-end gap-2 border-t border-border bg-card px-6 py-3.5">
          {err && <p className="mr-auto text-sm text-destructive">{err}</p>}
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={!name.trim()}><Plus className="h-4 w-4" />{edit ? "保存" : "添加"}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

const REWARD_STATUS: Record<number, { label: string; variant: "muted" | "success" | "default" }> = {
  0: { label: "待审核", variant: "default" },
  1: { label: "已通过", variant: "success" },
  2: { label: "已驳回", variant: "muted" },
};
type RewardFilter = "pending" | "approved" | "rejected" | "all";
const FILTER_LABEL: Record<RewardFilter, string> = { pending: "待审核", approved: "已通过", rejected: "已驳回", all: "全部" };

function RewardsPanel() {
  const [filter, setFilter] = useState<RewardFilter>("pending");
  const [rows, setRows] = useState<RewardClaimRow[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [reject, setReject] = useState<RewardClaimRow | null>(null);
  const [approveDlg, setApproveDlg] = useState<RewardClaimRow | null>(null);
  const [preview, setPreview] = useState<{ type: "image" | "text"; content: string } | null>(null);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [total, setTotal] = useState(0);
  const [err, setErr] = useState("");

  const load = async () => {
    setLoading(true); setErr("");
    try {
      const r = await api.rewards(filter === "all" ? undefined : filter, page, pageSize);
      setRows(r.data); setTotal(r.total);
    } catch (e: any) {
      setErr(e?.message || "加载失败");
    } finally { setLoading(false); }
  };
  useEffect(() => { load(); }, [filter, page, pageSize]);

  const fmt = (n: number) => n.toLocaleString();
  // 固定额度任务直接入账;区间类任务需管理员评定额度,走对话框。
  const approve = async (c: RewardClaimRow) => {
    if (c.variable) { setApproveDlg(c); return; }
    setBusy(c.id);
    try { await api.reviewReward(c.id, true); await load(); }
    catch (e: any) { setErr(e?.message || "操作失败"); }
    finally { setBusy(null); }
  };

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">奖励申领({total})</CardTitle>
            <div className="flex items-center gap-1 rounded-lg bg-muted p-0.5">
              {(Object.keys(FILTER_LABEL) as RewardFilter[]).map((f) => (
                <button key={f} onClick={() => { setFilter(f); setPage(1); }}
                  className={cn("rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
                    filter === f ? "bg-background text-foreground shadow-sm" : "text-muted-foreground hover:text-foreground")}>
                  {FILTER_LABEL[f]}
                </button>
              ))}
            </div>
          </div>
        </CardHeader>
        <CardContent>
          {loading ? <p className="text-sm text-muted-foreground">加载中…</p>
            : err ? (
              <div className="flex flex-col items-center gap-2 py-8">
                <p className="text-sm text-destructive">加载失败:{err}</p>
                <Button size="sm" variant="outline" onClick={load}>重试</Button>
              </div>
            )
            : rows.length === 0 ? <p className="text-sm text-muted-foreground">暂无申领</p> : (
            <Table>
              <TableHeader><TableRow>
                <TableHead>用户</TableHead><TableHead>任务</TableHead><TableHead>额度</TableHead>
                <TableHead>证明</TableHead><TableHead>状态</TableHead><TableHead className="text-right">操作</TableHead>
              </TableRow></TableHeader>
              <TableBody>
                {rows.map((c) => {
                  const m = REWARD_STATUS[c.status] ?? REWARD_STATUS[0];
                  const isImage = !!c.evidence && c.evidence.startsWith("data:image");
                  const evidenceLink = !!c.evidence && /^https?:\/\//.test(c.evidence);
                  return (
                    <TableRow key={c.id}>
                      <TableCell>
                        <div className="flex items-center gap-2">
                          <Avatar name={c.name || c.user_id} />
                          <span>{c.name || <span className="mono text-xs text-muted-foreground">{c.user_id.slice(0, 8)}</span>}</span>
                        </div>
                      </TableCell>
                      <TableCell>{c.title ?? <span className="text-muted-foreground">已删除任务</span>}</TableCell>
                      <TableCell className="mono">
                        {c.variable && c.status !== 1
                          ? <span className="text-muted-foreground">待评定</span> : fmt(c.reward_tokens)}
                      </TableCell>
                      <TableCell className="max-w-[220px]">
                        {!c.evidence ? <span className="text-muted-foreground">—</span>
                          : isImage ? (
                            <button onClick={() => setPreview({ type: "image", content: c.evidence! })} title="查看截图">
                              <img src={c.evidence} alt="截图" className="h-12 w-20 rounded border object-cover hover:opacity-80" />
                            </button>
                          ) : evidenceLink ? (
                            <a href={c.evidence} target="_blank" rel="noreferrer"
                              className="inline-flex items-center gap-1 truncate text-xs text-primary hover:underline" title={c.evidence}>
                              <ExternalLink className="h-3 w-3 shrink-0" /><span className="truncate">{c.evidence}</span>
                            </a>
                          ) : (
                            <button onClick={() => setPreview({ type: "text", content: c.evidence! })}
                              className="line-clamp-2 text-left text-xs text-primary hover:underline" title="查看全文">
                              {c.evidence}
                            </button>
                          )}
                      </TableCell>
                      <TableCell>
                        <Badge variant={m.variant}>{m.label}</Badge>
                        {c.status === 2 && c.review_note && <div className="mt-0.5 text-xs text-muted-foreground" title={c.review_note}>{c.review_note}</div>}
                      </TableCell>
                      <TableCell className="text-right">
                        {c.status === 0 ? (
                          <div className="flex items-center justify-end gap-2">
                            <Button size="sm" variant="outline" disabled={busy === c.id} onClick={() => setReject(c)}>
                              <X className="h-4 w-4" />驳回
                            </Button>
                            <Button size="sm" disabled={busy === c.id} onClick={() => approve(c)}>
                              <Check className="h-4 w-4" />{busy === c.id ? "处理中…" : "通过并入账"}
                            </Button>
                          </div>
                        ) : <span className="text-xs text-muted-foreground">已审核</span>}
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          )}
          <PaginationBar page={page} pageSize={pageSize} total={total} onPageChange={setPage} onPageSizeChange={(s) => { setPage(1); setPageSize(s); }} />
        </CardContent>
      </Card>
      <RejectRewardDialog claim={reject} onClose={() => setReject(null)} onDone={load} />
      <ApproveSuggestionDialog claim={approveDlg} onClose={() => setApproveDlg(null)} onDone={load} />
      <Dialog open={!!preview} onOpenChange={(o) => !o && setPreview(null)}>
        <DialogContent className="max-w-2xl">
          <DialogHeader><DialogTitle>{preview?.type === "text" ? "建议内容" : "截图预览"}</DialogTitle></DialogHeader>
          {preview?.type === "image" && <img src={preview.content} alt="截图" className="max-h-[70vh] w-full rounded-lg border object-contain" />}
          {preview?.type === "text" && <div className="max-h-[70vh] overflow-auto whitespace-pre-wrap rounded-lg border bg-muted/40 p-3 text-sm leading-relaxed">{preview.content}</div>}
        </DialogContent>
      </Dialog>
    </div>
  );
}

function ApproveSuggestionDialog({ claim, onClose, onDone }: {
  claim: RewardClaimRow | null; onClose: () => void; onDone: () => void;
}) {
  const range = { min: claim?.reward_min ?? 0, max: claim?.reward_max ?? 0 };
  const [amount, setAmount] = useState("");
  const [note, setNote] = useState("");
  const [err, setErr] = useState("");
  useEffect(() => { if (claim) { setAmount(String(claim.reward_min)); setNote(""); setErr(""); } }, [claim]);
  const n = Number(amount);
  const valid = Number.isFinite(n) && n >= range.min && n <= range.max;
  const submit = async () => {
    setErr("");
    if (!valid) { setErr(`额度需在 ${range.min.toLocaleString()} ~ ${range.max.toLocaleString()} 之间`); return; }
    try { await api.reviewReward(claim!.id, true, note.trim() || undefined, n); onDone(); onClose(); }
    catch (e: any) { setErr(e.message); }
  };
  return (
    <Dialog open={!!claim} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-sm">
        <DialogHeader>
          <DialogTitle>通过建议申领</DialogTitle>
          <DialogDescription>评定入账额度({range.min.toLocaleString()} ~ {range.max.toLocaleString()} tokens),通过后入账到用户余额。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">入账额度 (tokens)</label>
            <Input type="number" min={range.min} max={range.max} step={100000} value={amount} onChange={(e) => setAmount(e.target.value)} autoFocus />
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">备注(可选)</label>
            <Input placeholder="评定说明(可选)" value={note} onChange={(e) => setNote(e.target.value)} />
          </div>
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit} disabled={!valid}><Check className="h-4 w-4" />通过并入账</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function RejectRewardDialog({ claim, onClose, onDone }: { claim: RewardClaimRow | null; onClose: () => void; onDone: () => void }) {
  const [note, setNote] = useState("");
  const [err, setErr] = useState("");
  useEffect(() => { if (claim) { setNote(""); setErr(""); } }, [claim]);
  const submit = async () => {
    setErr("");
    try { await api.reviewReward(claim!.id, false, note.trim() || undefined); onDone(); onClose(); }
    catch (e: any) { setErr(e.message); }
  };
  return (
    <Dialog open={!!claim} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-sm">
        <DialogHeader>
          <DialogTitle>驳回申领</DialogTitle>
          <DialogDescription>驳回后不会入账,用户可在门户看到驳回原因。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <Input placeholder="驳回原因(可选,如:未找到对应 Star / Issue)" value={note} onChange={(e) => setNote(e.target.value)} autoFocus />
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button variant="destructive" onClick={submit}><X className="h-4 w-4" />确认驳回</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

const EVIDENCE_LABEL: Record<EvidenceType, string> = {
  screenshot: "上传截图", link: "填写链接", text: "填写文本", none: "无需证明",
};

function RewardTasksPanel() {
  const [rows, setRows] = useState<RewardTaskRow[]>([]);
  const [loading, setLoading] = useState(true);
  const [edit, setEdit] = useState<RewardTaskRow | "new" | null>(null);
  const [del, setDel] = useState<RewardTaskRow | null>(null);
  const [err, setErr] = useState("");

  const load = async () => {
    setLoading(true); setErr("");
    try { setRows((await api.rewardTasks()).data); }
    catch (e: any) { setErr(e?.message || "加载失败"); }
    finally { setLoading(false); }
  };
  useEffect(() => { load(); }, []);

  const fmt = (n: number) => n.toLocaleString();
  const amountText = (t: RewardTaskRow) =>
    t.variable ? `${fmt(t.reward_min)} ~ ${fmt(t.reward_max)}(评定)` : fmt(t.reward_tokens);

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">奖励任务({rows.length})</CardTitle>
            <Button size="sm" onClick={() => setEdit("new")}><Plus className="h-4 w-4" />新建任务</Button>
          </div>
        </CardHeader>
        <CardContent>
          {loading ? <p className="text-sm text-muted-foreground">加载中…</p>
            : err ? (
              <div className="flex flex-col items-center gap-2 py-8">
                <p className="text-sm text-destructive">加载失败:{err}</p>
                <Button size="sm" variant="outline" onClick={load}>重试</Button>
              </div>
            )
            : rows.length === 0 ? <p className="text-sm text-muted-foreground">暂无任务,点「新建任务」添加。</p> : (
            <Table>
              <TableHeader><TableRow>
                <TableHead>标题</TableHead><TableHead>证明</TableHead><TableHead>额度</TableHead>
                <TableHead>状态</TableHead><TableHead className="text-right">操作</TableHead>
              </TableRow></TableHeader>
              <TableBody>
                {rows.map((t) => (
                  <TableRow key={t.id}>
                    <TableCell>
                      <div className="font-medium">{t.title}</div>
                      {t.description && <div className="mt-0.5 line-clamp-1 text-xs text-muted-foreground" title={t.description}>{t.description}</div>}
                    </TableCell>
                    <TableCell className="text-xs">{EVIDENCE_LABEL[t.evidence_type]}</TableCell>
                    <TableCell className="mono text-xs">{amountText(t)}</TableCell>
                    <TableCell><Badge variant={t.enabled ? "success" : "muted"}>{t.enabled ? "启用" : "停用"}</Badge></TableCell>
                    <TableCell className="text-right">
                      <div className="flex items-center justify-end gap-2">
                        <Button size="sm" variant="outline" onClick={() => setEdit(t)}><Pencil className="h-4 w-4" />编辑</Button>
                        <Button size="sm" variant="outline" onClick={() => setDel(t)}><Trash2 className="h-4 w-4" /></Button>
                      </div>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>
      <RewardTaskDialog task={edit} onClose={() => setEdit(null)} onDone={load} />
      <Dialog open={!!del} onOpenChange={(o) => !o && setDel(null)}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>删除任务</DialogTitle>
            <DialogDescription>删除「{del?.title}」后门户将不再显示该任务;历史申领记录保留。</DialogDescription>
          </DialogHeader>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setDel(null)}>取消</Button>
            <Button variant="destructive" onClick={async () => { await api.deleteRewardTask(del!.id); setDel(null); load(); }}>
              <Trash2 className="h-4 w-4" />确认删除
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function RewardTaskDialog({ task, onClose, onDone }: {
  task: RewardTaskRow | "new" | null; onClose: () => void; onDone: () => void;
}) {
  const isNew = task === "new";
  const cur = task && task !== "new" ? task : null;
  const [form, setForm] = useState<RewardTaskBody>({
    title: "", description: "", evidence_type: "screenshot", variable: false,
    reward_tokens: 5_000_000, reward_min: 1_000_000, reward_max: 10_000_000, link_url: "", enabled: true, sort: 0,
  });
  const [err, setErr] = useState("");
  useEffect(() => {
    setErr("");
    if (cur) {
      setForm({
        title: cur.title, description: cur.description ?? "", evidence_type: cur.evidence_type, variable: cur.variable,
        reward_tokens: cur.reward_tokens, reward_min: cur.reward_min, reward_max: cur.reward_max,
        link_url: cur.link_url ?? "", enabled: cur.enabled, sort: cur.sort,
      });
    } else if (isNew) {
      setForm({
        title: "", description: "", evidence_type: "screenshot", variable: false,
        reward_tokens: 5_000_000, reward_min: 1_000_000, reward_max: 10_000_000, link_url: "", enabled: true, sort: 0,
      });
    }
  }, [task]);

  const set = <K extends keyof RewardTaskBody>(k: K, v: RewardTaskBody[K]) => setForm((f) => ({ ...f, [k]: v }));
  const submit = async () => {
    setErr("");
    if (!form.title.trim()) { setErr("请填写标题"); return; }
    const body: RewardTaskBody = {
      ...form,
      description: form.description?.trim() || undefined,
      link_url: form.link_url?.trim() || undefined,
    };
    try {
      if (cur) await api.updateRewardTask(cur.id, body);
      else await api.createRewardTask(body);
      onDone(); onClose();
    } catch (e: any) { setErr(e.message); }
  };

  return (
    <Dialog open={!!task} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{cur ? "编辑奖励任务" : "新建奖励任务"}</DialogTitle>
          <DialogDescription>配置门户展示的奖励活动;用户申领后需后台审核方可入账。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">标题</label>
            <Input value={form.title} onChange={(e) => set("title", e.target.value)} placeholder="如:给 Relay 点 Star" autoFocus />
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">说明(可选)</label>
            <Input value={form.description ?? ""} onChange={(e) => set("description", e.target.value)} placeholder="申领要求 / 提示" />
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">相关链接(可选)</label>
            <Input value={form.link_url ?? ""} onChange={(e) => set("link_url", e.target.value)} placeholder="如仓库地址" />
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">证明方式</label>
            <div className="flex flex-wrap gap-1 rounded-lg bg-muted p-0.5">
              {(Object.keys(EVIDENCE_LABEL) as EvidenceType[]).map((et) => (
                <button key={et} onClick={() => set("evidence_type", et)}
                  className={cn("rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
                    form.evidence_type === et ? "bg-background text-foreground shadow-sm" : "text-muted-foreground hover:text-foreground")}>
                  {EVIDENCE_LABEL[et]}
                </button>
              ))}
            </div>
          </div>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={form.variable} onChange={(e) => set("variable", e.target.checked)} />
            额度由管理员审核时评定(区间)
          </label>
          {form.variable ? (
            <div className="grid grid-cols-2 gap-2">
              <div>
                <label className="mb-1 block text-xs text-muted-foreground">额度下限</label>
                <Input type="number" value={form.reward_min} onChange={(e) => set("reward_min", Number(e.target.value))} />
              </div>
              <div>
                <label className="mb-1 block text-xs text-muted-foreground">额度上限</label>
                <Input type="number" value={form.reward_max} onChange={(e) => set("reward_max", Number(e.target.value))} />
              </div>
            </div>
          ) : (
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">固定额度 (tokens)</label>
              <Input type="number" value={form.reward_tokens} onChange={(e) => set("reward_tokens", Number(e.target.value))} />
            </div>
          )}
          <div className="grid grid-cols-2 gap-2">
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">排序(小在前)</label>
              <Input type="number" value={form.sort} onChange={(e) => set("sort", Number(e.target.value))} />
            </div>
            <label className="flex items-end gap-2 pb-2 text-sm">
              <input type="checkbox" checked={form.enabled} onChange={(e) => set("enabled", e.target.checked)} />
              启用(门户可见)
            </label>
          </div>
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>取消</Button>
          <Button onClick={submit}><Check className="h-4 w-4" />保存</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

const fmtCost = (n: number) => fmtMoney(n);

// 获取 provider 的可读名称(模块级:模型页与用量页共用);自定义显示名优先,否则按域名推断
const providerDisplayName = (p: { display_name?: string | null; base_url: string }) => {
  const dn = (p.display_name || "").trim();
  if (dn) return dn;
  const h = p.base_url.replace(/^https?:\/\//, "").split("/")[0];
  if (h.includes("deepseek")) return "DeepSeek";
  if (h.includes("openai")) return "OpenAI";
  if (h.includes("anthropic")) return "Anthropic";
  if (h.includes("dashscope")) return "通义千问";
  if (h.includes("bigmodel")) return "智谱 GLM";
  if (h.includes("moonshot")) return "Moonshot";
  if (h.includes("localhost") || h.includes("127.0.0.1")) return "本地服务";
  return h;
};

/** 用量分布单维度条形块(ECharts 横向条形图,top10,渐变+排名强调+条尾数值) */
function BreakdownBars({ title, rows, metric }: { title: string; rows: UsageBreakdownRow[]; metric: "tokens" | "cost" }) {
  const border = cssVar("--color-border", "#e4e4e7");
  const muted = cssVar("--color-muted-foreground", "#71717a");
  const val = (r: UsageBreakdownRow) => (metric === "cost" ? r.cost_usd : r.input_tokens + r.output_tokens);
  const compact = (v: number) => (v >= 1_000_000 ? `${(v / 1_000_000).toFixed(1)}M` : v >= 1_000 ? `${(v / 1_000).toFixed(0)}K` : String(Math.round(v)));
  // tokens=靛紫,费用=琥珀;浅→深横向渐变,第一名不透明强调,其余降透明度形成层次。
  const c = metric === "cost"
    ? { light: "#fcd34d", base: "#f59e0b" }
    : { light: "#a5b4fc", base: "#6366f1" };
  // 排序后反转:ECharts 类目轴自下而上,反转让第一名显示在最上面。
  const sorted = [...rows].sort((a, b) => val(b) - val(a));
  const option: EChartsCoreOption = {
    grid: { left: 8, right: 124, top: 10, bottom: 0, containLabel: true },
    tooltip: {
      trigger: "axis",
      axisPointer: { type: "shadow" },
      confine: true,
      formatter: (params: any) => {
        const p = Array.isArray(params) ? params[0] : params;
        const r = sorted[p.dataIndex];
        if (!r) return "";
        const v = metric === "cost" ? fmtCost(r.cost_usd) : `${(r.input_tokens + r.output_tokens).toLocaleString()} tokens`;
        return `<b>${escHtml(r.label)}</b><br/>${p.marker} ${v}<br/><span style="color:${muted}">${r.calls.toLocaleString()} 次调用 · 占 Top10 的 ${p.percent}%</span>`;
      },
    },
    xAxis: {
      type: "value", splitLine: { show: false },
      axisLabel: { show: false }, axisLine: { show: false }, axisTick: { show: false },
    },
    yAxis: {
      type: "category",
      data: [...sorted].reverse().map((r) => r.label),
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 11, width: 96, overflow: "truncate" },
    },
    series: [{
      type: "bar",
      data: [...sorted].reverse().map((r, i, arr) => ({
        value: metric === "cost" ? Number(r.cost_usd.toFixed(4)) : r.input_tokens + r.output_tokens,
        itemStyle: {
          // 声明式横向渐变(浅→深);Top1(数组末位)不透明强调,其余整体降透明度。
          color: {
            type: "linear", x: 0, y: 0, x2: 1, y2: 0,
            colorStops: [
              { offset: 0, color: c.light },
              { offset: 1, color: c.base },
            ],
          },
          opacity: i === arr.length - 1 ? 1 : 0.62,
          borderRadius: [0, 3, 3, 0],
        },
      })),
      barMaxWidth: 14,
      showBackground: true,
      backgroundStyle: { color: "rgba(113,113,122,0.08)", borderRadius: [0, 3, 3, 0] },
      // 条尾直显数值,无需悬停即可读数;完整明细在 tooltip。
      label: {
        show: true,
        position: "right",
        distance: 6,
        color: muted,
        fontSize: 11,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
        formatter: (p: any) => {
          const r = sorted[p.dataIndex];
          // 条尾直显数值并携带单位:tokens 模式带 "tokens",费用模式带 "$" 前缀。
          return r ? `${metric === "cost" ? "$" : ""}${compact(Number(p.value))}${metric === "tokens" ? " tokens" : ""} · ${r.calls.toLocaleString()}次` : "";
        },
      },
      emphasis: { itemStyle: { shadowBlur: 8, shadowColor: "rgba(99,102,241,0.35)", shadowOffsetX: 1 } },
    }],
  };
  return (
    <div className="min-w-0">
      <h4 className="text-xs font-medium text-muted-foreground">{title}</h4>
      {rows.length === 0 ? (
        <p className="mt-3 text-sm text-muted-foreground">暂无数据</p>
      ) : (
        <EChart option={option} height={Math.max(150, rows.length * 34 + 24)} />
      )}
    </div>
  );
}

/// 「全局用量」页:用量统计与请求链路合并为一个页面的两个 Tab(原先两处入口重复展示调用日志)。
function UsagePanel() {
  const [tab, setTab] = useState<"trend" | "detail">("trend");
  const tabBtn = (key: "trend" | "detail", label: string) => (
    <button
      key={key}
      onClick={() => setTab(key)}
      className={cn(
        "rounded-lg px-3.5 py-1.5 text-sm font-medium transition",
        tab === key ? "bg-indigo-600 text-white shadow" : "text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
      )}
    >
      {label}
    </button>
  );
  return (
    <div className="space-y-5">
      <div className="flex w-fit items-center gap-1 rounded-xl border border-slate-200 bg-white p-1 shadow-sm dark:border-slate-800 dark:bg-slate-900">
        {tabBtn("trend", "调用趋势")}
        {tabBtn("detail", "调用明细")}
      </div>
      {tab === "trend" ? (
        <div className="space-y-5">
          <UsageTrendCard />
          <UsageChartsBody />
        </div>
      ) : (
        <RequestLogPanel />
      )}
    </div>
  );
}

// 趋势时间范围预设:hours 传给后端;自定义时走 from_ts/to_ts。
const TREND_PRESETS: { key: "24h" | "7d" | "30d"; label: string; hours: number }[] = [
  { key: "24h", label: "近 24 小时", hours: 24 },
  { key: "7d", label: "近 7 天", hours: 24 * 7 },
  { key: "30d", label: "近 30 天", hours: 24 * 30 },
];

/** datetime-local 值 → unix 秒(本地时区语义)。 */
function localInputToTs(v: string): number | null {
  if (!v) return null;
  const t = new Date(v).getTime();
  return Number.isFinite(t) ? Math.floor(t / 1000) : null;
}

/**
 * 调用趋势卡:成功/失败堆叠柱(ECharts)。
 * 数据源 = 请求日志表全量历史(区别于内存指标的 48h 窗口),支持任意时间窗:
 * ≤48h 按小时分桶,>48h 按天分桶(按本地零点切)。
 */
function UsageTrendCard() {
  const [preset, setPreset] = useState<"24h" | "7d" | "30d" | "custom">("24h");
  // 自定义起止(datetime-local 本地值)
  const [fromVal, setFromVal] = useState("");
  const [toVal, setToVal] = useState("");
  const [points, setPoints] = useState<UsageTrendPoint[] | null>(null);
  const [bucketSecs, setBucketSecs] = useState(3600);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState("");

  // 请求参数:preset 直接给 hours;自定义要求起止都已填。
  const params = useMemo(() => {
    if (preset === "custom") {
      const from = localInputToTs(fromVal);
      const to = localInputToTs(toVal);
      if (from == null || to == null || to <= from) return null;
      return { fromTs: from, toTs: to };
    }
    return { hours: TREND_PRESETS.find((p) => p.key === preset)?.hours ?? 24 };
  }, [preset, fromVal, toVal]);

  useEffect(() => {
    if (!params) return;
    let cancelled = false;
    setLoading(true);
    setErr("");
    api
      .usageTrend(params)
      .then((r) => {
        if (cancelled) return;
        setPoints(r.points ?? []);
        setBucketSecs(r.bucket_secs);
      })
      .catch((e: any) => { if (!cancelled) setErr(e?.message || "加载失败"); })
      .finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, [params]);

  const series = points ?? [];
  const isDaily = bucketSecs >= 86400;
  // 天桶标签只显示日期;小时桶显示 月-日 时:00
  const label = (ts: number) =>
    new Date(ts * 1000).toLocaleString("zh-CN", isDaily
      ? { month: "2-digit", day: "2-digit" }
      : { month: "2-digit", day: "2-digit", hour: "2-digit", hour12: false });
  const has = series.some((p) => p.requests > 0);
  const option: EChartsCoreOption = {
    grid: { left: 2, right: 2, top: 28, bottom: 0, containLabel: true },
    legend: { top: 0, left: 0, itemWidth: 10, itemHeight: 10, textStyle: { fontSize: 11 } },
    tooltip: {
      trigger: "axis",
      confine: true,
      formatter: (p: any) => {
        const arr = Array.isArray(p) ? p : [p];
        const d = series[arr[0]?.dataIndex];
        if (!d) return "";
        const tok = d.input_tokens + d.output_tokens;
        return `${new Date(d.ts * 1000).toLocaleString("zh-CN", { month: "2-digit", day: "2-digit", hour: isDaily ? undefined : "2-digit", minute: isDaily ? undefined : "2-digit", hour12: false })}<br/>成功 <b>${d.success.toLocaleString()}</b> · 失败 <b>${d.failed.toLocaleString()}</b><br/>tokens <b>${tok.toLocaleString()}</b>(入 ${d.input_tokens.toLocaleString()} / 出 ${d.output_tokens.toLocaleString()})`;
      },
    },
    xAxis: { type: "category", data: series.map((p) => label(p.ts)), axisLabel: { fontSize: 10 } },
    yAxis: { type: "value", splitLine: { lineStyle: { type: "dashed" } } },
    series: [
      { name: "成功", type: "bar", stack: "t", data: series.map((p) => p.success), itemStyle: { color: "#10b981" }, barMaxWidth: isDaily ? 22 : 14 },
      { name: "失败", type: "bar", stack: "t", data: series.map((p) => p.failed), itemStyle: { color: "#f43f5e" }, barMaxWidth: isDaily ? 22 : 14 },
    ],
  };
  const rangeText = preset === "custom" && fromVal && toVal
    ? `${fromVal.replace("T", " ")} ~ ${toVal.replace("T", " ")}`
    : TREND_PRESETS.find((p) => p.key === preset)?.label ?? "";
  return (
    <Card>
      <CardHeader>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <CardTitle className="text-base">调用趋势</CardTitle>
            <CardDescription className="mt-0.5">
              {rangeText}{isDaily ? " · 按天" : " · 按小时"} · 数据源为调用日志全量历史
            </CardDescription>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <div className="inline-flex rounded-lg border border-input bg-card p-0.5 text-xs">
              {TREND_PRESETS.map((p) => (
                <button key={p.key} onClick={() => setPreset(p.key)}
                  className={cn("rounded-md px-3 py-1 transition-colors",
                    preset === p.key ? "bg-primary font-medium text-primary-foreground" : "text-muted-foreground hover:text-foreground")}>
                  {p.label}
                </button>
              ))}
              <button onClick={() => setPreset("custom")}
                className={cn("rounded-md px-3 py-1 transition-colors",
                  preset === "custom" ? "bg-primary font-medium text-primary-foreground" : "text-muted-foreground hover:text-foreground")}>
                自定义
              </button>
            </div>
            {preset === "custom" && (
              <div className="flex flex-wrap items-center gap-1.5 text-xs">
                <input type="datetime-local" value={fromVal} onChange={(e) => setFromVal(e.target.value)}
                  className="rounded-md border border-input bg-background px-2 py-1" />
                <span className="text-muted-foreground">至</span>
                <input type="datetime-local" value={toVal} onChange={(e) => setToVal(e.target.value)}
                  className="rounded-md border border-input bg-background px-2 py-1" />
                {(fromVal || toVal) && (
                  <button className="text-muted-foreground underline-offset-2 hover:underline"
                    onClick={() => { setFromVal(""); setToVal(""); }}>
                    清空
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      </CardHeader>
      <CardContent>
        {err ? (
          <p className="text-sm text-destructive">{err}</p>
        ) : loading && !points ? (
          <div className="h-[220px] animate-pulse rounded-md bg-muted/50" />
        ) : !has ? (
          <p className="text-sm text-muted-foreground">所选时间范围内暂无调用数据</p>
        ) : (
          <EChart option={option} height={220} />
        )}
      </CardContent>
    </Card>
  );
}

/** 用量分布图区:Top 10 维度分布(供应商/用户/模型/密钥)。明细统一在下方「调用日志」展示。 */
function UsageChartsBody() {
  const navigate = useNavigate();
  const [bd, setBd] = useState<UsageBreakdownResp | null>(null);
  const [metric, setMetric] = useState<"tokens" | "cost">("tokens");
  const [allModels, setAllModels] = useState<ModelRow[]>([]);
  useEffect(() => { api.usageBreakdown().then(setBd).catch(() => { /* 静默,下轮刷新重试 */ }); }, []);
  useEffect(() => { api.models().then((r) => setAllModels(r.data)).catch(() => { /* 静默 */ }); }, []);
  // ID → 友好名称映射(供应商 prov-xxx → 展示名;用户 UUID → 用户名),拉一次全量构建字典。
  const [provMap, setProvMap] = useState<Record<string, string>>({});
  const [userMap, setUserMap] = useState<Record<string, string>>({});
  useEffect(() => { api.providers(1, 200).then((r) => setProvMap(Object.fromEntries(r.data.map((p) => [p.name, providerDisplayName(p)])))).catch(() => { /* 静默 */ }); }, []);
  useEffect(() => { api.users(1, 200).then((r) => setUserMap(Object.fromEntries(r.data.map((u) => [u.id, u.display_name || u.username || u.id.slice(0, 8)])))).catch(() => { /* 静默 */ }); }, []);
  const unpricedCount = allModels.filter((m) => m.input_price == null || m.output_price == null).length;
  return (
    <div className="space-y-5">
      {unpricedCount > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/30 bg-amber-500/10 px-4 py-2.5 text-sm text-amber-700">
          <span className="flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            {unpricedCount} 个模型未设价；安全默认会过滤这些未定价路由，避免调用被记成 $0。请先设置输入/输出单价。
          </span>
          <button className="shrink-0 text-xs font-medium underline-offset-2 hover:underline" onClick={() => navigate("/models")}>去定价 →</button>
        </div>
      )}
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <CardTitle className="text-base">用量分布</CardTitle>
              <CardDescription className="mt-0.5">Top 10(费用为折算值)</CardDescription>
            </div>
            <div className="inline-flex rounded-lg border border-input bg-card p-0.5 text-xs">
              {([["tokens", "Tokens"], ["cost", "费用"]] as const).map(([v, label]) => (
                <button key={v} onClick={() => setMetric(v)}
                  className={cn("rounded-md px-3 py-1 transition-colors",
                    metric === v ? "bg-primary font-medium text-primary-foreground" : "text-muted-foreground hover:text-foreground")}>
                  {label}
                </button>
              ))}
            </div>
          </div>
        </CardHeader>
        <CardContent>
          <div className="grid gap-6 lg:grid-cols-2">
            <BreakdownBars title="按供应商" rows={(bd?.providers ?? []).map((r) => ({ ...r, label: provMap[r.label] ?? r.label }))} metric={metric} />
            <BreakdownBars title="按用户" rows={(bd?.users ?? []).map((r) => ({ ...r, label: userMap[r.label] ?? r.label }))} metric={metric} />
            <BreakdownBars title="按模型" rows={bd?.models ?? []} metric={metric} />
            <BreakdownBars title="按密钥" rows={(bd?.keys ?? []).map((r) => ({ ...r, label: r.label }))} metric={metric} />
          </div>
        </CardContent>
      </Card>
    </div>
  );
}

// ============================================================
// 语义缓存(命中率趋势 / 节省 tokens / 最近命中)
// ============================================================

function fmtTsShort(ts: number) {
  return new Date(ts * 1000).toLocaleString("zh-CN", {
    month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false,
  });
}

/** 缓存命中率趋势:每 5 分钟一桶,命中(绿)/未命中(灰)堆叠柱。 */
function CacheTrendChart({ trend }: { trend: CacheTrendPoint[] }) {
  const option: EChartsCoreOption = {
    grid: { left: 2, right: 2, top: 6, bottom: 0 },
    tooltip: {
      trigger: "axis",
      confine: true,
      formatter: (params: any) => {
        const p = Array.isArray(params) ? params[0] : params;
        const b = trend[p.dataIndex];
        if (!b) return "";
        return `${fmtTsShort(b.ts)}<br/>命中 <b>${b.hits.toLocaleString()}</b> · 未命中 <b>${b.misses.toLocaleString()}</b>`;
      },
    },
    xAxis: { type: "category", data: trend.map((b) => fmtTsShort(b.ts)), show: false },
    yAxis: { type: "value", show: false },
    series: [
      { name: "未命中", type: "bar", stack: "t", data: trend.map((b) => b.misses), itemStyle: { color: "#d4d4d8" }, barMaxWidth: 12 },
      { name: "命中", type: "bar", stack: "t", data: trend.map((b) => b.hits), itemStyle: { color: "#10b981" }, barMaxWidth: 12 },
    ],
  };
  return <EChart option={option} height={100} />;
}

function CachePanel() {
  const navigate = useNavigate();
  const [stats, setStats] = useState<CacheStatsResp | null>(null);
  const [hits, setHits] = useState<CacheHitRow[]>([]);
  const [emb, setEmb] = useState<EmbeddingSettingsResp | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  const load = async () => {
    setRefreshing(true);
    try {
      const [s, h, e] = await Promise.all([
        api.cacheStats(),
        api.cacheHits(50),
        api.embeddingSettings().catch(() => null),
      ]);
      setStats(s); setHits(h.hits); setEmb(e);
    } catch { /* 静默,下轮自动重试 */ } finally { setRefreshing(false); }
  };
  useEffect(() => { load(); }, []);
  useEffect(() => {
    const t = setInterval(load, 10000);
    return () => clearInterval(t);
  }, []);

  const total = (stats?.hits ?? 0) + (stats?.misses ?? 0);
  const ratePct = total > 0 ? Math.round((stats?.hit_rate ?? 0) * 1000) / 10 : 0;
  const trend = stats?.trend ?? [];

  return (
    <div className="space-y-5">
      <div className="grid gap-4 sm:grid-cols-3">
        <Card>
          <CardContent className="pt-5">
            <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <TrendingUp className="h-3.5 w-3.5" />缓存命中率
            </div>
            <div className="mono mt-1 text-2xl font-bold tracking-tight tabular-nums">
              {stats ? `${ratePct}%` : "…"}
            </div>
            <div className="mt-0.5 text-xs text-muted-foreground">
              命中 {fmtInt(stats?.hits ?? 0)} / 总请求 {fmtInt(total)}
            </div>
            <div className="mt-2 flex h-9 items-end gap-1">
              {trend.length > 0 ? (
                <CacheTrendChart trend={trend} />
              ) : (
                <div className="flex h-full w-full items-center justify-center text-[0.8rem] text-muted-foreground">暂无趋势数据</div>
              )}
            </div>
            <div className="mt-1 text-[0.75rem] text-muted-foreground">近 1 小时 · 每 5 分钟一桶(灰=未命中,绿=命中)</div>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="pt-5">
            <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <Zap className="h-3.5 w-3.5" />累计节省 tokens
            </div>
            <div className="mono mt-1 text-2xl font-bold tracking-tight text-emerald-600 tabular-nums">
              {stats ? fmtInt(stats.tokens_saved) : "…"}
            </div>
            <div className="mt-0.5 text-xs text-muted-foreground">命中即免费回放,不再计费</div>
            <div className="mt-2 space-y-1 text-xs text-muted-foreground">
              <div className="flex justify-between"><span>命中</span><span className="mono text-success">+{fmtInt(stats?.hits ?? 0)}</span></div>
              <div className="flex justify-between"><span>未命中(已回源)</span><span className="mono">{fmtInt(stats?.misses ?? 0)}</span></div>
            </div>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="pt-5">
            <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <Database className="h-3.5 w-3.5" />当前缓存条数
            </div>
            <div className="mono mt-1 text-2xl font-bold tracking-tight tabular-nums">
              {stats ? fmtInt(stats.entries) : "…"}
            </div>
            <div className="mt-0.5 text-xs text-muted-foreground">按 模型 + 供应商 隔离</div>
            <div className="mt-3 h-1.5 w-full overflow-hidden rounded-full bg-muted">
              <div className="h-full rounded-full bg-gradient-to-r from-indigo-500 to-violet-500 transition-[width] duration-300"
                style={{ width: `${Math.min(100, ((stats?.entries ?? 0) / 2048) * 100).toFixed(1)}%` }} />
            </div>
            <div className="mt-1 text-[0.75rem] text-muted-foreground">容量上限 2048 条,超限淘汰最旧</div>
          </CardContent>
        </Card>
      </div>

      {emb && (!emb.enabled || !emb.has_key) && (
        <div className="flex flex-col gap-3 rounded-xl border border-indigo-500/20 bg-gradient-to-r from-indigo-500/10 via-indigo-500/5 to-transparent px-5 py-4 sm:flex-row sm:items-center sm:justify-between">
          <div className="flex items-start gap-3">
            <div className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-indigo-500/15 text-indigo-600">
              <Sparkles className="h-4 w-4" />
            </div>
            <div>
              <p className="text-sm font-medium">升级为语义级缓存命中</p>
              <p className="mt-0.5 text-xs text-muted-foreground">
                当前仅相同请求可精确命中。配置一个 OpenAI 兼容的 embedding 供应商后,意思相近的请求也能免费回放。
              </p>
            </div>
          </div>
          <Button size="sm" variant="outline"
            className="shrink-0 border-indigo-500/40 text-indigo-600 hover:bg-indigo-500/10 hover:text-indigo-600"
            onClick={() => navigate("/settings?tab=engine")}>
            配置 embedding 供应商<ExternalLink className="h-3.5 w-3.5" />
          </Button>
        </div>
      )}

      <Card>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">最近命中({hits.length})</CardTitle>
            <div className="flex items-center gap-2">
              <Button variant="outline" size="sm" onClick={load} disabled={refreshing}>
                <RefreshCw className={cn("h-4 w-4", refreshing && "animate-spin")} />刷新
              </Button>
              <Button variant="outline" size="sm" className="text-destructive hover:text-destructive"
                onClick={() => setConfirm({
                  title: "清空语义缓存?",
                  desc: "所有已缓存响应将被删除,后续请求重新回源并计费。",
                  action: async () => { await api.clearCache(); load(); },
                })}>
                <Trash2 className="h-4 w-4" />清空缓存
              </Button>
            </div>
          </div>
        </CardHeader>
        <CardContent>
          {hits.length === 0 ? (
            <p className="text-sm text-muted-foreground">暂无命中记录 — 缓存命中后会出现在这里(每 10 秒自动刷新)。</p>
          ) : (
            <Table>
              <TableHeader><TableRow><TableHead>时间</TableHead><TableHead>命中类型</TableHead><TableHead>相似度</TableHead><TableHead>模型</TableHead><TableHead>供应商</TableHead><TableHead className="text-right">节省 tokens</TableHead></TableRow></TableHeader>
              <TableBody>
                {hits.map((h) => (
                  <TableRow key={h.id}>
                    <TableCell className="mono text-xs text-muted-foreground">{fmtTsShort(h.ts)}</TableCell>
                    <TableCell>
                      {h.hit_type === "exact" ? (
                        <Badge variant="success" className="text-[0.75rem]">精确</Badge>
                      ) : (
                        <Badge className="bg-indigo-500/10 text-indigo-600 ring-1 ring-indigo-500/20 text-[0.75rem]">语义</Badge>
                      )}
                    </TableCell>
                    <TableCell className="mono text-xs">
                      {h.hit_type === "semantic" && h.similarity != null ? (
                        <span className="text-indigo-600">{(h.similarity * 100).toFixed(1)}%</span>
                      ) : (
                        <span className="text-muted-foreground">—</span>
                      )}
                    </TableCell>
                    <TableCell className="mono">{h.model}</TableCell>
                    <TableCell>{h.provider}</TableCell>
                    <TableCell className="mono text-right text-emerald-600">+{fmtInt(h.tokens_saved)}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
    </div>
  );
}

const PORT_OPTIONS = [
  { port: 465, label: "465 (SSL / 隐式 TLS)" },
  { port: 587, label: "587 (STARTTLS)" },
  { port: 25, label: "25 (STARTTLS)" },
];

type SettingsTabKey = "base" | "comm" | "engine" | "admin";
const SETTINGS_TABS: { key: SettingsTabKey; label: string }[] = [
  { key: "base", label: "通用与限额" },
  { key: "comm", label: "通信与门户" },
  { key: "engine", label: "转发与缓存" },
  { key: "admin", label: "管理员" },
];

function SettingsPanel() {
  const [host, setHost] = useState("");
  const [port, setPort] = useState(465);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [from, setFrom] = useState("");
  const [hasPassword, setHasPassword] = useState(false);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [testTo, setTestTo] = useState("");
  const [testing, setTesting] = useState<null | "loading" | { ok: boolean; msg: string }>(null);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  // 容错与降级
  const [fbEnabled, setFbEnabled] = useState(true);
  const [fbMaxRetries, setFbMaxRetries] = useState(5);
  const [fbSaving, setFbSaving] = useState(false);
  const [fbNote, setFbNote] = useState("");
  const [fbErr, setFbErr] = useState("");
  // 上游熔断
  const [brFails, setBrFails] = useState(3);
  const [brWindow, setBrWindow] = useState(30);
  const [brProbe, setBrProbe] = useState(30);
  const [brSaving, setBrSaving] = useState(false);
  const [brNote, setBrNote] = useState("");
  const [brErr, setBrErr] = useState("");
  // 语义缓存
  const [cacheEnabled, setCacheEnabled] = useState(true);
  const [cacheTtl, setCacheTtl] = useState(3600);
  const [cacheThreshold, setCacheThreshold] = useState(0.8);
  const [cacheMultiTurn, setCacheMultiTurn] = useState(3);
  const [cacheBilling, setCacheBilling] = useState(0);
  const [cacheSaving, setCacheSaving] = useState(false);
  const [cacheNote, setCacheNote] = useState("");
  const [cacheErr, setCacheErr] = useState("");
  // L2 语义向量(embedding 供应商)
  const [embEnabled, setEmbEnabled] = useState(false);
  const [embBaseUrl, setEmbBaseUrl] = useState("");
  const [embModel, setEmbModel] = useState("");
  const [embKey, setEmbKey] = useState("");
  const [embHasKey, setEmbHasKey] = useState(false);
  const [embSaving, setEmbSaving] = useState(false);
  const [embNote, setEmbNote] = useState("");
  const [embErr, setEmbErr] = useState("");
  const [embTesting, setEmbTesting] = useState<null | "loading" | { ok: boolean; msg: string }>(null);
  // 日志(预览与保留)
  const [logPreview, setLogPreview] = useState(8192);
  const [logRetention, setLogRetention] = useState(30);
  const [logSaving, setLogSaving] = useState(false);
  const [logNote, setLogNote] = useState("");
  const [logErr, setLogErr] = useState("");
  // 请求链路存储后端(sqlite | elasticsearch,切换后需重启生效)
  const [logStore, setLogStore] = useState("sqlite");
  const [esUrl, setEsUrl] = useState("");
  const [esPrefix, setEsPrefix] = useState("");
  const [esUsername, setEsUsername] = useState("");
  const [esPassword, setEsPassword] = useState("");
  const [esHasPassword, setEsHasPassword] = useState(false);
  // ES 测试连接:loading 中 / 结果(ok+摘要 或 err 文案)
  const [esTesting, setEsTesting] = useState<null | "loading" | { ok: boolean; msg: string }>(null);
  // 全局默认限额(用户/用户组未显式配置时生效)
  const [defConcurrency, setDefConcurrency] = useState(16);
  const [defRpm, setDefRpm] = useState(0);
  const [defTpm, setDefTpm] = useState(0);
  const [defSaving, setDefSaving] = useState(false);
  const [defNote, setDefNote] = useState("");
  const [defErr, setDefErr] = useState("");
  // 计费显示(币种仅影响前端展示单位)
  const [billCurrency, setBillCurrency] = useState<"usd" | "cny">("usd");
  const [billRate, setBillRate] = useState(7.2);
  const [billSaving, setBillSaving] = useState(false);
  const [billNote, setBillNote] = useState("");
  const [billErr, setBillErr] = useState("");
  // 设置页 Tab 分组:卡片较多,按心智模型归组展示。
  // 支持 ?tab=engine 直达指定分页:缓存统计页的「配置 embedding 供应商」按钮需要
  // 落在「转发与缓存」分页上,否则用户还得自己再点一次 Tab。
  const [settingsParams] = useSearchParams();
  const initialTab = (): SettingsTabKey => {
    const t = settingsParams.get("tab");
    return t === "comm" || t === "engine" || t === "admin" ? t : "base";
  };
  const [settingsTab, setSettingsTab] = useState<SettingsTabKey>(initialTab);
  // 门户设置
  const [portalRewards, setPortalRewards] = useState(false);
  const [portalRegistration, setPortalRegistration] = useState(false);
  const [portalPhone, setPortalPhone] = useState(false);
  const [portalKeyApproval, setPortalKeyApproval] = useState(false);
  const [portalSaving, setPortalSaving] = useState(false);
  const [portalNote, setPortalNote] = useState("");
  const [portalErr, setPortalErr] = useState("");
  // GitHub OAuth App 快捷登录
  const [goEnabled, setGoEnabled] = useState(false);
  const [goClientId, setGoClientId] = useState("");
  const [goRedirect, setGoRedirect] = useState("");
  const [goSecret, setGoSecret] = useState("");
  const [goHasSecret, setGoHasSecret] = useState(false);
  const [goReady, setGoReady] = useState(false);
  const [goSaving, setGoSaving] = useState(false);
  const [goNote, setGoNote] = useState("");
  const [goErr, setGoErr] = useState("");
  // 管理员专属 Key
  const [admKeys, setAdmKeys] = useState<AdminApiKeyRow[]>([]);
  const [admKeyDlgOpen, setAdmKeyDlgOpen] = useState(false);
  const [admKeyName, setAdmKeyName] = useState("");
  const [admKeyCreating, setAdmKeyCreating] = useState(false);
  const [admKeyResult, setAdmKeyResult] = useState<{ key: string } | null>(null);
  const [admKeyCopied, setAdmKeyCopied] = useState(false);
  const [admKeyConfirm, setAdmKeyConfirm] = useState<Confirm | null>(null);
  const [admKeyErr, setAdmKeyErr] = useState("");
  // 短信网关
  const [smsUrl, setSmsUrl] = useState("");
  const [smsMethod, setSmsMethod] = useState("POST");
  const [smsBody, setSmsBody] = useState("");
  const [smsHeaders, setSmsHeaders] = useState("");
  const [smsHasHeaders, setSmsHasHeaders] = useState(false);
  const [smsDev, setSmsDev] = useState(true);
  const [smsSaving, setSmsSaving] = useState(false);
  const [smsNote, setSmsNote] = useState("");
  const [smsErr, setSmsErr] = useState("");
  const [smsTestOpen, setSmsTestOpen] = useState(false);
  const [smsTestPhone, setSmsTestPhone] = useState("");
  const [smsTesting, setSmsTesting] = useState<null | "loading" | { ok: boolean; msg: string }>(null);
  // 管理员账号(后台改密,即时生效)
  const [admOld, setAdmOld] = useState("");
  const [admNew, setAdmNew] = useState("");
  const [admConfirm, setAdmConfirm] = useState("");
  const [admSaving, setAdmSaving] = useState(false);
  const [admNote, setAdmNote] = useState("");
  const [admErr, setAdmErr] = useState("");
  const saveAdminPassword = async () => {
    setAdmErr(""); setAdmNote("");
    if (admNew.length < 8) { setAdmErr("新密码至少 8 位"); return; }
    if (admNew !== admConfirm) { setAdmErr("两次输入的新密码不一致"); return; }
    setAdmSaving(true);
    try {
      await api.changeAdminPassword(admOld, admNew);
      setAdmOld(""); setAdmNew(""); setAdmConfirm("");
      setAdmNote("已修改,即时生效;下次登录请使用新密码。");
    } catch (e: any) { setAdmErr(e.message); } finally { setAdmSaving(false); }
  };
  // 软件更新
  const [version, setVersion] = useState("");
  const [updateInfo, setUpdateInfo] = useState<{ current: string; latest: string | null; has_update: boolean; release_url?: string; error?: string } | null>(null);
  const [updateChecking, setUpdateChecking] = useState(false);
  const checkUpdate = async () => {
    setUpdateChecking(true);
    try { setUpdateInfo(await api.versionCheck()); }
    catch (e: any) { setUpdateInfo({ current: version, latest: null, has_update: false, error: e?.message || "检查更新失败,请稍后重试" }); }
    finally { setUpdateChecking(false); }
  };
  useEffect(() => { healthz().then((h) => setVersion(h.version)).catch(() => {}); }, []);

  // 各设置卡的加载结果:未成功加载时禁用该卡「保存」,避免把前端硬编码默认值当成用户配置回写服务器。
  const [loaded, setLoaded] = useState<Record<string, boolean>>({});
  const markLoaded = (k: string, ok: boolean) => setLoaded((m) => ({ ...m, [k]: ok }));

  const load = async () => {
    setLoading(true);
    try {
      const r = await api.emailSettings();
      setHost(r.smtp_host ?? ""); setPort(r.smtp_port || 465);
      setUsername(r.username ?? ""); setFrom(r.from ?? "");
      setHasPassword(r.has_password); setPassword(""); setErr(""); setNote("");
      markLoaded("email", true);
    } catch (e: any) { setErr(e.message); markLoaded("email", false); } finally { setLoading(false); }
  };
  useEffect(() => { load(); }, []);

  // 并行加载本面板的 7 张非邮箱设置卡。每张卡显式记录「是否加载成功」,
  // 加载失败时保留默认值展示但禁用该卡「保存」,避免把前端硬编码默认值回写服务器。
  const loadAll = async () => {
    api.fallbackSettings()
      .then((r) => { setFbEnabled(r.fallback_enabled); setFbMaxRetries(r.max_retries); setFbErr(""); markLoaded("fallback", true); })
      .catch((e: any) => { setFbErr(e?.message || "加载失败"); markLoaded("fallback", false); });
    api.breakerSettings()
      .then((r) => { setBrFails(r.fail_threshold); setBrWindow(r.open_window_secs); setBrProbe(r.probe_window_secs); setBrErr(""); markLoaded("breaker", true); })
      .catch((e: any) => { setBrErr(e?.message || "加载失败"); markLoaded("breaker", false); });
    api.cacheSettings()
      .then((r) => {
        setCacheEnabled(r.enabled); setCacheTtl(r.ttl_secs);
        setCacheThreshold(r.similarity_threshold); setCacheMultiTurn(r.multi_turn_max);
        setCacheBilling(r.billing_ratio ?? 0);
        setCacheErr(""); markLoaded("cache", true);
      })
      .catch((e: any) => { setCacheErr(e?.message || "加载失败"); markLoaded("cache", false); });
    api.embeddingSettings()
      .then((r) => {
        setEmbEnabled(r.enabled); setEmbBaseUrl(r.base_url); setEmbModel(r.model);
        setEmbHasKey(r.has_key); setEmbKey("");
        setEmbErr(""); markLoaded("embedding", true);
      })
      .catch((e: any) => { setEmbErr(e?.message || "加载失败"); markLoaded("embedding", false); });
    api.loggingSettings()
      .then((r) => {
        setLogPreview(r.body_preview_max_bytes); setLogRetention(r.retention_days);
        setLogStore(r.store || "sqlite");
        setEsUrl(r.elasticsearch_url ?? ""); setEsPrefix(r.elasticsearch_index_prefix ?? "");
        setEsUsername(r.elasticsearch_username ?? ""); setEsHasPassword(!!r.has_password); setEsPassword("");
        setLogErr(""); markLoaded("logging", true);
      })
      .catch((e: any) => { setLogErr(e?.message || "加载失败"); markLoaded("logging", false); });
    api.defaultsSettings()
      .then((r) => { setDefConcurrency(r.concurrency_limit); setDefRpm(r.rpm_limit); setDefTpm(r.tpm_limit); setDefErr(""); markLoaded("defaults", true); })
      .catch((e: any) => { setDefErr(e?.message || "加载失败"); markLoaded("defaults", false); });
    api.billingSettings()
      .then((r) => { setBillCurrency(r.currency); setBillRate(r.cny_rate); setBillErr(""); markLoaded("billing", true); })
      .catch((e: any) => { setBillErr(e?.message || "加载失败"); markLoaded("billing", false); });
    api.portalSettings()
      .then((r) => {
        setPortalRewards(r.rewards_enabled);
        setPortalRegistration(r.registration_enabled ?? false);
        setPortalPhone(r.phone_register_enabled ?? false);
        setPortalKeyApproval(r.key_approval_required ?? false);
        setPortalErr(""); markLoaded("portal", true);
      })
      .catch((e: any) => { setPortalErr(e?.message || "加载失败"); markLoaded("portal", false); });
    api.githubOAuthSettings()
      .then((r) => {
        setGoEnabled(r.enabled); setGoClientId(r.client_id); setGoRedirect(r.redirect_uri);
        setGoHasSecret(r.has_secret); setGoReady(r.ready); setGoSecret(""); setGoErr(""); markLoaded("githubOAuth", true);
      })
      .catch((e: any) => { setGoErr(e?.message || "加载失败"); markLoaded("githubOAuth", false); });
    api.adminKeys()
      .then((r) => { setAdmKeys(r.data); markLoaded("admKeys", true); })
      .catch(() => { markLoaded("admKeys", false); });
    api.getSmsSettings()
      .then((r) => {
        setSmsUrl(r.gateway_url ?? ""); setSmsMethod(r.gateway_method || "POST");
        setSmsBody(r.gateway_body ?? ""); setSmsHeaders("");
        setSmsHasHeaders(!!r.has_headers); setSmsDev(!!r.dev);
        setSmsErr(""); markLoaded("sms", true);
      })
      .catch((e: any) => { setSmsErr(e?.message || "加载失败"); markLoaded("sms", false); });
  };
  useEffect(() => { loadAll(); }, []);

  const enabled = host.trim().length > 0;
  const sel = "h-9 w-full rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring";

  const save = async () => {
    setErr(""); setNote(""); setSaving(true);
    try {
      const body: any = {
        smtp_host: host.trim(), smtp_port: port,
        username: username.trim(), from: from.trim(),
      };
      if (password) body.password = password;
      await api.saveEmailSettings(body);
      setHasPassword(!!password || hasPassword);
      setPassword("");
      setNote("已保存,即时生效。");
    } catch (e: any) { setErr(e.message); } finally { setSaving(false); }
  };

  const runTest = async () => {
    setErr(""); setNote(""); setTesting("loading");
    try {
      const body: any = {
        smtp_host: host.trim(), smtp_port: port,
        username: username.trim(), from: from.trim(), test_to: testTo.trim(),
      };
      if (password) body.password = password;
      const r = await api.testEmail(body);
      setTesting(r.ok ? { ok: true, msg: "发送成功,请到收件箱(及垃圾箱)确认。" } : { ok: false, msg: r.error || "失败" });
    } catch (e: any) {
      setTesting({ ok: false, msg: e.message });
    }
  };

  const saveFallback = async () => {
    setFbErr(""); setFbNote("");
    if (fbMaxRetries > 100) { setFbErr("最多尝试候选数不能超过 100"); return; }
    setFbSaving(true);
    try {
      await api.saveFallbackSettings({ fallback_enabled: fbEnabled, max_retries: fbMaxRetries });
      setFbNote(fbEnabled ? "已保存,即时生效。" : "已保存:降级已关闭,仅使用首个候选。");
    } catch (e: any) {
      setFbErr(e.message);
    } finally { setFbSaving(false); }
  };

  const saveBreaker = async () => {
    setBrErr(""); setBrNote("");
    if (brFails < 1 || brFails > 50) { setBrErr("熔断阈值须在 1-50 之间"); return; }
    if (brWindow < 1 || brWindow > 3600 || brProbe < 1 || brProbe > 3600) { setBrErr("熔断窗/探活超时须在 1-3600 秒之间"); return; }
    setBrSaving(true);
    try {
      await api.saveBreakerSettings({ fail_threshold: brFails, open_window_secs: brWindow, probe_window_secs: brProbe });
      setBrNote("已保存,下一次请求即生效(熔断器计数保留)。");
    } catch (e: any) {
      setBrErr(e.message);
    } finally { setBrSaving(false); }
  };

  const saveCache = async () => {
    setCacheErr(""); setCacheNote("");
    if (cacheTtl < 1 || cacheTtl > 604800) { setCacheErr("TTL 需在 1~604800 秒(7 天)之间"); return; }
    if (cacheBilling < 0 || cacheBilling > 1) { setCacheErr("命中计费折扣率需在 0.0~1.0 之间"); return; }
    setCacheSaving(true);
    try {
      await api.saveCacheSettings({
        enabled: cacheEnabled,
        ttl_secs: Math.floor(cacheTtl),
        similarity_threshold: cacheThreshold,
        multi_turn_max: cacheMultiTurn,
        billing_ratio: cacheBilling,
      });
      setCacheNote(cacheEnabled ? "已保存,即时生效。" : "已保存:缓存已关闭,所有请求直接回源。");
    } catch (e: any) {
      setCacheErr(e.message);
    } finally { setCacheSaving(false); }
  };

  const saveEmbedding = async () => {
    setEmbErr(""); setEmbNote("");
    if (embEnabled) {
      if (!embBaseUrl.trim()) { setEmbErr("开启语义向量需填写 API 基础地址"); return; }
      if (!embModel.trim()) { setEmbErr("开启语义向量需填写模型名"); return; }
    }
    setEmbSaving(true);
    try {
      const body: any = { enabled: embEnabled, base_url: embBaseUrl.trim(), model: embModel.trim() };
      if (embKey) body.api_key = embKey;
      await api.saveEmbeddingSettings(body);
      setEmbHasKey(!!embKey || embHasKey);
      setEmbKey("");
      setEmbNote(embEnabled ? "已保存,即时生效。" : "已保存:语义向量已关闭,仅精确哈希命中。");
    } catch (e: any) {
      setEmbErr(e.message);
    } finally { setEmbSaving(false); }
  };

  const testEmbeddingConn = async () => {
    setEmbErr(""); setEmbNote(""); setEmbTesting("loading");
    try {
      const body: any = { enabled: embEnabled, base_url: embBaseUrl.trim(), model: embModel.trim() };
      if (embKey) body.api_key = embKey;
      const r = await api.testEmbedding(body);
      setEmbTesting(r.ok ? { ok: true, msg: `连通成功,向量维度 ${r.dim}。` } : { ok: false, msg: r.error || "失败" });
    } catch (e: any) {
      setEmbTesting({ ok: false, msg: e.message });
    }
  };

  // 测试 ES 连通性:用当前表单值(空密码回退已存),请求 /_cluster/health。
  const testEs = async () => {
    setEsTesting("loading");
    try {
      const body: any = {
        elasticsearch_url: esUrl.trim(),
        elasticsearch_index_prefix: esPrefix.trim(),
        elasticsearch_username: esUsername.trim(),
      };
      if (esPassword) body.elasticsearch_password = esPassword;
      const r = await api.testEsConnection(body);
      setEsTesting(r.ok
        ? { ok: true, msg: `连接成功 · ${r.latency_ms}ms · 集群 ${r.cluster_name || "?"}(${r.health || "?"})` }
        : { ok: false, msg: r.error || "连接失败" });
    } catch (e: any) {
      setEsTesting({ ok: false, msg: e.message });
    }
  };

  const saveLogging = async () => {
    setLogErr(""); setLogNote("");
    if (logPreview < 0 || logPreview > 1048576) { setLogErr("预览上限需在 0~1048576 字节(1MB)之间"); return; }
    if (logRetention < 0 || logRetention > 365) { setLogErr("保留天数需在 0~365 之间(0=永久)"); return; }
    const storeChanged = logStore !== "sqlite";
    if (storeChanged && !esUrl.trim()) { setLogErr("启用 Elasticsearch 存储需填写连接地址"); return; }
    setLogSaving(true);
    try {
      const body: any = {
        body_preview_max_bytes: Math.floor(logPreview),
        retention_days: Math.floor(logRetention),
        store: logStore,
        elasticsearch_url: esUrl.trim(),
        elasticsearch_index_prefix: esPrefix.trim(),
        elasticsearch_username: esUsername.trim(),
      };
      if (esPassword) body.elasticsearch_password = esPassword; // 留空 = 保持已存密码
      await api.saveLoggingSettings(body);
      setEsHasPassword(!!esPassword || esHasPassword);
      setEsPassword("");
      setLogNote(storeChanged ? "已保存。存储后端在启动时构建,重启服务后切换生效。" : "已保存,即时生效。");
    } catch (e: any) {
      setLogErr(e.message);
    } finally { setLogSaving(false); }
  };

  const saveDefaults = async () => {
    setDefErr(""); setDefNote("");
    if (defConcurrency < 0 || defRpm < 0 || defTpm < 0) { setDefErr("限额不能为负数(0 = 不限)"); return; }
    setDefSaving(true);
    try {
      await api.saveDefaultsSettings({ concurrency_limit: Math.floor(defConcurrency), rpm_limit: Math.floor(defRpm), tpm_limit: Math.floor(defTpm) });
      setDefNote("已保存,即时生效:未显式配置限额的用户/用户组已按新默认值重算。");
    } catch (e: any) {
      setDefErr(e.message);
    } finally { setDefSaving(false); }
  };

  const saveBilling = async () => {
    setBillErr(""); setBillNote("");
    if (!(billRate > 0 && billRate < 1000)) { setBillErr("汇率需在 0~1000 之间"); return; }
    setBillSaving(true);
    try {
      await api.saveBillingSettings({ currency: billCurrency, cny_rate: billRate });
      setCurrencyPrefs(billCurrency, billRate);
      setBillNote("已保存,各页面费用展示单位即时切换。");
    } catch (e: any) {
      setBillErr(e.message);
    } finally { setBillSaving(false); }
  };

  const savePortal = async () => {
    setPortalErr(""); setPortalNote("");
    setPortalSaving(true);
    try {
      await api.savePortalSettings({ rewards_enabled: portalRewards, registration_enabled: portalRegistration, phone_register_enabled: portalPhone, key_approval_required: portalKeyApproval });
      setPortalNote("已保存,即时生效。");
    } catch (e: any) {
      setPortalErr(e.message);
    } finally { setPortalSaving(false); }
  };

  const saveGithubOAuth = async () => {
    setGoErr(""); setGoNote(""); setGoSaving(true);
    try {
      const body: { enabled: boolean; client_id: string; client_secret?: string; redirect_uri: string } = {
        enabled: goEnabled, client_id: goClientId.trim(), redirect_uri: goRedirect.trim(),
      };
      if (goSecret.trim()) body.client_secret = goSecret.trim();
      const r = await api.saveGithubOAuthSettings(body);
      setGoHasSecret(goHasSecret || !!goSecret.trim()); setGoReady(r.ready); setGoSecret("");
      setGoNote(r.ready ? "已保存并即时生效，登录页已显示 GitHub 登录入口。" : "已保存；配置完整并启用后登录页才显示入口。");
    } catch (e: any) { setGoErr(e.message || "保存失败"); } finally { setGoSaving(false); }
  };

  const loadAdminKeys = () => { api.adminKeys().then((r) => setAdmKeys(r.data)).catch(() => {}); };
  const createAdminKey = async () => {
    setAdmKeyErr(""); setAdmKeyCreating(true);
    try {
      const r = await api.createAdminKey(admKeyName.trim());
      setAdmKeyDlgOpen(false); setAdmKeyName("");
      setAdmKeyCopied(false); setAdmKeyResult({ key: r.key });
      loadAdminKeys();
    } catch (e: any) { setAdmKeyErr(e.message); } finally { setAdmKeyCreating(false); }
  };
  const revokeAdminKey = (k: AdminApiKeyRow) => setAdmKeyConfirm({
    title: `吊销密钥「${k.name}」?`,
    desc: "该 Key 将立即失效,使用它的脚本/自动化会中断。",
    confirmLabel: "吊销",
    action: async () => { await api.revokeAdminKey(k.id); loadAdminKeys(); },
  });

  const saveSms = async () => {
    setSmsErr(""); setSmsNote("");
    const url = smsUrl.trim();
    if (url) {
      try {
        const u = new URL(url);
        if (u.protocol !== "http:" && u.protocol !== "https:") throw new Error();
      } catch { setSmsErr("网关地址必须是合法的 http(s) URL"); return; }
      if (!smsBody.trim()) { setSmsErr("配置了网关地址时,请求体模板必填"); return; }
      if (!smsBody.includes("{phone}") || !smsBody.includes("{code}")) { setSmsErr("请求体模板必须包含 {phone} 与 {code} 占位符"); return; }
    }
    const headers = smsHeaders.trim();
    if (headers) {
      try {
        const v = JSON.parse(headers);
        if (!v || typeof v !== "object" || Array.isArray(v)) throw new Error();
      } catch { setSmsErr("请求头必须是 JSON 对象字符串,如 {\"Authorization\":\"APPCODE xxx\"}"); return; }
    }
    setSmsSaving(true);
    try {
      const body: any = { gateway_url: url, gateway_method: smsMethod, gateway_body: smsBody };
      if (headers) body.gateway_headers = headers; // 留空不传 = 保持后端已存值;传 "{}" = 清除自定义头
      await api.saveSmsSettings(body);
      // 保存成功后重新拉取回填,dev/has_headers 以服务端为准
      const fresh = await api.getSmsSettings();
      setSmsUrl(fresh.gateway_url ?? ""); setSmsMethod(fresh.gateway_method || "POST"); setSmsBody(fresh.gateway_body ?? "");
      setSmsHeaders(""); setSmsHasHeaders(!!fresh.has_headers); setSmsDev(!!fresh.dev);
      setSmsNote("已保存,即时生效。");
    } catch (e: any) {
      setSmsErr(e.message);
    } finally { setSmsSaving(false); }
  };

  const openSmsTest = () => {
    if (smsDev) { setSmsErr(""); setSmsNote("未配置短信网关,当前为开发模式:验证码将随注册响应回显,无需发送测试短信。"); return; }
    setSmsTestPhone(""); setSmsTesting(null);
    setSmsTestOpen(true);
  };

  const runSmsTest = async () => {
    setSmsTesting("loading");
    try {
      const r = await api.testSmsSettings(smsTestPhone.trim());
      setSmsTesting({ ok: true, msg: r.message || "测试短信已提交网关。" });
    } catch (e: any) {
      setSmsTesting({ ok: false, msg: e.message || "发送失败" });
    }
  };

  // 加载失败的设置卡清单:展示提示并禁用对应「保存」,避免默认值回写。
  const failedCards = Object.entries(loaded).filter(([, ok]) => !ok).map(([k]) => k);
  const cardLabel: Record<string, string> = {
    email: "邮箱配置", fallback: "降级配置", breaker: "熔断配置", cache: "语义缓存", embedding: "语义向量",
    logging: "日志策略", portal: "门户设置", admKeys: "管理员密钥", sms: "短信网关",
    defaults: "全局默认限额", billing: "费用显示",
  };
  const retryAll = () => { load(); loadAll(); };
  // Tab 内的卡片显隐:未命中当前 Tab 的卡片隐藏(DOM 保留,切换零开销)。
  const tabCls = (t: SettingsTabKey) => cn(settingsTab === t ? "" : "hidden");

  return (
    <div className="space-y-5">
      {/* 顶部 Tab:卡片较多,按「通用/通信/转发/管理员」归组,避免长页滚动找卡。 */}
      <div className="flex flex-wrap items-center gap-1 rounded-xl border border-border bg-card p-1">
        {SETTINGS_TABS.map((t) => (
          <button key={t.key} onClick={() => setSettingsTab(t.key)}
            className={cn("rounded-lg px-4 py-1.5 text-sm transition-colors",
              settingsTab === t.key ? "bg-primary font-medium text-primary-foreground" : "text-muted-foreground hover:bg-muted hover:text-foreground")}>
            {t.label}
          </button>
        ))}
      </div>
      {failedCards.length > 0 && (
        <div className="flex flex-wrap items-center gap-3 rounded-lg border border-destructive/40 bg-destructive/5 px-4 py-3 text-sm">
          <span className="text-destructive">
            以下设置卡加载失败，为避免把未加载的默认值覆盖到服务器，已禁用其「保存」：{failedCards.map((k) => cardLabel[k] || k).join("、")}。
          </span>
          <Button variant="outline" size="sm" onClick={retryAll}>重试加载</Button>
        </div>
      )}

      {/* 全局默认限额:用户未显式配置、用户组也未配置时生效(即「继承全局」的值)。 */}
      <Card className={tabCls("base")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">全局默认限额</CardTitle>
            <Badge variant="muted">并发 {defConcurrency} · RPM {defRpm || "不限"} · TPM {defTpm || "不限"}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <p className="text-xs text-muted-foreground">
            用户与用户组都未显式配置时的兜底限额(0 = 不限)。保存后对所有「继承全局」的在线用户即时重算;
            用户门户概览里的「并发 x/16」就来自这里的并发默认值。
          </p>
          <div className="grid gap-3 sm:grid-cols-3">
            <div><label className="mb-1 block text-xs text-muted-foreground">并发上限(0=不限)</label>
              <Input type="number" min={0} value={defConcurrency} onChange={(e) => setDefConcurrency(Number(e.target.value))} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">RPM · 次/分(0=不限)</label>
              <Input type="number" min={0} value={defRpm} onChange={(e) => setDefRpm(Number(e.target.value))} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">TPM · tokens/分(0=不限)</label>
              <Input type="number" min={0} value={defTpm} onChange={(e) => setDefTpm(Number(e.target.value))} /></div>
          </div>
          <div className="flex flex-wrap items-center gap-3 border-t pt-4">
            <Button onClick={saveDefaults} disabled={defSaving || !loaded.defaults}>{defSaving ? "保存中…" : "保存配置"}</Button>
            {defNote && <span className="text-xs text-success">{defNote}</span>}
            {defErr && <span className="text-xs text-destructive">{defErr}</span>}
          </div>
        </CardContent>
      </Card>

      {/* 计费显示:费用单位与币种切换(全局配置,统计页与日志页共用)。 */}
      <Card className={tabCls("base")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">费用显示</CardTitle>
            <Badge variant="muted">{billCurrency === "cny" ? "¥ 人民币" : "$ 美元"}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <p className="text-xs text-muted-foreground">
            仅影响概览、全局用量、对话日志等页面的费用展示单位;计价与落库口径仍为美元(cost_usd),
            切换为人民币时按下方汇率换算显示。
          </p>
          <div className="grid gap-3 sm:grid-cols-2">
            <div><label className="mb-1 block text-xs text-muted-foreground">显示币种</label>
              <select value={billCurrency} onChange={(e) => setBillCurrency(e.target.value as "usd" | "cny")} className={sel}>
                <option value="usd">$ 美元(USD)</option>
                <option value="cny">¥ 人民币(CNY)</option>
              </select></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">美元→人民币汇率(cny 时生效)</label>
              <Input type="number" step="0.01" min={0} value={billRate} onChange={(e) => setBillRate(Number(e.target.value))} /></div>
          </div>
          <div className="flex flex-wrap items-center gap-3 border-t pt-4">
            <Button onClick={saveBilling} disabled={billSaving || !loaded.billing}>{billSaving ? "保存中…" : "保存配置"}</Button>
            {billNote && <span className="text-xs text-success">{billNote}</span>}
            {billErr && <span className="text-xs text-destructive">{billErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("comm")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">邮箱配置</CardTitle>
            <Badge variant={enabled ? "success" : "muted"}>{enabled ? "✓ 已配置" : "⚠ 未配置"}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          {loading ? <p className="text-sm text-muted-foreground">加载中…</p> : (
            <>
              <p className="text-xs text-muted-foreground">
                注册验证码通过此 SMTP 发送。端口 465=SSL(隐式 TLS)、587/25=STARTTLS;授权码填「客户端授权码」而非登录密码。
                {enabled ? "" : "未配置时验证码无法下发；只有本地显式开启 server.dev_mode 才会回显 dev_code，正式模式不会泄露验证码。"}
              </p>
              <div className="grid gap-3 sm:grid-cols-2">
                <div><label className="mb-1 block text-xs text-muted-foreground">SMTP 主机</label>
                  <Input placeholder="如 smtp.163.com" value={host} onChange={(e) => setHost(e.target.value)} /></div>
                <div><label className="mb-1 block text-xs text-muted-foreground">端口</label>
                  <select value={port} onChange={(e) => setPort(Number(e.target.value))} className={sel}>
                    {PORT_OPTIONS.map((p) => <option key={p.port} value={p.port}>{p.label}</option>)}
                  </select></div>
                <div><label className="mb-1 block text-xs text-muted-foreground">用户名</label>
                  <Input placeholder="发信邮箱地址" value={username} onChange={(e) => setUsername(e.target.value)} /></div>
                <div><label className="mb-1 block text-xs text-muted-foreground">授权码{hasPassword ? "(已设置,留空保持不变)" : "(客户端授权码)"}</label>
                  <Input type="password" placeholder={hasPassword ? "留空保持不变" : "客户端授权码"} value={password} onChange={(e) => setPassword(e.target.value)} /></div>
                <div className="sm:col-span-2"><label className="mb-1 block text-xs text-muted-foreground">发件人(可选,留空用用户名)</label>
                  <Input placeholder="留空则用用户名" value={from} onChange={(e) => setFrom(e.target.value)} /></div>
              </div>

              <div className="flex flex-wrap items-center gap-2 border-t pt-4">
                <Button onClick={save} disabled={saving || !loaded.email}>{saving ? "保存中…" : "保存配置"}</Button>
                <div className="flex items-center gap-2">
                  <Input className="w-56" placeholder="测试收件邮箱" value={testTo} onChange={(e) => setTestTo(e.target.value)} />
                  <Button variant="outline" onClick={runTest} disabled={testing === "loading" || !host.trim() || !testTo.trim()}>
                    <Send className="h-4 w-4" />{testing === "loading" ? "发送中…" : "发送测试邮件"}
                  </Button>
                </div>
                {testing && testing !== "loading" && (
                  <span className={cn("text-xs", testing.ok ? "text-success" : "text-destructive")} title={testing.msg}>
                    {testing.ok ? "✓ " : "✗ "}{testing.msg}
                  </span>
                )}
                {note && <span className="text-xs text-success">{note}</span>}
                {err && <span className="text-xs text-destructive">{err}</span>}
              </div>
            </>
          )}
        </CardContent>
      </Card>

      <Card className={tabCls("engine")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">容错与降级</CardTitle>
            <Badge variant={fbEnabled ? "success" : "muted"}>{fbEnabled ? "故障自动切换" : "仅首候选"}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <p className="text-xs text-muted-foreground">
            开启后,主候选不可用(401/403/限流/5xx/网络错误)时自动按排序切换到下一个候选供应商,对调用方完全无感;响应头 X-Relay-Upstream 会标明实际命中的供应商。关闭则只使用首个候选,不做降级重试。
          </p>
          <div className="flex items-center justify-between gap-4 rounded-xl border bg-muted/30 px-4 py-3">
            <div className="space-y-0.5">
              <p className="text-sm font-medium">故障自动切换</p>
              <p className="text-xs text-muted-foreground">关闭后所有请求只走排序第一的候选。</p>
            </div>
            <Switch checked={fbEnabled} onCheckedChange={setFbEnabled} aria-label="切换故障自动切换" />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">最多尝试候选数(0 = 不限)</label>
              <Input
                type="number" min={0} max={100} disabled={!fbEnabled}
                className={fbEnabled ? "" : "opacity-50"}
                value={fbMaxRetries}
                onChange={(e) => setFbMaxRetries(Math.max(0, Math.floor(Number(e.target.value) || 0)))}
              />
              <p className="mt-1 text-[0.8rem] text-muted-foreground">按模型路由的候选顺序依次尝试,超过次数即返回最后一次的错误。</p>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={saveFallback} disabled={fbSaving || !loaded.fallback}>{fbSaving ? "保存中…" : "保存配置"}</Button>
            {fbNote && <span className="text-xs text-success">{fbNote}</span>}
            {fbErr && <span className="text-xs text-destructive">{fbErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("engine")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">上游熔断</CardTitle>
            <Badge variant="muted">连续 {brFails} 次失败熔断 {brWindow}s</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <p className="text-xs text-muted-foreground">
            同一上游连续 N 次「不可用级」失败(5xx/网络错误/超时)即熔断:窗内新请求直接跳过该上游走下一候选(调用方无感,不计 429);
            窗口结束后自动半开,放 1 个请求探活——成功则恢复,失败立即重新熔断。熔断是上游级状态,与模型组负载策略独立。
          </p>
          <div className="grid gap-3 sm:grid-cols-3">
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">熔断阈值(连续失败次数,1-50)</label>
              <Input type="number" min={1} max={50} value={brFails}
                onChange={(e) => setBrFails(Math.max(1, Math.floor(Number(e.target.value) || 1)))} />
            </div>
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">熔断窗时长(秒,1-3600)</label>
              <Input type="number" min={1} max={3600} value={brWindow}
                onChange={(e) => setBrWindow(Math.max(1, Math.floor(Number(e.target.value) || 1)))} />
            </div>
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">探活超时(秒,1-3600)</label>
              <Input type="number" min={1} max={3600} value={brProbe}
                onChange={(e) => setBrProbe(Math.max(1, Math.floor(Number(e.target.value) || 1)))} />
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={saveBreaker} disabled={brSaving || !loaded.breaker}>{brSaving ? "保存中…" : "保存配置"}</Button>
            {brNote && <span className="text-xs text-success">{brNote}</span>}
            {brErr && <span className="text-xs text-destructive">{brErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("engine")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">语义缓存</CardTitle>
            <Badge variant={cacheEnabled ? "success" : "muted"}>{cacheEnabled ? "缓存开启" : "已关闭"}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <p className="text-xs text-muted-foreground">
            分两层生效：<span className="text-foreground">L1 精确哈希</span>（请求体与参数完全相同才命中，无需任何外部依赖）＋<span className="text-foreground">L2 语义相似</span>（意思相近也命中，依赖下方「语义向量」引擎，未配置时自动只用 L1）。
          </p>
          <p className="text-xs text-muted-foreground">
            命中后在 TTL 内直接回放并按下方「命中计费折扣率」扣费（tokens 照实入账）。生效需同时满足：全局开关开启 + 该路由已勾选缓存（路由页「缓存」徽标）+ 请求确定性（temperature≤0.001 或带 seed）+ 消息条数未超阈值。响应头 X-Relay-Cache 标记 HIT (exact)/HIT (semantic)/MISS，请求头 x-relay-cache-control: no-cache 可跳过缓存。
          </p>
          <div className="flex items-center justify-between gap-4 rounded-xl border bg-muted/30 px-4 py-3">
            <div className="space-y-0.5">
              <p className="text-sm font-medium">启用语义缓存</p>
              <p className="text-xs text-muted-foreground">关闭后所有请求直接转发上游,不做缓存。</p>
            </div>
            <Switch checked={cacheEnabled} onCheckedChange={setCacheEnabled} aria-label="切换语义缓存" />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="sm:col-span-2">
              <label className="mb-1 block text-xs text-muted-foreground">相似度阈值(0.5 ~ 0.95,当前 <span className="mono font-medium text-foreground">{cacheThreshold.toFixed(2)}</span>)</label>
              <input type="range" min="0.5" max="0.95" step="0.01" value={cacheThreshold}
                onChange={(e) => setCacheThreshold(Number(e.target.value))}
                disabled={!cacheEnabled} aria-label="语义相似度阈值"
                className="h-1.5 w-full cursor-pointer appearance-none rounded-full bg-muted accent-primary disabled:cursor-not-allowed disabled:opacity-50" />
              <p className="mt-1 text-[0.8rem] text-muted-foreground">值越高要求越严格(需更接近原文才命中);对语义命中生效(需在下方配置 embedding 供应商),精确命中不受影响。</p>
            </div>
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">缓存有效期 TTL(秒)</label>
              <Input type="number" min={1} max={604800} disabled={!cacheEnabled} className={cacheEnabled ? "" : "opacity-50"}
                value={cacheTtl}
                onChange={(e) => setCacheTtl(Math.max(1, Math.floor(Number(e.target.value) || 1)))} />
              <p className="mt-1 text-[0.8rem] text-muted-foreground">
                {cacheTtl >= 3600 && cacheTtl % 3600 === 0 ? `约 ${cacheTtl / 3600} 小时` : cacheTtl >= 60 ? `约 ${Math.round(cacheTtl / 60)} 分钟` : "最短 1 秒,最长 7 天"}
              </p>
            </div>
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">多轮对话阈值(条)</label>
              <Input type="number" min={1} max={100} disabled={!cacheEnabled} className={cacheEnabled ? "" : "opacity-50"}
                value={cacheMultiTurn}
                onChange={(e) => setCacheMultiTurn(Math.max(1, Math.floor(Number(e.target.value) || 1)))} />
              <p className="mt-1 text-[0.8rem] text-muted-foreground">消息条数超过该值的长对话跳过缓存,避免低质命中。</p>
            </div>
            <div className="sm:col-span-2">
              <label className="mb-1 block text-xs text-muted-foreground">命中计费折扣率(0.0 ~ 1.0,当前 <span className="mono font-medium text-foreground">{cacheBilling.toFixed(2)}</span>)</label>
              <input type="range" min="0" max="1" step="0.05" value={cacheBilling}
                onChange={(e) => setCacheBilling(Number(e.target.value))}
                disabled={!cacheEnabled} aria-label="命中计费折扣率"
                className="h-1.5 w-full cursor-pointer appearance-none rounded-full bg-muted accent-primary disabled:cursor-not-allowed disabled:opacity-50" />
              <p className="mt-1 text-[0.8rem] text-muted-foreground">命中回放时的扣费 = 实际 tokens × 用户倍率 × 折扣率。0 表示命中免费,1 表示照常计费;tokens 始终按实际值入账。</p>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={saveCache} disabled={cacheSaving || !loaded.cache}>{cacheSaving ? "保存中…" : "保存配置"}</Button>
            {cacheNote && <span className="text-xs text-success">{cacheNote}</span>}
            {cacheErr && <span className="text-xs text-destructive">{cacheErr}</span>}
          </div>

          {/* 语义向量(embedding):语义缓存的向量化引擎,与缓存配置同块管理。 */}
          <div className="space-y-4 border-t pt-5" data-testid="embedding-section">
            <div className="flex items-center justify-between gap-3">
              <div className="flex flex-wrap items-center gap-2">
                <p className="text-sm font-semibold">语义向量(embedding)</p>
                <Badge variant="muted">语义缓存 L2 引擎 · 可选</Badge>
                <Badge variant={embEnabled && embHasKey ? "success" : "muted"}>
                  {embEnabled ? (embHasKey ? "✓ 已启用" : "⚠ 缺少 API Key") : "未启用"}
                </Badge>
              </div>
            </div>
            <p className="text-xs text-muted-foreground">
              不是与语义缓存并列的第二套功能，而是它的可选增强件：配置 OpenAI 兼容的 /embeddings 接口后，语义缓存从「精确哈希命中（L1）」升级为「语义相似命中（L2）」——意思相近的请求（相似度达到上方阈值）也免费回放；关闭或调用失败时自动退回 L1，缓存照常工作。
            </p>
            <p className="text-xs text-muted-foreground">
              两个附带影响需知悉：① 请求文本会发送至该供应商做向量化（仅用于本地相似度计算）；② 地址与模型填写齐全后，网关同时对外开放 <span className="mono text-foreground">/v1/embeddings</span> 端点，供用户直接调用向量化能力（与上方开关无关）。
            </p>
            <div className="flex items-center justify-between gap-4 rounded-xl border bg-muted/30 px-4 py-3">
              <div className="space-y-0.5">
                <p className="text-sm font-medium">启用语义向量</p>
                <p className="text-xs text-muted-foreground">关闭后语义缓存仅做精确哈希命中。</p>
              </div>
              <Switch checked={embEnabled} onCheckedChange={setEmbEnabled} aria-label="切换语义向量" />
            </div>
            <div className="grid gap-3 sm:grid-cols-2">
              <div><label className="mb-1 block text-xs text-muted-foreground">API 基础地址 base_url</label>
                <Input placeholder="如 https://api.openai.com/v1" disabled={!embEnabled} className={embEnabled ? "" : "opacity-50"}
                  value={embBaseUrl} onChange={(e) => setEmbBaseUrl(e.target.value)} /></div>
              <div><label className="mb-1 block text-xs text-muted-foreground">Embedding 模型</label>
                <Input placeholder="如 text-embedding-3-small" disabled={!embEnabled} className={embEnabled ? "" : "opacity-50"}
                  value={embModel} onChange={(e) => setEmbModel(e.target.value)} /></div>
              <div className="sm:col-span-2"><label className="mb-1 block text-xs text-muted-foreground">API Key{embHasKey ? "(已设置,留空保持不变)" : ""}</label>
                <Input type="password" placeholder={embHasKey ? "留空保持不变" : "sk-..."} disabled={!embEnabled}
                  className={embEnabled ? "" : "opacity-50"}
                  value={embKey} onChange={(e) => setEmbKey(e.target.value)} /></div>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Button onClick={saveEmbedding} disabled={embSaving || !loaded.embedding}>{embSaving ? "保存中…" : "保存向量配置"}</Button>
              <Button variant="outline" onClick={testEmbeddingConn}
                disabled={embTesting === "loading" || !embBaseUrl.trim() || !embModel.trim()}>
                <Zap className="h-4 w-4" />{embTesting === "loading" ? "测试中…" : "测试连接"}
              </Button>
              {embTesting && embTesting !== "loading" && (
                <span className={cn("text-xs", embTesting.ok ? "text-success" : "text-destructive")} title={embTesting.msg}>
                  {embTesting.ok ? "✓ " : "✗ "}{embTesting.msg}
                </span>
              )}
              {embNote && <span className="text-xs text-success">{embNote}</span>}
              {embErr && <span className="text-xs text-destructive">{embErr}</span>}
            </div>
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("base")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">日志采集与保留</CardTitle>
            <Badge variant={logRetention > 0 ? "success" : "muted"}>
              {logRetention > 0 ? `保留 ${logRetention} 天` : "永久保留"}
            </Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <p className="text-xs text-muted-foreground">
            控制「请求链路」中请求/响应体预览的采集上限与日志保留天数。预览上限 0 表示不采集正文(仅存元数据);保留天数 0 表示永久保留,超期日志由后台任务分批清理。
          </p>
          <div className="grid gap-3 sm:grid-cols-2">
            <div><label className="mb-1 block text-xs text-muted-foreground">正文预览上限(字节,0=不采集)</label>
              <Input type="number" min={0} max={1048576} value={logPreview}
                onChange={(e) => setLogPreview(Number(e.target.value))} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">保留天数(0=永久,最大 365)</label>
              <Input type="number" min={0} max={365} value={logRetention}
                onChange={(e) => setLogRetention(Number(e.target.value))} /></div>
          </div>
          {/* 请求链路存储后端:请求体等日志可对接 Elasticsearch 保存(可配项,默认 sqlite)。 */}
          <div className="grid gap-3 border-t pt-4 sm:grid-cols-2">
            <div><label className="mb-1 block text-xs text-muted-foreground">存储后端</label>
              <select value={logStore} onChange={(e) => setLogStore(e.target.value)} className={sel}>
                <option value="sqlite">SQLite(默认,写本地 request_logs 表)</option>
                <option value="elasticsearch">Elasticsearch(按日索引)</option>
              </select></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">ES 连接地址</label>
              <Input placeholder="如 http://127.0.0.1:9200" disabled={logStore !== "elasticsearch"}
                className={logStore === "elasticsearch" ? "" : "opacity-50"}
                value={esUrl} onChange={(e) => setEsUrl(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">索引前缀</label>
              <Input placeholder="relay-logs" disabled={logStore !== "elasticsearch"}
                className={logStore === "elasticsearch" ? "" : "opacity-50"}
                value={esPrefix} onChange={(e) => setEsPrefix(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">用户名</label>
              <Input placeholder="留空 = 匿名" disabled={logStore !== "elasticsearch"}
                className={logStore === "elasticsearch" ? "" : "opacity-50"}
                value={esUsername} onChange={(e) => setEsUsername(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">密码{esHasPassword ? "(已设置,留空不变)" : ""}</label>
              <Input type="password" placeholder={esHasPassword ? "留空保持不变" : "密码"} disabled={logStore !== "elasticsearch"}
                className={logStore === "elasticsearch" ? "" : "opacity-50"}
                value={esPassword} onChange={(e) => setEsPassword(e.target.value)} /></div>
            <div className="flex flex-wrap items-center gap-2 sm:col-span-2">
              <Button variant="outline" size="sm" onClick={testEs} disabled={esTesting === "loading"}>
                <Zap className="h-4 w-4" />{esTesting === "loading" ? "测试中…" : "测试连接"}
              </Button>
              {esTesting && esTesting !== "loading" && (
                <span className={cn("text-xs", esTesting.ok ? "text-success" : "text-destructive")}>{esTesting.msg}</span>
              )}
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={saveLogging} disabled={logSaving || !loaded.logging}>{logSaving ? "保存中…" : "保存配置"}</Button>
            {logNote && <span className="text-xs text-success">{logNote}</span>}
            {logErr && <span className="text-xs text-destructive">{logErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("comm")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">门户设置</CardTitle>
            <Badge variant={portalRewards ? "success" : "muted"}>
              {portalRewards ? "奖励已开启" : "奖励已关闭"}
            </Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm font-medium">开放公开注册</div>
              <div className="text-xs text-muted-foreground">安全默认关闭。开启前必须先配置并测试 SMTP 邮箱服务；关闭后管理员仍可手动创建用户。</div>
            </div>
            <Switch checked={portalRegistration} onCheckedChange={(v) => { setPortalRegistration(v); if (!v) setPortalPhone(false); }} />
          </div>
          <div className="flex items-center justify-between">
            <div>
              <div className="text-sm font-medium">启用奖励功能</div>
              <div className="text-xs text-muted-foreground">开启后,门户导航将显示"奖励"菜单,用户可查看并申领奖励任务。</div>
            </div>
            <Switch checked={portalRewards} onCheckedChange={setPortalRewards} />
          </div>
          <div className={cn("flex items-center justify-between", !portalRegistration && "opacity-50")}>
            <div>
              <div className="text-sm font-medium">手机号注册</div>
              <div className="text-xs text-muted-foreground">安全默认关闭。开启公开注册并配置真实短信网关后才可使用；开发模式回显验证码不会在正式模式启用。</div>
            </div>
            <Switch checked={portalPhone} disabled={!portalRegistration} onCheckedChange={setPortalPhone} />
          </div>
          <div className="flex items-center justify-between">
            <div>
              <div className="text-sm font-medium">新建 Key 需审批</div>
              <div className="text-xs text-muted-foreground">开启后,用户在门户新建/刷新的 API Key 处于待审批状态,需管理员批准后才能调用接口。</div>
            </div>
            <Switch checked={portalKeyApproval} onCheckedChange={setPortalKeyApproval} />
          </div>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={savePortal} disabled={portalSaving || !loaded.portal}>{portalSaving ? "保存中…" : "保存配置"}</Button>
            {portalNote && <span className="text-xs text-success">{portalNote}</span>}
            {portalErr && <span className="text-xs text-destructive">{portalErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("comm")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <div>
              <CardTitle className="text-base">GitHub 快捷登录</CardTitle>
              <CardDescription className="mt-1">使用 GitHub OAuth App 为门户普通用户提供一键登录；永远不授予管理员权限。</CardDescription>
            </div>
            <Badge variant={goReady ? "success" : "muted"}>{goReady ? "已启用" : goEnabled ? "配置不完整" : "已关闭"}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="flex items-center justify-between gap-4 rounded-lg border bg-muted/25 px-3 py-2.5">
            <div>
              <div className="text-sm font-medium">启用 GitHub 登录</div>
              <div className="text-xs text-muted-foreground">关闭或凭据不完整时，登录页不会显示 GitHub 入口。</div>
            </div>
            <Switch checked={goEnabled} onCheckedChange={setGoEnabled} />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div><label className="mb-1 block text-xs text-muted-foreground">Client ID</label>
              <Input placeholder="GitHub OAuth App Client ID" value={goClientId} onChange={(e) => setGoClientId(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">Client Secret {goHasSecret ? "(已设置，留空保持不变)" : ""}</label>
              <Input type="password" autoComplete="new-password" placeholder={goHasSecret ? "留空保持不变" : "GitHub OAuth App Client Secret"} value={goSecret} onChange={(e) => setGoSecret(e.target.value)} /></div>
          </div>
          <div><label className="mb-1 block text-xs text-muted-foreground">Authorization callback URL（必须与 GitHub OAuth App 完全一致）</label>
            <Input placeholder={`${window.location.origin}${SITE_PREFIX}/portal/api/auth/github/callback`} value={goRedirect} onChange={(e) => setGoRedirect(e.target.value)} /></div>
          <p className="text-xs text-muted-foreground">GitHub 端 Homepage URL 填站点地址，Callback URL 填上方地址。首次登录仅接受 GitHub 已验证邮箱；Client Secret 加密入库且不会回显。</p>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={() => void saveGithubOAuth()} disabled={goSaving || !loaded.githubOAuth}>{goSaving ? "保存中…" : "保存 GitHub 配置"}</Button>
            {goNote && <span className="text-xs text-success">{goNote}</span>}
            {goErr && <span className="text-xs text-destructive">{goErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("comm")}>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">短信网关</CardTitle>
            <Badge variant={smsDev ? "muted" : "success"}>{smsDev ? "未配置" : "已配置"}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          {smsDev && (
            <div className="rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-600">
              未配置短信网关，手机号注册不可用。只有本地显式开启 server.dev_mode 才允许验证码回显。
            </div>
          )}
          <p className="text-xs text-muted-foreground">
            注册验证码通过此 HTTP 网关下发。请求体模板中的 {"{phone}"} 与 {"{code}"} 占位符会在发送时替换为实际手机号与验证码。
          </p>
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="sm:col-span-2"><label className="mb-1 block text-xs text-muted-foreground">网关地址(http/https URL，留空 = 未配置)</label>
              <Input placeholder="https://sms.example.com/v1/send" value={smsUrl} onChange={(e) => setSmsUrl(e.target.value)} /></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">请求方法</label>
              <select value={smsMethod} onChange={(e) => setSmsMethod(e.target.value)} className={sel}>
                <option value="POST">POST</option>
                <option value="GET">GET</option>
              </select></div>
            <div><label className="mb-1 block text-xs text-muted-foreground">请求头 JSON(可选)</label>
              <Input placeholder={smsHasHeaders ? "已配置(留空保持不变),填 {} 清除" : '{"Authorization":"APPCODE xxx"}'}
                value={smsHeaders} onChange={(e) => setSmsHeaders(e.target.value)} /></div>
            <div className="sm:col-span-2"><label className="mb-1 block text-xs text-muted-foreground">请求体模板(必须包含 {"{phone}"} 与 {"{code}"} 占位符)</label>
              <textarea rows={3} placeholder={'{"phone":"{phone}","code":"{code}"}'}
                className="w-full rounded-lg border border-input bg-card p-2 font-mono text-xs focus:outline-none focus:ring-2 focus:ring-ring"
                value={smsBody} onChange={(e) => setSmsBody(e.target.value)} /></div>
          </div>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={saveSms} disabled={smsSaving || !loaded.sms}>{smsSaving ? "保存中…" : "保存配置"}</Button>
            <Button variant="outline" onClick={openSmsTest}><Send className="h-4 w-4" />发送测试短信</Button>
            {smsNote && <span className="text-xs text-success">{smsNote}</span>}
            {smsErr && <span className="text-xs text-destructive">{smsErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Dialog open={smsTestOpen} onOpenChange={(o) => !o && setSmsTestOpen(false)}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>发送测试短信</DialogTitle>
            <DialogDescription>向指定手机号发送一条测试验证码,验证网关配置是否可用。</DialogDescription>
          </DialogHeader>
          <div className="space-y-3">
            <Input placeholder="手机号,如 13800138000" value={smsTestPhone} onChange={(e) => setSmsTestPhone(e.target.value)} />
            <div className="flex flex-wrap items-center gap-2">
              <Button onClick={runSmsTest} disabled={smsTesting === "loading" || !smsTestPhone.trim()}>
                {smsTesting === "loading" ? "发送中…" : "发送"}
              </Button>
              {smsTesting && smsTesting !== "loading" && (
                <span className={cn("text-xs", smsTesting.ok ? "text-success" : "text-destructive")}>{smsTesting.msg}</span>
              )}
            </div>
          </div>
        </DialogContent>
      </Dialog>

      <Card className={tabCls("admin")}>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="space-y-1">
              <CardTitle className="text-base">管理员专属 Key</CardTitle>
              <CardDescription>供脚本/自动化调用管理接口使用,拥有全部管理权限;明文仅创建时展示一次;上限 10 把。</CardDescription>
            </div>
            <Button size="sm" onClick={() => { setAdmKeyName(""); setAdmKeyErr(""); setAdmKeyDlgOpen(true); }}>
              <Plus className="h-4 w-4" />创建密钥
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>名称</TableHead><TableHead>Key</TableHead><TableHead>最近使用</TableHead><TableHead>状态</TableHead><TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {admKeys.map((k) => (
                <TableRow key={k.id}>
                  <TableCell className="max-w-[220px] truncate font-medium" title={k.name}>{k.name}</TableCell>
                  <TableCell><span className="mono text-xs">{k.key_prefix}</span></TableCell>
                  <TableCell className="text-xs text-muted-foreground">{k.last_used_at ? fmtDateTime(k.last_used_at) : "从未使用"}</TableCell>
                  <TableCell>{k.revoked ? <Badge variant="muted">已吊销</Badge> : <Badge variant="success">启用</Badge>}</TableCell>
                  <TableCell>
                    {!k.revoked && (
                      <RowActions actions={[
                        { label: "吊销", icon: <Ban className="h-4 w-4" />, variant: "destructive", onClick: () => revokeAdminKey(k) },
                      ]} />
                    )}
                  </TableCell>
                </TableRow>
              ))}
              {admKeys.length === 0 && (
                <TableRow><TableCell colSpan={5} className="py-8 text-center text-sm text-muted-foreground">暂无密钥,创建后即可用其调用管理接口</TableCell></TableRow>
              )}
            </TableBody>
          </Table>
          {admKeyErr && <p className="mt-2 text-sm text-destructive">{admKeyErr}</p>}
        </CardContent>
      </Card>

      <Dialog open={admKeyDlgOpen} onOpenChange={(o) => !o && setAdmKeyDlgOpen(false)}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>创建管理员专属 Key</DialogTitle>
            <DialogDescription>为该密钥备注一个用途名称,便于日后识别;创建成功后明文仅展示一次。</DialogDescription>
          </DialogHeader>
          <div className="space-y-3">
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">备注名 *</label>
              <Input placeholder="如:CI 部署脚本" value={admKeyName} maxLength={32}
                onChange={(e) => setAdmKeyName(e.target.value)} autoFocus />
            </div>
            {admKeyErr && <p className="text-sm text-destructive">{admKeyErr}</p>}
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setAdmKeyDlgOpen(false)}>取消</Button>
            <Button onClick={createAdminKey} disabled={admKeyCreating || !admKeyName.trim()}>
              {admKeyCreating ? "创建中…" : "创建"}
            </Button>
          </div>
        </DialogContent>
      </Dialog>

      <Dialog open={!!admKeyResult} onOpenChange={(o) => !o && setAdmKeyResult(null)}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>密钥已创建</DialogTitle>
            <DialogDescription>请立即复制,关闭后无法再次查看。</DialogDescription>
          </DialogHeader>
          <div className="mono select-all rounded-lg border bg-muted/50 px-3 py-3 text-sm break-all">{admKeyResult?.key}</div>
          <Button onClick={async () => { if (admKeyResult && await copyText(admKeyResult.key)) { setAdmKeyCopied(true); setTimeout(() => setAdmKeyCopied(false), 1500); } }}>
            {admKeyCopied ? <><Check className="h-4 w-4" />已复制</> : <><Copy className="h-4 w-4" />复制</>}
          </Button>
        </DialogContent>
      </Dialog>

      <ConfirmDialog confirm={admKeyConfirm} onClose={() => setAdmKeyConfirm(null)} />

      <Card className={tabCls("admin")}>
        <CardHeader>
          <CardTitle className="text-base">管理员账号</CardTitle>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="grid gap-3 sm:grid-cols-3">
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">当前密码</label>
              <input type="password" autoComplete="current-password" className={sel} value={admOld} onChange={(e) => setAdmOld(e.target.value)} placeholder="验证身份" />
            </div>
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">新密码</label>
              <input type="password" autoComplete="new-password" className={sel} value={admNew} onChange={(e) => setAdmNew(e.target.value)} placeholder="至少 8 位" />
            </div>
            <div>
              <label className="mb-1 block text-xs text-muted-foreground">确认新密码</label>
              <input type="password" autoComplete="new-password" className={sel} value={admConfirm} onChange={(e) => setAdmConfirm(e.target.value)} placeholder="再输入一次" />
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2 border-t pt-4">
            <Button onClick={saveAdminPassword} disabled={admSaving || !admOld || !admNew || !admConfirm}>{admSaving ? "保存中…" : "修改密码"}</Button>
            <span className="text-xs text-muted-foreground">修改即时生效;环境变量口令此后仅作兜底。</span>
            {admNote && <span className="text-xs text-success">{admNote}</span>}
            {admErr && <span className="text-xs text-destructive">{admErr}</span>}
          </div>
        </CardContent>
      </Card>

      <Card className={tabCls("admin")}>
        <CardHeader>
          <div className="flex items-center gap-2">
            <CardTitle className="text-base">软件更新</CardTitle>
            <Badge variant="muted">当前 v{version}</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="outline" size="sm" onClick={checkUpdate} disabled={updateChecking}>
              {updateChecking ? "检查中…" : "检查更新"}
            </Button>
            {updateInfo?.has_update && updateInfo.latest && (
              <Badge>新版本 v{updateInfo.latest} 可用</Badge>
            )}
            {!updateInfo?.has_update && updateInfo?.latest && !updateInfo?.error && (
              <span className="text-xs text-muted-foreground">已是最新版本</span>
            )}
          </div>
          {updateInfo?.error && (
            <p className="text-xs text-muted-foreground">{updateInfo.error}。</p>
          )}
          {updateInfo?.has_update && updateInfo.release_url && (
            <p className="text-xs text-muted-foreground">
              前往{" "}
              <a href={updateInfo.release_url} target="_blank" rel="noreferrer" className="text-primary hover:underline">
                GitHub Releases
              </a>{" "}
              下载新版本包,解压后执行{" "}
              <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-[0.85rem] text-foreground">sudo ./install.sh</code>{" "}
              即可原地升级(配置与数据保留);Linux 服务器也可直接运行{" "}
              <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-[0.85rem] text-foreground">sudo ./upgrade.sh</code>{" "}
              一键升级。
            </p>
          )}
        </CardContent>
      </Card>
    </div>
  );
}

// ============================================================
// 上游治理仪表盘(熔断器状态 + 并发槽占用率)
// ============================================================

type BreakerTone = "healthy" | "warn" | "broken";
function breakerTone(fc: number, _threshold: number, broken: boolean): BreakerTone {
  if (broken) return "broken";
  if (fc === 0) return "healthy";
  // 任何非零失败计数都值得关注:healthy 与 broken 之间的过渡态统一用告警色。
  return "warn";
}
const TONE_CLS: Record<BreakerTone, string> = {
  healthy: "from-emerald-400/90 via-emerald-500 to-teal-600",
  warn:    "from-amber-300/90 via-amber-500 to-orange-600",
  broken:  "from-rose-400/95 via-rose-600 to-red-700",
};
const TONE_BADGE: Record<BreakerTone, { label: string; cls: string }> = {
  healthy: { label: "健康",       cls: "bg-emerald-500/10 text-emerald-600 ring-1 ring-emerald-500/20" },
  warn:    { label: "告警",       cls: "bg-amber-500/10 text-amber-700 ring-1 ring-amber-500/20" },
  broken:  { label: "熔断中", cls: "bg-rose-500/15 text-rose-700 ring-1 ring-rose-500/30" },
};

/** 恢复倒计时环:把剩余 ms 画成 SVG 圆环进度 */
function CountdownRing({ remaining_ms, window_secs }: { remaining_ms: number; window_secs: number }) {
  const total = window_secs * 1000;
  const pct = total <= 0 ? 0 : Math.max(0, Math.min(1, remaining_ms / total));
  const R = 18, C = 2 * Math.PI * R;
  const dash = C * pct;
  const secs = Math.ceil(remaining_ms / 1000);
  return (
    <div className="relative inline-flex h-12 w-12 shrink-0 items-center justify-center">
      <svg viewBox="0 0 44 44" className="h-12 w-12 -rotate-90">
        <circle cx="22" cy="22" r={R} stroke="currentColor" strokeOpacity=".12" strokeWidth="3.5" fill="none" />
        <circle cx="22" cy="22" r={R} stroke="currentColor" strokeWidth="3.5" fill="none"
          strokeLinecap="round"
          strokeDasharray={`${dash.toFixed(2)} ${C.toFixed(2)}`}
          className="text-rose-500 transition-all duration-300 ease-linear" />
      </svg>
      <span className="absolute inset-0 flex items-center justify-center text-[0.8rem] font-semibold tabular-nums text-rose-600">
        {secs > 0 ? `${secs}s` : "✓"}
      </span>
    </div>
  );
}

/** 并发槽横向进度条 + 数字 */
function ConcurrencyBar({ s }: { s: UpstreamRow["concurrency"] }) {
  const used = Math.min(100, s.utilization_pct);
  const tone = used >= 95 ? "from-rose-500 to-red-600"
              : used >= 80 ? "from-amber-500 to-orange-600"
              : used >= 40 ? "from-sky-500 to-indigo-600"
              : "from-emerald-500 to-teal-600";
  const unlimited = s.limit === 0;
  return (
    <div>
      <div className="mb-1 flex items-center justify-between text-[0.8rem] text-muted-foreground">
        <span className="inline-flex items-center gap-1"><Cpu className="h-3 w-3" />并发槽</span>
        <span className="tabular-nums">
          {unlimited ? "不限" : (
            <>
              <span className="text-foreground font-medium">{s.in_flight}</span>
              <span className="mx-0.5 opacity-60">/</span>
              <span>{s.limit}</span>
            </>
          )}
        </span>
      </div>
      <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
        {!unlimited && (
          <div
            className={`h-full rounded-full bg-gradient-to-r ${tone} transition-[width] duration-300`}
            style={{ width: `${used}%` }}
          />
        )}
        {unlimited && <div className="h-full w-full rounded-full bg-gradient-to-r from-emerald-500/40 to-teal-500/40" />}
      </div>
      {!unlimited && <div className="mt-0.5 text-right text-[0.75rem] text-muted-foreground tabular-nums">{used}%</div>}
    </div>
  );
}

function UpstreamCard({ row, onReset, tickMs }: {
  row: UpstreamRow;
  onReset: (id: string) => Promise<void>;
  /** 每 tickMs 会本地刷新一次(用于熔断倒计时) */
  tickMs: number;
}) {
  // 基于后端 recover_remaining_ms 的本地倒计时,避免高频刷新 API
  const [localRemaining, setLocalRemaining] = useState(row.breaker.recover_remaining_ms);
  const [resetting, setResetting] = useState(false);
  useEffect(() => { setLocalRemaining(row.breaker.recover_remaining_ms); }, [row.breaker.recover_remaining_ms]);
  useEffect(() => {
    if (localRemaining <= 0) return;
    const t = setTimeout(() => {
      setLocalRemaining((v) => Math.max(0, v - tickMs));
    }, tickMs);
    return () => clearTimeout(t);
  }, [localRemaining, tickMs]);

  const tone = breakerTone(row.breaker.fail_count, row.breaker.threshold, row.breaker.is_broken && localRemaining > 0);
  const cls = TONE_CLS[tone];
  const badge = TONE_BADGE[tone];
  const id = `${row.kind}|${row.base_url}|${row.key_fingerprint}`;

  const reset = async () => {
    setResetting(true);
    try { await onReset(id); } finally { setResetting(false); }
  };

  return (
    <Card className={cn(
      "group relative overflow-hidden transition-all duration-200",
      tone === "broken" && "ring-2 ring-rose-500/30 shadow-[0_0_0_1px_theme(colors.rose.500/10%),0_8px_30px_-12px_theme(colors.rose.500/50%)]",
      tone === "warn"   && "ring-1 ring-amber-500/20",
      "hover:shadow-md"
    )}>
      {/* 左色条:状态可视化 */}
      <div className={cn(
        "pointer-events-none absolute left-0 top-0 h-full w-1.5 bg-gradient-to-b",
        cls,
        tone === "broken" && "animate-pulse"
      )} />
      <CardContent className="p-4 pl-5">
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0 flex-1">
            {/* 头部:协议 + Base URL + 状态徽标 */}
            <div className="mb-1.5 flex items-center gap-2">
              <Badge variant="muted" className="shrink-0 text-[0.75rem] uppercase tracking-wider">{row.kind}</Badge>
              <span className={cn("rounded-md px-1.5 py-0.5 text-[0.75rem] font-medium", badge.cls)}>
                {tone === "broken" && <ShieldAlert className="mr-1 inline h-3 w-3 -translate-y-[1px]" />}
                {tone === "healthy" && <ShieldCheck className="mr-1 inline h-3 w-3 -translate-y-[1px]" />}
                {badge.label}
              </span>
              {row.has_key ? (
                <span className="rounded-md bg-sky-500/10 px-1.5 py-0.5 text-[0.75rem] font-medium text-sky-700 ring-1 ring-sky-500/20"
                  title={`Key 指纹: ${row.key_fingerprint}`}>
                  Key · {row.key_fingerprint.slice(0, 8)}
                </span>
              ) : (
                <span className="rounded-md bg-slate-500/10 px-1.5 py-0.5 text-[0.75rem] text-slate-500 ring-1 ring-slate-500/20">
                  无 Key
                </span>
              )}
            </div>
            <div className="mono mb-3 truncate text-xs text-muted-foreground" title={row.base_url}>{row.base_url}</div>

            <div className="space-y-3">
              {/* 熔断器状态 */}
              <div className="flex items-start gap-3 rounded-xl bg-muted/40 p-3">
                {tone === "broken"
                  ? <CountdownRing remaining_ms={localRemaining} window_secs={row.breaker.window_secs} />
                  : (
                    <div className="flex h-12 w-12 shrink-0 items-center justify-center rounded-xl">
                      {tone === "healthy"
                        ? <ShieldCheck className="h-6 w-6 text-emerald-500" />
                        : <Clock className="h-6 w-6 text-amber-500" />}
                    </div>
                  )}
                <div className="min-w-0 flex-1">
                  <div className="mb-1 flex items-center justify-between text-xs">
                    <span className="font-medium text-foreground">熔断器</span>
                    <span className="tabular-nums text-muted-foreground">
                      {row.breaker.fail_count}<span className="opacity-50">/</span>{row.breaker.threshold}
                    </span>
                  </div>
                  {/* 失败计数条:阈值 3,三段式 */}
                  <div className="flex h-1.5 gap-1">
                    {Array.from({ length: row.breaker.threshold }).map((_, i) => (
                      <div key={i} className={cn(
                        "h-full flex-1 rounded-full transition-all duration-300",
                        i < row.breaker.fail_count
                          ? (tone === "broken" ? "bg-rose-500" : "bg-amber-500")
                          : "bg-muted-foreground/15"
                      )} />
                    ))}
                  </div>
                  <div className="mt-1.5 text-[0.75rem] text-muted-foreground">
                    {tone === "healthy" && "连续 0 次失败"}
                    {tone === "warn" && !row.breaker.is_broken && `已 ${row.breaker.fail_count} 次失败,再失败 ${Math.max(0, row.breaker.threshold - row.breaker.fail_count)} 次即熔断`}
                    {tone === "broken" && `熔断窗 ${row.breaker.window_secs}s,过半开 1 次探活恢复`}
                  </div>
                </div>
              </div>

              {/* 并发槽状态 */}
              <ConcurrencyBar s={row.concurrency} />
            </div>
          </div>
        </div>

        {/* 底部操作条 */}
        <div className="mt-3 flex items-center justify-between border-t pt-3">
          <div className="text-[0.75rem] text-muted-foreground tabular-nums">
            <span className="font-mono">{encodeURIComponent(id).length > 40 ? id.slice(0, 40) + "…" : id}</span>
          </div>
          <div className="flex items-center gap-2">
            {tone === "broken" && (
              <span className="inline-flex items-center gap-1 text-[0.8rem] text-rose-600">
                <Clock className="h-3 w-3" />
                {localRemaining > 0
                  ? `约 ${Math.ceil(localRemaining / 1000)}s 后自动探活`
                  : "恢复窗口已过,等待下一次请求探活"}
              </span>
            )}
            <Button size="sm" variant="outline" disabled={resetting} onClick={reset}>
              <RotateCcw className={cn("h-3.5 w-3.5", resetting && "animate-spin")} />
              {resetting ? "处理中…" : "手动清零"}
            </Button>
          </div>
        </div>
      </CardContent>
    </Card>
  );
}

type FilterTone = "all" | BreakerTone;
const FILTERS: { k: FilterTone; label: string; icon?: any }[] = [
  { k: "all",    label: "全部" },
  { k: "broken", label: "熔断", icon: ShieldAlert },
  { k: "warn",   label: "告警", icon: Clock },
  { k: "healthy",label: "健康", icon: ShieldCheck },
];

/** 审计 ring buffer 容量兜底(与后端 state.rs 的 AUDIT_FAILURE_CAP 保持一致,前端只是展示 fallback) */
const AUDIT_CAP_FALLBACK = 500;

/** 相对时间:把 unix ms 时间戳变成「刚刚 / X 秒前 / X 分钟前 / X 小时前 / 昨天 / M-D HH:mm」 */
function fmtRel(ts_ms: number): string {
  const diff = Date.now() - ts_ms;
  if (diff < 1000) return "刚刚";
  const sec = Math.floor(diff / 1000);
  if (sec < 60) return `${sec} 秒前`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min} 分钟前`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `${hr} 小时前`;
  const day = Math.floor(hr / 24);
  if (day === 1) return "昨天";
  if (day < 7) return `${day} 天前`;
  const d = new Date(ts_ms);
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

// 上游治理演示数据:无真实流量时预览熔断/并发/失败审计的展示效果(纯前端,不写库)。
const DEMO_UPSTREAMS: UpstreamsResp = {
  total: 3,
  broken_count: 1,
  items: [
    { kind: "openai", base_url: "https://api.openai.com/v1", has_key: true, key_fingerprint: "a1b2c3d4e5f60718",
      breaker: { fail_count: 0, threshold: 5, is_broken: false, recover_remaining_ms: 0, window_secs: 60 },
      concurrency: { limit: 16, in_flight: 3, utilization_pct: 19 } },
    { kind: "openai", base_url: "https://ai.fit2cloud.cn/gateway/v1", has_key: true, key_fingerprint: "9f8e7d6c5b4a3210",
      breaker: { fail_count: 6, threshold: 5, is_broken: true, recover_remaining_ms: 47000, window_secs: 60 },
      concurrency: { limit: 8, in_flight: 0, utilization_pct: 0 } },
    { kind: "anthropic", base_url: "https://api.anthropic.com/v1", has_key: true, key_fingerprint: "1a2b3c4d5e6f7089",
      breaker: { fail_count: 1, threshold: 5, is_broken: false, recover_remaining_ms: 0, window_secs: 60 },
      concurrency: { limit: 12, in_flight: 2, utilization_pct: 17 } },
  ],
};
const DEMO_FAILURES: AuditFailuresResp = {
  stored: 3,
  capacity: 200,
  items: [
    { ts_ms: Date.now() - 12_000, kind: "openai", base_url: "https://ai.fit2cloud.cn/gateway/v1", key_fingerprint: "9f8e7d6c5b4a3210",
      upstream_id: "openai|https://ai.fit2cloud.cn/gateway/v1|9f8e7d6c5b4a3210", requested_model: "f2c-deepseek-v4-flash", path: "chat",
      error_summary: "HTTP 404 Not Found: model not found", fail_count_after: 5, threshold: 5, triggered_break: true },
    { ts_ms: Date.now() - 45_000, kind: "openai", base_url: "https://ai.fit2cloud.cn/gateway/v1", key_fingerprint: "9f8e7d6c5b4a3210",
      upstream_id: "openai|https://ai.fit2cloud.cn/gateway/v1|9f8e7d6c5b4a3210", requested_model: "f2c-auto", path: "chat",
      error_summary: "HTTP 404 Not Found: model not found", fail_count_after: 4, threshold: 5, triggered_break: false },
    { ts_ms: Date.now() - 96_000, kind: "anthropic", base_url: "https://api.anthropic.com/v1", key_fingerprint: "1a2b3c4d5e6f7089",
      upstream_id: "anthropic|https://api.anthropic.com/v1|1a2b3c4d5e6f7089", requested_model: "claude-sonnet-4-5", path: "messages",
      error_summary: "HTTP 429 Too Many Requests: rate limited, retry after 8s", fail_count_after: 1, threshold: 5, triggered_break: false },
  ],
};

function UpstreamsPanel() {
  const [data, setData] = useState<UpstreamsResp | null>(null);
  const [failures, setFailures] = useState<AuditFailuresResp | null>(null);
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState("");
  const [auto, setAuto] = useState(true);
  const [intervalSecs, setIntervalSecs] = useState(5);
  const [tone, setTone] = useState<FilterTone>("all");
  const [q, setQ] = useState("");
  const [toast, setToast] = useState<{ type: "ok" | "err"; msg: string } | null>(null);
  const [resetAllOpen, setResetAllOpen] = useState(false);
  const [resetAllBusy, setResetAllBusy] = useState(false);
  const [failuresLimit, setFailuresLimit] = useState<number>(50);
  const loadSeq = useRef(0);
  // 演示模式:展示模拟数据;真实流量进来后退出演示恢复实时监控。
  const [demo, setDemo] = useState(false);
  const demoRef = useRef(false);

  const load = async () => {
    if (demoRef.current) return; // 演示模式不拉真实数据,避免覆盖演示内容
    const seq = ++loadSeq.current;
    try {
      const [u, f] = await Promise.all([
        api.listUpstreams(),
        api.listFailures(failuresLimit),
      ]);
      // 手动刷新、筛选变更和定时器可能重叠；只允许最后一次请求更新界面。
      if (seq !== loadSeq.current) return;
      setData(u); setFailures(f); setErr("");
    } catch (e: any) {
      if (seq === loadSeq.current) setErr(e.message || "加载失败");
    } finally {
      if (seq === loadSeq.current) setLoading(false);
    }
  };
  useEffect(() => () => { loadSeq.current++; }, []);
  // 首屏 + failuresLimit 改变时刷新(挂载时只拉一次,避免重复请求)。
  useEffect(() => { load(); /* eslint-disable-line react-hooks/exhaustive-deps */ }, [failuresLimit]);
  // 自动轮询
  useEffect(() => {
    if (!auto) return;
    const t = setInterval(load, intervalSecs * 1000);
    return () => clearInterval(t);
  }, [auto, intervalSecs, failuresLimit]);
  // toast 3s 自动消失
  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 3000);
    return () => clearTimeout(t);
  }, [toast]);

  const fmt = (n: number) => (n ?? 0).toLocaleString();
  const healthy = (data?.total ?? 0) - (data?.broken_count ?? 0);
  const totalInFlight = (data?.items ?? []).reduce((a, r) => a + r.concurrency.in_flight, 0);
  const totalLimit = (data?.items ?? []).reduce((a, r) => a + r.concurrency.limit, 0);
  const utilPct = totalLimit === 0 ? 0 : Math.round((totalInFlight * 100) / totalLimit);

  const items = (data?.items ?? []).filter((r) => {
    const t = breakerTone(r.breaker.fail_count, r.breaker.threshold, r.breaker.is_broken);
    if (tone !== "all" && t !== tone) return false;
    if (!q.trim()) return true;
    const needle = q.trim().toLowerCase();
    return r.base_url.toLowerCase().includes(needle)
      || r.kind.toLowerCase().includes(needle)
      || r.key_fingerprint.toLowerCase().includes(needle);
  });

  const resetOne = async (id: string) => {
    try {
      const r = await api.resetOneBreaker(id);
      setToast({ type: r.matched ? "ok" : "err", msg: r.matched ? "已清零熔断器" : "未匹配到该上游" });
    } catch (e: any) { setToast({ type: "err", msg: e.message || "清零失败" }); }
    await load();
  };

  const resetAll = async () => {
    setResetAllBusy(true);
    try {
      const r = await api.resetAllBreakers();
      setToast({ type: "ok", msg: `已清零 ${r.cleared} 个上游的熔断器` });
      setResetAllOpen(false);
    } catch (e: any) { setToast({ type: "err", msg: e.message || "清零失败" }); }
    finally { setResetAllBusy(false); await load(); }
  };

  return (
    <div className="space-y-5">
      {/* Toast */}
      {toast && (
        <div className={cn(
          "fixed right-6 top-6 z-50 flex items-center gap-2 rounded-xl px-4 py-3 text-sm shadow-2xl backdrop-blur",
          toast.type === "ok"
            ? "bg-emerald-500/95 text-white ring-1 ring-emerald-400/60"
            : "bg-rose-500/95 text-white ring-1 ring-rose-400/60"
        )}>
          {toast.type === "ok" ? <Check className="h-4 w-4" /> : <ShieldAlert className="h-4 w-4" />}
          <span>{toast.msg}</span>
        </div>
      )}

      {/* 定位说明 */}
      <p className="text-sm text-muted-foreground">
        基于真实流量的熔断 / 并发 / 失败实时监控,问题发生时在此呈现;也可在「上游与模型」页主动发起连通性测试。
      </p>

      {/* 定位说明 + 演示数据入口 */}
      {!demo && !loading && (data?.total ?? 0) === 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-dashed border-border bg-muted/30 px-4 py-3 text-sm">
          <span className="text-muted-foreground">基于真实流量的熔断 / 并发 / 失败实时监控;也可在「上游与模型」页主动发起连通性测试。</span>
          <Button size="sm" variant="outline" onClick={() => {
            demoRef.current = true;
            setDemo(true);
            setData(DEMO_UPSTREAMS);
            setFailures(DEMO_FAILURES);
          }}>加载演示数据</Button>
        </div>
      )}
      {demo && (
        <div className="flex flex-wrap items-center gap-2 rounded-lg border border-dashed border-amber-500/40 bg-amber-500/10 px-4 py-2 text-xs text-amber-700">
          <Sparkles className="h-3.5 w-3.5 shrink-0" />
          当前为模拟数据,仅演示展示效果;真实流量进来后可退出演示恢复实时监控。
          <Button size="sm" variant="ghost" className="h-6 px-2 text-xs" onClick={() => {
            demoRef.current = false;
            setDemo(false);
            load();
          }}>退出演示</Button>
        </div>
      )}

      {/* 顶部总览 */}
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <StatCard
          label="上游总数"
          value={fmt(data?.total ?? 0)}
          sub={(data?.total ?? 0) === 0 ? "尚无访问过的上游" : "被访问过的连接数"}
        />
        <div className={cn(
          "transition-all",
          (data?.broken_count ?? 0) > 0 && "animate-[pulse_2s_ease-in-out_infinite]"
        )}>
          <Card className={cn((data?.broken_count ?? 0) > 0 && "ring-2 ring-rose-500/30 bg-rose-500/[0.02]")}>
            <CardContent className="pt-5">
              <div className="flex items-center justify-between">
                <div className="text-xs text-muted-foreground">熔断中</div>
                <ShieldAlert className={cn("h-4 w-4", (data?.broken_count ?? 0) > 0 ? "text-rose-500" : "text-slate-400")} />
              </div>
              <div className={cn("mono mt-1 text-2xl font-bold tracking-tight",
                (data?.broken_count ?? 0) > 0 ? "text-rose-600" : "text-slate-400")}>
                {fmt(data?.broken_count ?? 0)}
              </div>
              <div className="mt-0.5 text-xs text-muted-foreground">
                {(data?.broken_count ?? 0) > 0 ? "请立即查看红色卡片" : "全部正常 🎉"}
              </div>
            </CardContent>
          </Card>
        </div>
        <StatCard
          label="健康数"
          value={fmt(healthy)}
          sub={healthy > 0 ? "可承接请求的上游" : ""}
        />
        <Card>
          <CardContent className="pt-5">
            <div className="flex items-center justify-between">
              <div className="text-xs text-muted-foreground">全局并发占用</div>
              <Cpu className={cn("h-4 w-4", utilPct >= 80 ? "text-rose-500" : "text-sky-500")} />
            </div>
            <div className="mono mt-1 text-2xl font-bold tracking-tight tabular-nums">
              {totalLimit === 0 ? "∞" : (
                <>
                  {fmt(totalInFlight)}
                  <span className="mx-1 text-base font-normal text-muted-foreground opacity-70">/</span>
                  <span className="text-base font-normal text-muted-foreground">{fmt(totalLimit)}</span>
                </>
              )}
            </div>
            <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-muted">
              <div
                className={cn(
                  "h-full rounded-full bg-gradient-to-r transition-[width] duration-300",
                  utilPct >= 80 ? "from-amber-500 to-rose-500" : "from-sky-500 to-indigo-500"
                )}
                style={{ width: `${totalLimit === 0 ? 100 : utilPct}%` }}
              />
            </div>
            <div className="mt-0.5 text-xs text-muted-foreground tabular-nums">
              {totalLimit === 0 ? "未配置并发上限" : `占用率 ${utilPct}%`}
            </div>
          </CardContent>
        </Card>
      </div>

      {/* 操作条 */}
      <Card>
        <CardHeader className="flex-row flex-wrap items-center justify-between gap-3 space-y-0">
          <CardTitle className="text-base flex min-w-0 items-center gap-2 whitespace-nowrap">
            <Zap className="h-4 w-4 text-primary" />
            上游治理仪表盘
          </CardTitle>
          <div className="flex flex-wrap items-center gap-2">
            <div className="relative">
              <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                className="w-full sm:w-56 pl-8"
                placeholder="搜 base_url / 协议 / 指纹"
                value={q}
                onChange={(e) => setQ(e.target.value)}
              />
            </div>
            <div className="flex items-center gap-0.5 rounded-lg bg-muted p-0.5">
              {FILTERS.map((f) => (
                <button key={f.k} onClick={() => setTone(f.k)}
                  className={cn(
                    "inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
                    tone === f.k ? "bg-background text-foreground shadow-sm" : "text-muted-foreground hover:text-foreground"
                  )}>
                  {f.icon && <f.icon className="h-3 w-3" />}{f.label}
                </button>
              ))}
            </div>
            <div className="flex items-center gap-1 rounded-lg bg-muted p-0.5">
              <button
                onClick={() => setAuto((v) => !v)}
                title={auto ? "暂停自动刷新" : "开启自动刷新"}
                className={cn(
                  "inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
                  auto ? "bg-background text-foreground shadow-sm" : "text-muted-foreground hover:text-foreground"
                )}>
                <RefreshCw className={cn("h-3 w-3", auto && "animate-spin [animation-duration:2s]")} />
                {auto ? "自动" : "已暂停"}
              </button>
              <select
                value={intervalSecs}
                onChange={(e) => setIntervalSecs(Number(e.target.value))}
                disabled={!auto}
                className="rounded-md border-0 bg-transparent px-1.5 py-1 text-xs text-muted-foreground focus:outline-none focus:ring-0 disabled:opacity-50"
              >
                {[2, 5, 10, 30].map((s) => <option key={s} value={s}>{s}s</option>)}
              </select>
            </div>
            <Button size="sm" variant="outline" onClick={load} disabled={loading}>
              <RefreshCw className={cn("h-3.5 w-3.5", loading && "animate-spin")} />
              {loading ? "加载中" : "立即刷新"}
            </Button>
            <Button size="sm" variant="destructive" onClick={() => setResetAllOpen(true)}
              disabled={!data || data.total === 0}>
              <RotateCcw className="h-3.5 w-3.5" />
              全部清零
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          {loading && !data ? (
            <p className="py-10 text-center text-sm text-muted-foreground">加载中…</p>
          ) : err ? (
            <div className="rounded-lg border border-destructive/30 bg-destructive/5 px-4 py-3 text-sm text-destructive">
              {err}
            </div>
          ) : items.length === 0 ? (
            <div className="flex flex-col items-center justify-center py-16 text-center">
              <div className="mb-3 flex h-14 w-14 items-center justify-center rounded-2xl bg-muted">
                <Zap className="h-7 w-7 text-muted-foreground/70" />
              </div>
              <div className="text-sm font-medium text-foreground">
                {(data?.total ?? 0) === 0 ? "尚无访问记录" : "无匹配的上游"}
              </div>
              <div className="mt-1 max-w-sm text-xs text-muted-foreground">
                {(data?.total ?? 0) === 0
                  ? "上游治理在首次调用模型路由后才会记录连接,请先让用户发起一次请求再查看。"
                  : "尝试调整筛选条件或搜索关键词。"}
              </div>
            </div>
          ) : (
            <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4">
              {items.map((r, i) => (
                <UpstreamCard key={`${r.kind}|${r.base_url}|${r.key_fingerprint}|${i}`} row={r} onReset={resetOne} tickMs={250} />
              ))}
            </div>
          )}
        </CardContent>
      </Card>

      {/* ================== 失败审计(路由转移记录) ================== */}
      <Card>
        <CardHeader className="flex-row items-center justify-between gap-3 space-y-0">
          <CardTitle className="text-base flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 text-amber-500" />
            失败审计 · 路由转移记录
            <Badge variant="muted" className="ml-1.5 text-[0.75rem]">
              {(failures?.stored ?? 0).toLocaleString()}
              <span className="mx-1 opacity-50">/</span>
              {failures?.capacity ?? AUDIT_CAP_FALLBACK}
            </Badge>
          </CardTitle>
          <div className="flex items-center gap-2">
            <span className="text-xs text-muted-foreground">显示最近</span>
            <select
              value={failuresLimit}
              onChange={(e) => setFailuresLimit(Number(e.target.value))}
              className="h-8 rounded-md border bg-transparent px-2 text-xs focus:outline-none focus:ring-0"
            >
              {[10, 30, 50, 100, 200].map((n) => <option key={n} value={n}>{n} 条</option>)}
            </select>
            <Button size="sm" variant="outline" onClick={load} disabled={loading}>
              <RefreshCw className={cn("h-3.5 w-3.5", loading && "animate-spin")} />
              刷新
            </Button>
          </div>
        </CardHeader>
        <CardContent className="p-0">
          {!failures || failures.items.length === 0 ? (
            <div className="flex flex-col items-center justify-center py-14 text-center">
              <div className="mb-3 flex h-14 w-14 items-center justify-center rounded-2xl bg-emerald-500/10 ring-1 ring-emerald-500/20">
                <Check className="h-7 w-7 text-emerald-500" />
              </div>
              <div className="text-sm font-medium text-foreground">暂无失败记录 · 全绿中 ✨</div>
              <div className="mt-1 max-w-md text-xs text-muted-foreground">
                每次路由在某个上游遇到 429 / 5xx / 断链就会记一条,按时间倒序保留最多 {(failures?.capacity ?? AUDIT_CAP_FALLBACK).toLocaleString()} 条。
              </div>
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-sm">
                <thead>
                  <tr className="border-b bg-muted/30 text-left text-[0.8rem] uppercase tracking-wider text-muted-foreground">
                    <th className="px-4 py-2.5 font-medium">时间</th>
                    <th className="px-3 py-2.5 font-medium">上游</th>
                    <th className="px-3 py-2.5 font-medium">模型 · 链路</th>
                    <th className="px-3 py-2.5 font-medium">失败计数</th>
                    <th className="px-3 py-2.5 font-medium">错误摘要</th>
                    <th className="px-4 py-2.5 text-right font-medium">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {failures.items.map((r, i) => (
                    <tr key={`${r.ts_ms}-${r.upstream_id}-${i}`} className={cn(
                      "border-b transition-colors hover:bg-muted/30",
                      r.triggered_break && "bg-rose-500/[0.04] hover:bg-rose-500/[0.07]"
                    )}>
                      <td className="px-4 py-3 align-top tabular-nums">
                        <div className="flex flex-col gap-0.5">
                          <span className="text-xs font-medium text-foreground">{fmtRel(r.ts_ms)}</span>
                          <span className="text-[0.75rem] text-muted-foreground" title={new Date(r.ts_ms).toLocaleString()}>
                            {new Date(r.ts_ms).toLocaleString("zh-CN", { hour12: false })}
                          </span>
                        </div>
                      </td>
                      <td className="px-3 py-3 align-top">
                        <div className="flex flex-col gap-1.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge variant="muted" className="text-[0.75rem] uppercase tracking-wider">{r.kind}</Badge>
                            {r.key_fingerprint ? (
                              <Badge variant="muted" className="text-[0.75rem] bg-sky-500/10 text-sky-700 ring-1 ring-sky-500/20"
                                title={`Key 指纹: ${r.key_fingerprint}`}>
                                Key · {r.key_fingerprint.slice(0, 8)}
                              </Badge>
                            ) : (
                              <Badge variant="muted" className="text-[0.75rem] text-slate-500">无 Key</Badge>
                            )}
                            {r.triggered_break && (
                              <span className="inline-flex items-center gap-1 rounded-md bg-rose-500/15 px-1.5 py-0.5 text-[0.75rem] font-semibold text-rose-700 ring-1 ring-rose-500/30">
                                <ShieldAlert className="h-3 w-3" />
                                触发熔断
                              </span>
                            )}
                          </div>
                          <span className="mono text-xs text-muted-foreground break-all" title={r.base_url}>{r.base_url}</span>
                        </div>
                      </td>
                      <td className="px-3 py-3 align-top">
                        <div className="flex flex-col gap-1">
                          <div className="inline-flex w-max items-center gap-1 rounded-md bg-indigo-500/10 px-1.5 py-0.5 text-[0.8rem] font-medium text-indigo-700 ring-1 ring-indigo-500/20"
                            title="用户请求的对外模型名">
                            {r.requested_model || "—"}
                          </div>
                          <span className="text-[0.8rem] text-muted-foreground">
                            {r.path === "chat" ? "聊天补全 /v1/chat/completions" :
                             r.path === "messages" ? "Anthropic Messages /v1/messages" :
                             r.path}
                          </span>
                        </div>
                      </td>
                      <td className="px-3 py-3 align-top">
                        <div className="inline-flex items-center gap-2">
                          <div className="flex h-4 gap-0.5">
                            {Array.from({ length: r.threshold }).map((_, idx) => (
                              <div key={idx} className={cn(
                                "h-full w-3 rounded-sm transition-colors",
                                idx < r.fail_count_after
                                  ? r.triggered_break ? "bg-rose-500" : "bg-amber-500"
                                  : "bg-muted-foreground/15"
                              )} />
                            ))}
                          </div>
                          <span className="tabular-nums text-xs text-muted-foreground">
                            {r.fail_count_after}<span className="opacity-50">/</span>{r.threshold}
                          </span>
                        </div>
                      </td>
                      <td className="px-3 py-3 align-top max-w-md">
                        <div className="group relative">
                          <code className="block max-w-[28rem] truncate rounded-md bg-muted/60 px-2 py-1 text-[0.8rem] text-rose-700 ring-1 ring-rose-500/10"
                            title={r.error_summary}>
                            {r.error_summary || "(无错误描述)"}
                          </code>
                        </div>
                      </td>
                      <td className="px-4 py-3 text-right align-top">
                        <div className="flex justify-end gap-1.5">
                          <Button size="sm" variant="outline"
                            onClick={() => {
                              // 定位:把搜索框设为「协议 + base_url」,筛选保持 all
                              setTone("all");
                              setQ(`${r.kind} ${r.base_url}`);
                              // 滚到页面顶部(上游卡片)
                              window.scrollTo({ top: 0, behavior: "smooth" });
                            }}>
                            <Link2 className="h-3.5 w-3.5" />
                            定位上游
                          </Button>
                          <Button size="sm" variant="secondary" onClick={() => resetOne(r.upstream_id)}>
                            <RotateCcw className="h-3.5 w-3.5" />
                            清零熔断器
                          </Button>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </CardContent>
      </Card>

      {/* 全部清零确认对话框 */}
      <Dialog open={resetAllOpen} onOpenChange={(o) => !o && setResetAllOpen(false)}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle className="inline-flex items-center gap-2">
              <RotateCcw className="h-4 w-4 text-rose-500" />
              清零所有上游熔断器?
            </DialogTitle>
            <DialogDescription>
              手动清除 {data?.total ?? 0} 个上游的连续失败计数。仅建议在你已修复上游故障后使用。
              自动恢复会在 30s 熔断窗结束后由半开探活触发,无需手动干预。
            </DialogDescription>
          </DialogHeader>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setResetAllOpen(false)}>取消</Button>
            <Button variant="destructive" disabled={resetAllBusy} onClick={resetAll}>
              <RotateCcw className={cn("h-4 w-4", resetAllBusy && "animate-spin")} />
              {resetAllBusy ? "处理中…" : "确认全部清零"}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

// ==========================================================================
// 接口指标仪表盘
// ==========================================================================

/** 可选时间窗口(秒):label */
const RANGE_PRESETS: { label: string; secs: number }[] = [
  { label: "最近 5 分钟", secs: 300 },
  { label: "最近 15 分钟", secs: 900 },
  { label: "最近 30 分钟", secs: 1800 },
  { label: "最近 1 小时", secs: 3600 },
  { label: "最近 4 小时", secs: 14400 },
  { label: "最近 12 小时", secs: 43200 },
  { label: "最近 24 小时", secs: 86400 },
  { label: "全部(最多 48h)", secs: 0 },
];

const fmtInt = (n: number) => {
  if (!isFinite(n)) return "0";
  const v = Math.max(0, Math.round(n));
  if (v >= 1_000_000) return (v / 1_000_000).toFixed(2) + "M";
  if (v >= 1_000) return (v / 1_000).toFixed(1) + "K";
  return String(v);
};
const fmtMs = (n: number) => (isFinite(n) ? (n < 1000 ? `${Math.round(n)} ms` : `${(n / 1000).toFixed(2)} s`) : "—");
const fmtPct = (n: number) => (isFinite(n) ? `${(n * 100).toFixed(2)}%` : "—");
const fmtBuckets = (n: number, label: string) => {
  if (!isFinite(n)) return `0 ${label}`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M ${label}`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K ${label}`;
  return `${Math.round(n)} ${label}`;
};

function KpiCard({
  label,
  value,
  sub,
  tone = "default",
}: {
  label: string;
  value: string;
  sub?: string;
  tone?: "default" | "good" | "warn" | "bad" | "info";
}) {
  const toneText: Record<string, string> = {
    default: "text-slate-700",
    good: "text-emerald-700",
    warn: "text-amber-700",
    bad: "text-rose-700",
    info: "text-sky-700",
  };
  return (
    <div className="rounded-xl border bg-gradient-to-br from-slate-50 to-white p-4 shadow-sm border-slate-200 dark:border-slate-800 dark:from-slate-900 dark:to-slate-900/40">
      <div className="text-xs tracking-wide text-slate-500 dark:text-slate-400">{label}</div>
      <div className={cn("mt-1 text-2xl font-semibold tabular-nums", toneText[tone], "dark:text-inherit")}>
        {value}
      </div>
      {sub ? <div className="mt-1 text-xs text-slate-500 tabular-nums dark:text-slate-400">{sub}</div> : null}
    </div>
  );
}

/** 请求量(柱状) + P95 延迟(折线)双轴图 */
function ReqLatencyChart({ points }: { points: MetricsSeriesPoint[] }) {
  const border = cssVar("--color-border", "#e4e4e7");
  const muted = cssVar("--color-muted-foreground", "#71717a");
  const fmtTs = (ts: number) => {
    const d = new Date(ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  };
  const compact = (v: number) => (v >= 1_000_000 ? `${(v / 1_000_000).toFixed(1)}M` : v >= 1_000 ? `${(v / 1_000).toFixed(0)}K` : String(v));
  const option: EChartsCoreOption = {
    grid: { left: 8, right: 8, top: 32, bottom: 0, containLabel: true },
    legend: { top: 0, textStyle: { color: muted, fontSize: 11 }, itemWidth: 14, itemHeight: 8 },
    tooltip: {
      trigger: "axis",
      confine: true,
      formatter: (params: any) => {
        const list = Array.isArray(params) ? params : [params];
        const p = points[list[0]?.dataIndex ?? 0];
        if (!p) return "";
        const rows = list.map((x: any) => `${x.marker} ${x.seriesName} <b>${fmtInt(x.value)}</b>`);
        return [
          `<b>${new Date(p.ts * 1000).toLocaleString()}</b>`,
          ...rows,
          `成功 ${fmtInt(p.success)} · 不可用 <span style="color:#f43f5e">${fmtInt(p.fail_unavailable)}</span>`,
          `P50 ${fmtMs(p.p50_ms)} · P95 <span style="color:#0284c7">${fmtMs(p.p95_ms)}</span> · P99 ${fmtMs(p.p99_ms)}`,
          `IN ${fmtInt(p.input_tokens)} · OUT ${fmtInt(p.output_tokens)} tok`,
        ].join("<br/>");
      },
    },
    xAxis: {
      type: "category", data: points.map((p) => fmtTs(p.ts)), boundaryGap: true,
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 11 },
    },
    yAxis: [
      { type: "value", name: "请求数", nameTextStyle: { color: muted, fontSize: 11 }, splitLine: { lineStyle: { type: "dashed", color: border } }, axisLabel: { color: muted, fontSize: 11, formatter: compact } },
      { type: "value", name: "P95 (ms)", nameTextStyle: { color: "#0284c7", fontSize: 11 }, splitLine: { show: false }, axisLabel: { color: "#0284c7", fontSize: 11, formatter: compact } },
    ],
    series: [
      { name: "请求数", type: "bar", data: points.map((p) => p.requests), barMaxWidth: 22, itemStyle: { color: "#6366f1", opacity: 0.75, borderRadius: [3, 3, 0, 0] } },
      { name: "P95 (ms)", type: "line", yAxisIndex: 1, data: points.map((p) => p.p95_ms), smooth: true, symbol: "circle", symbolSize: 5, itemStyle: { color: "#0ea5e9" }, lineStyle: { width: 2, color: "#0ea5e9" } },
    ],
  };
  return <EChart option={option} height={280} />;
}

/** TPM 时序图:总量(面积) + 输入/输出分解。 */
function TpmChart({ points }: { points: MetricsSeriesPoint[] }) {
  const border = cssVar("--color-border", "#e4e4e7");
  const muted = cssVar("--color-muted-foreground", "#71717a");
  const fmtTs = (ts: number) => {
    const d = new Date(ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  };
  const compact = (v: number) => (v >= 1_000_000 ? `${(v / 1_000_000).toFixed(1)}M` : v >= 1_000 ? `${(v / 1_000).toFixed(0)}K` : String(v));
  const option: EChartsCoreOption = {
    grid: { left: 8, right: 8, top: 32, bottom: 0, containLabel: true },
    legend: { top: 0, textStyle: { color: muted, fontSize: 11 }, itemWidth: 14, itemHeight: 8 },
    tooltip: {
      trigger: "axis",
      confine: true,
      formatter: (params: any) => {
        const list = Array.isArray(params) ? params : [params];
        const rows = list.map((x: any) => `${x.marker} ${x.seriesName} <b>${Number(x.value).toLocaleString()}</b>`);
        return `${list[0]?.axisValue ?? ""}<br/>${rows.join("<br/>")}`;
      },
    },
    xAxis: {
      type: "category", data: points.map((p) => fmtTs(p.ts)), boundaryGap: false,
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 11 },
    },
    yAxis: [
      { type: "value", splitLine: { lineStyle: { type: "dashed", color: border } }, axisLabel: { color: muted, fontSize: 11, formatter: compact } },
    ],
    series: [
      { name: "总 tokens (IN+OUT)", type: "line", data: points.map((p) => p.input_tokens + p.output_tokens), smooth: true, symbol: "none", itemStyle: { color: "#10b981" }, lineStyle: { width: 2.5, color: "#10b981" }, areaStyle: { color: "#10b981", opacity: 0.12 } },
      { name: "仅 IN tokens", type: "line", data: points.map((p) => p.input_tokens), smooth: true, symbol: "none", itemStyle: { color: "#6366f1" }, lineStyle: { width: 2, color: "#6366f1" } },
    ],
  };
  return <EChart option={option} height={240} />;
}

// ---- 实时监控 Tab:5s 轮询在途并发/排队/QPS/成功率/token 吞吐 + 并发用户列表 ----
/** 实时采样单条记录(来自 /metrics/realtime,5s 一拍) */
interface RtUser {
  id: string; username: string; in_flight: number; limit: number; waiting: number;
}
interface RtSample {
  ts: number; active: number; requests_5m: number; success_rate: number;
  qps: number; tokens_per_sec: number; tpm: number; avg_ms: number; p95_ms: number;
  queue?: { waiting: number };
  users?: RtUser[];
}

/** 采样历史长度:60 点 × 5s = 近 5 分钟迷你趋势 */
const RT_HISTORY = 60;

/** 迷你趋势线(内联 SVG,无图表库开销;单值/空数据时画平线) */
function Sparkline({ values, color }: { values: number[]; color: string }) {
  const w = 120, h = 30;
  const pts = values.length >= 2 ? values : [];
  if (pts.length < 2) {
    return (
      <svg viewBox={`0 0 ${w} ${h}`} className="h-7 w-full" preserveAspectRatio="none">
        <line x1="0" y1={h - 2} x2={w} y2={h - 2} stroke="currentColor" strokeWidth="1" className="text-slate-200 dark:text-slate-700" />
      </svg>
    );
  }
  const max = Math.max(...pts);
  const min = Math.min(...pts);
  const span = max - min;
  const coords = pts.map((v, i) => {
    const x = (i / (pts.length - 1)) * w;
    const y = span < 1e-9 ? h - 2 : h - 2 - ((v - min) / span) * (h - 6);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  return (
    <svg viewBox={`0 0 ${w} ${h}`} className="h-7 w-full" preserveAspectRatio="none">
      <polyline points={coords.join(" ")} fill="none" stroke={color} strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round" />
    </svg>
  );
}

/**
 * 实时监控卡片区(5s 轮询):6 张指标卡,每卡带 5 分钟采样历史的迷你趋势线。
 * 取代原单行指标条 —— 单行在大屏上拥挤、在窄屏上换行错位,卡片结构信息层级更清晰,
 * 且成功率/P95 带阈值色与异常横幅,告警一眼可见。
 */
function RealtimeCards() {
  const [d, setD] = useState<RtSample | null>(null);
  const [hist, setHist] = useState<RtSample[]>([]);
  const [live, setLive] = useState(true);
  const [err, setErr] = useState(false);

  useEffect(() => {
    if (!live) return;
    let cancelled = false;
    const load = async () => {
      try {
        const r = await api.metricsRealtime();
        if (cancelled) return;
        setD(r);
        setErr(false);
        setHist((p) => [...p.slice(-(RT_HISTORY - 1)), r]);
      } catch { if (!cancelled) setErr(true); }
    };
    load();
    const t = setInterval(load, 5000);
    return () => { cancelled = true; clearInterval(t); };
  }, [live]);

  // 窗口内没有请求时 success_rate 没有意义(后端除零兜底为 0),不能当成"全部失败"报警。
  const noTraffic = !!d && d.requests_5m === 0;
  const srColor = !d ? "#64748b" : noTraffic ? "#94a3b8" : d.success_rate >= 0.99 ? "#10b981" : d.success_rate >= 0.9 ? "#f59e0b" : "#f43f5e";
  const waiting = d?.queue?.waiting ?? 0;
  const cards: { label: string; value: string; sub: string; color: string; spark: number[]; title: string }[] = d ? [
    { label: "在途并发", value: String(d.active), sub: "此刻处理中", color: "#6366f1", spark: hist.map((h) => h.active), title: "此刻正在处理中的请求数(含流式)" },
    { label: "排队中", value: String(waiting), sub: waiting > 0 ? "并发满员排队等待" : "无排队", color: waiting > 0 ? "#f59e0b" : "#94a3b8", spark: hist.map((h) => h.queue?.waiting ?? 0), title: "因用户并发满员而排队等待的请求数(排队上限 defaults.user_queue_wait_ms)" },
    { label: "QPS", value: d.qps.toFixed(2), sub: "近 5 分钟均值", color: "#0ea5e9", spark: hist.map((h) => h.qps), title: "近 5 分钟平均每秒请求数" },
    { label: "成功率", value: noTraffic ? "—" : `${(d.success_rate * 100).toFixed(1)}%`, sub: noTraffic ? "近 5 分钟无请求" : d.success_rate < 0.9 ? "低于 90% 阈值" : "近 5 分钟", color: srColor, spark: hist.map((h) => h.success_rate * 100), title: "近 5 分钟成功请求占比" },
    { label: "Token/s", value: Math.round(d.tokens_per_sec).toLocaleString(), sub: `TPM ${Math.round(d.tpm).toLocaleString()}`, color: "#8b5cf6", spark: hist.map((h) => h.tokens_per_sec), title: "近 5 分钟平均每秒 token 吞吐" },
    { label: "请求数", value: d.requests_5m.toLocaleString(), sub: "近 5 分钟累计", color: "#64748b", spark: hist.map((h) => h.requests_5m), title: "近 5 分钟总请求数" },
  ] : [];

  return (
    <div className="space-y-3">
      {/* 状态行:LIVE 指示 / 采样时间 / 暂停控制 */}
      <div className="flex flex-wrap items-center gap-2 text-xs text-slate-500 dark:text-slate-400">
        <span className="flex items-center gap-1.5 font-semibold text-slate-700 dark:text-slate-200">
          <span className="relative flex h-2 w-2">
            {live && <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-emerald-400 opacity-75" />}
            <span className={cn("relative inline-flex h-2 w-2 rounded-full", live ? "bg-emerald-500" : "bg-slate-400")} />
          </span>
          {live ? "实时" : "已暂停"}
        </span>
        {d && <span>采样于 {fmtTimeLocal(d.ts)}</span>}
        <span>· 每 5 秒一拍,窗口指标为近 5 分钟</span>
        {err && <span className="text-rose-600">获取失败,重试中…</span>}
        <button
          className="ml-auto rounded-md border border-slate-200 px-2 py-1 text-[0.8rem] text-slate-500 transition hover:bg-slate-50 dark:border-slate-700 dark:text-slate-400 dark:hover:bg-slate-800"
          onClick={() => setLive((v) => !v)}
        >
          {live ? "暂停刷新" : "恢复刷新(5s)"}
        </button>
      </div>
      {/* 异常横幅:成功率跌破 90% 时提示。窗口内没有请求时不报(0% 只是除零兜底)。 */}
      {d && !noTraffic && d.success_rate < 0.9 && (
        <div className="flex items-center gap-2 rounded-lg border border-rose-300/50 bg-rose-500/10 px-3 py-2 text-sm text-rose-700 dark:border-rose-500/30 dark:text-rose-400">
          <AlertTriangle className="h-4 w-4 shrink-0" />
          近 5 分钟成功率 {(d.success_rate * 100).toFixed(1)}%,低于 90% 阈值 —— 请到「上游监控」查看熔断 / 失败详情
        </div>
      )}
      {/* 指标卡区 */}
      <div className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-6">
        {d ? cards.map((c) => (
          <div key={c.label} title={c.title} className="rounded-xl border border-slate-200 bg-white px-3.5 py-3 shadow-sm dark:border-slate-800 dark:bg-slate-900">
            <div className="text-[0.8rem] font-medium uppercase tracking-wide text-slate-400">{c.label}</div>
            <div className="mono mt-0.5 text-2xl font-semibold leading-tight" style={{ color: c.color }}>{c.value}</div>
            <div className="mt-0.5 text-[0.8rem] text-slate-400">{c.sub}</div>
            <div className="mt-2">
              <Sparkline values={c.spark} color={c.color} />
            </div>
          </div>
        )) : !err ? (
          Array.from({ length: 6 }).map((_, i) => (
            <div key={i} className="h-[130px] animate-pulse rounded-xl border border-slate-200 bg-muted/40 dark:border-slate-800" />
          ))
        ) : null}
      </div>
      {/* 并发用户列表:哪些用户正在并发使用(在途/排队,随 5s 采样同步刷新) */}
      <div className="rounded-xl border border-slate-200 bg-white shadow-sm dark:border-slate-800 dark:bg-slate-900">
        <div className="flex items-center justify-between border-b border-slate-100 px-4 py-2.5 dark:border-slate-800">
          <p className="text-sm font-semibold text-slate-800 dark:text-slate-100">并发用户</p>
          <span className="text-[0.8rem] text-slate-400">{d?.users?.length ?? 0} 个用户在途/排队</span>
        </div>
        {d && (d.users?.length ?? 0) > 0 ? (
          <table className="w-full text-sm">
            <thead>
              <tr className="border-b border-slate-100 text-left text-[0.8rem] uppercase tracking-wide text-slate-400 dark:border-slate-800">
                <th className="px-4 py-2 font-medium">用户</th>
                <th className="px-4 py-2 font-medium">在途</th>
                <th className="px-4 py-2 font-medium">并发上限</th>
                <th className="px-4 py-2 font-medium">排队</th>
                <th className="px-4 py-2 font-medium">占用</th>
              </tr>
            </thead>
            <tbody>
              {d.users!.map((u) => {
                const pct = u.limit > 0 ? Math.min(100, Math.round((u.in_flight / u.limit) * 100)) : 0;
                return (
                  <tr key={u.id} className="border-b border-slate-50 last:border-0 dark:border-slate-800/60">
                    <td className="px-4 py-2 font-medium text-slate-800 dark:text-slate-100">{u.username || u.id.slice(0, 8)}</td>
                    <td className="mono px-4 py-2">{u.in_flight}</td>
                    <td className="mono px-4 py-2 text-slate-500">{u.limit > 0 ? u.limit : "不限"}</td>
                    <td className="mono px-4 py-2">
                      {u.waiting > 0 ? <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[0.8rem] font-medium text-amber-600">{u.waiting} 排队中</span> : <span className="text-slate-300">—</span>}
                    </td>
                    <td className="px-4 py-2">
                      <div className="h-1.5 w-28 overflow-hidden rounded-full bg-slate-100 dark:bg-slate-800">
                        <div
                          className={cn("h-full rounded-full", u.limit > 0 && pct >= 90 ? "bg-rose-500" : u.limit > 0 && pct >= 70 ? "bg-amber-500" : "bg-indigo-500")}
                          style={{ width: `${u.limit > 0 ? Math.max(pct, 4) : 0}%` }}
                        />
                      </div>
                      <span className="ml-2 text-[0.8rem] text-slate-400">{u.limit > 0 ? `${pct}%` : ""}</span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        ) : (
          <p className="px-4 py-6 text-center text-sm text-slate-400">
            {d ? "当前没有用户正在并发使用" : "等待采样…"}
          </p>
        )}
      </div>
    </div>
  );
}

function MetricsPanel() {
  const [range, setRange] = useState<number>(3600);
  const [busy, setBusy] = useState(false);
  const [data, setData] = useState<MetricsDashboardResp | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  // 页面两 Tab:「实时监控」5s 采样看当下;「趋势统计」看窗口聚合。
  const [tab, setTab] = useState<"live" | "trend">("live");

  useEffect(() => {
    if (tab !== "trend") return; // 实时 Tab 不拉趋势数据
    let cancelled = false;
    (async () => {
      setBusy(true);
      setErr(null);
      try {
        const d = await api.metricsDashboard(range === 0 ? undefined : range, 10);
        if (cancelled) return;

        // ============== 数据完整性门禁 ==============
        // 按 Experience 435821:接口返回半成品或缺字段时拒绝 setState,避免 UI 抖动/NaN。
        const bad =
          !d ||
          typeof d !== "object" ||
          !("summary" in d) ||
          !d.summary ||
          !("series" in d) ||
          !Array.isArray(d.series) ||
          !("upstreams" in d) ||
          !Array.isArray(d.upstreams) ||
          typeof d.summary.requests !== "number" ||
          typeof d.summary.success_rate !== "number" ||
          typeof d.summary.rps !== "number" ||
          typeof d.summary.tpm !== "number";
        if (bad) {
          setErr("接口返回格式不完整,已拒绝本次刷新");
          return;
        }
        // 额外防 NaN/Infinity:把 summary 里非有限数强制置 0
        const s = d.summary;
        const sanitize = (n: number) => (Number.isFinite(n) ? n : 0);
        const s2: typeof s = {
          ...s,
          requests: sanitize(s.requests),
          success_rate: sanitize(s.success_rate),
          rps: sanitize(s.rps),
          tpm: sanitize(s.tpm),
          input_tokens: sanitize(s.input_tokens),
          output_tokens: sanitize(s.output_tokens),
          fail_unavailable: sanitize(s.fail_unavailable),
          fail_other: sanitize(s.fail_other),
          avg_ms: sanitize(s.avg_ms),
          p50_ms: sanitize(s.p50_ms),
          p95_ms: sanitize(s.p95_ms),
          p99_ms: sanitize(s.p99_ms),
          range_secs: sanitize(s.range_secs),
          sampled_at: sanitize(s.sampled_at),
        };
        const series2: MetricsSeriesPoint[] = (d.series || [])
          .filter((p: any) => p && typeof p.ts === "number" && typeof p.requests === "number")
          .map((p: any) => ({
            ts: sanitize(p.ts),
            requests: sanitize(p.requests),
            success: sanitize(p.success),
            fail_unavailable: sanitize(p.fail_unavailable),
            fail_other: sanitize(p.fail_other),
            input_tokens: sanitize(p.input_tokens),
            output_tokens: sanitize(p.output_tokens),
            avg_ms: sanitize(p.avg_ms),
            p50_ms: sanitize(p.p50_ms),
            p95_ms: sanitize(p.p95_ms),
            p99_ms: sanitize(p.p99_ms),
          }));
        const ups2: MetricsUpstreamRow[] = (d.upstreams || [])
          .filter(
            (u: any) =>
              u && typeof u.upstream_id === "string" && typeof u.requests === "number"
          )
          .map((u: any) => ({
            upstream_id: u.upstream_id,
            kind: u.kind ?? "",
            base_url: u.base_url ?? "",
            key_fingerprint: u.key_fingerprint ?? "",
            requests: sanitize(u.requests),
            success_rate: sanitize(u.success_rate),
            tpm: sanitize(u.tpm),
            avg_ms: sanitize(u.avg_ms),
            p99_ms: sanitize(u.p99_ms),
            fail_unavailable: sanitize(u.fail_unavailable),
          }));
        setData({
          ...d,
          range_secs: sanitize(d.range_secs),
          sampled_at: sanitize(d.sampled_at),
          summary: s2,
          series: series2,
          upstreams: ups2,
        });
      } catch (e: any) {
        if (cancelled) return;
        setErr(e?.message ?? "读取失败");
      } finally {
        if (!cancelled) setBusy(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [range, tick, tab]);

  // 15s 自动刷新仅在趋势 Tab 生效;实时 Tab 由 RealtimeCards 自带 5s 采样,避免双路轮询空转。
  useEffect(() => {
    if (tab !== "trend") return;
    const t = window.setInterval(() => setTick((x) => x + 1), 15_000);
    return () => window.clearInterval(t);
  }, [tab]);

  const s = data?.summary;
  const series = data?.series ?? [];
  const ups = data?.upstreams ?? [];

  return (
    <div className="space-y-4">
      <div className="flex flex-col gap-3 md:flex-row md:items-center md:justify-between">
        <div className="flex items-center gap-3">
          <h2 className="text-xl font-semibold text-slate-900 dark:text-slate-100">实时监控</h2>
          <div className="flex w-fit items-center gap-1 rounded-xl border border-slate-200 bg-white p-1 shadow-sm dark:border-slate-800 dark:bg-slate-900">
            {([["live", "实时监控"], ["trend", "趋势统计"]] as const).map(([key, label]) => (
              <button
                key={key}
                onClick={() => setTab(key)}
                className={cn(
                  "rounded-lg px-3.5 py-1.5 text-sm font-medium transition",
                  tab === key ? "bg-indigo-600 text-white shadow" : "text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
                )}
              >
                {label}
              </button>
            ))}
          </div>
        </div>
        {tab === "trend" && (
          <div className="flex flex-wrap items-center gap-2">
            <div className="flex flex-wrap gap-1 rounded-lg border border-slate-200 bg-white p-1 text-xs shadow-sm dark:border-slate-800 dark:bg-slate-900">
              {RANGE_PRESETS.map((p) => (
                <button
                  key={p.secs}
                  onClick={() => setRange(p.secs)}
                  className={cn(
                    "rounded-md px-2.5 py-1 transition",
                    range === p.secs
                      ? "bg-indigo-600 text-white shadow"
                      : "text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
                  )}
                >
                  {p.label}
                </button>
              ))}
            </div>
            <Button variant="ghost" size="sm" onClick={() => setTick((x) => x + 1)} disabled={busy} className="gap-1">
              <RefreshCw className={cn("h-4 w-4", busy && "animate-spin")} />
              刷新
            </Button>
          </div>
        )}
      </div>

      {/* 两个 Tab 均保持挂载,仅用 CSS 切换显隐:切回时采样历史/趋势数据不丢失 */}
      <div className={tab === "live" ? "" : "hidden"}>
        <RealtimeCards />
      </div>
      <div className={tab === "trend" ? "" : "hidden"}>
      {/* 窗口趋势分析区 */}
      <p className="pt-2 text-xs font-semibold uppercase tracking-wider text-slate-400">
        窗口趋势分析({RANGE_PRESETS.find((p) => p.secs === range)?.label ?? "自定义"})
      </p>

      {err ? (
        <div className="rounded-lg border border-rose-200 bg-rose-50 p-3 text-sm text-rose-700">读取失败：{err}</div>
      ) : null}

      <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
        <KpiCard
          label="请求量"
          value={fmtInt(s?.requests ?? 0)}
          sub={`RPS ${(s?.rps ?? 0).toFixed(2)} · 窗口 ${
            (s?.range_secs ?? 0) >= 3600
              ? `${((s?.range_secs ?? 0) / 3600).toFixed(1)}h`
              : `${s?.range_secs ?? 0}s`
          }`}
          tone="info"
        />
        <KpiCard
          label="成功率"
          value={fmtPct(s?.success_rate ?? 0)}
          sub={
            (s?.fail_unavailable ?? 0) + (s?.fail_other ?? 0) > 0
              ? `不可用 ${fmtInt(s?.fail_unavailable ?? 0)} · 其他 ${fmtInt(s?.fail_other ?? 0)}`
              : "全部成功 ✓"
          }
          tone={(s?.success_rate ?? 1) >= 0.99 ? "good" : (s?.success_rate ?? 1) >= 0.95 ? "warn" : "bad"}
        />
        <KpiCard
          label="TPM (吞吐)"
          value={fmtBuckets(s?.tpm ?? 0, "/min")}
          sub={`IN ${fmtBuckets(s?.input_tokens ?? 0, "")} · OUT ${fmtBuckets(s?.output_tokens ?? 0, "")}`}
          tone="default"
        />
        <KpiCard
          label="延迟 P95"
          value={fmtMs(s?.p95_ms ?? 0)}
          sub={`avg ${fmtMs(s?.avg_ms ?? 0)} · P50 ${fmtMs(s?.p50_ms ?? 0)} · P99 ${fmtMs(s?.p99_ms ?? 0)}`}
          tone={(s?.p95_ms ?? 0) < 2000 ? "good" : (s?.p95_ms ?? 0) < 8000 ? "warn" : "bad"}
        />
      </div>

      <div className="grid gap-4 xl:grid-cols-2">
        <Card>
          <CardHeader className="pb-2">
            <CardTitle className="text-base">请求量(柱状) + P95 延迟(折线)</CardTitle>
            <CardDescription className="text-xs">悬停查看单桶明细。</CardDescription>
          </CardHeader>
          <CardContent className="px-2">
            {series.length === 0 ? (
              <div className="flex h-[260px] items-center justify-center text-sm text-slate-400">
                暂无数据 · 发起一次模型请求即可
              </div>
            ) : (
              <ReqLatencyChart points={series} />
            )}
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="pb-2">
            <CardTitle className="text-base">Tokens 吞吐时序</CardTitle>
            <CardDescription className="text-xs">输入(紫) vs 输入+输出(绿)；单位:每桶累计 tokens。</CardDescription>
          </CardHeader>
          <CardContent className="px-2">
            {series.length === 0 ? (
              <div className="flex h-[220px] items-center justify-center text-sm text-slate-400">暂无数据</div>
            ) : (
              <TpmChart points={series} />
            )}
          </CardContent>
        </Card>
      </div>

      <Card>
        <CardHeader className="pb-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="text-base">上游排行榜 Top {ups.length}</CardTitle>
              <CardDescription className="text-xs">按窗口内总请求数降序。</CardDescription>
            </div>
            <div className="text-xs text-slate-500 tabular-nums">
              {data?.sampled_at ? `采样于 ${new Date(data.sampled_at * 1000).toLocaleString()}` : ""}
            </div>
          </div>
        </CardHeader>
        <CardContent>
          <div className="overflow-x-auto">
            <table className="w-full min-w-[920px] border-collapse text-sm">
              <thead>
                <tr className="text-left text-xs uppercase tracking-wider text-slate-500">
                  <th className="border-b px-3 py-2">#</th>
                  <th className="border-b px-3 py-2">上游 (kind / base_url / key)</th>
                  <th className="border-b px-3 py-2 text-right">请求</th>
                  <th className="border-b px-3 py-2 text-right">成功率</th>
                  <th className="border-b px-3 py-2 text-right">TPM</th>
                  <th className="border-b px-3 py-2 text-right">平均延迟</th>
                  <th className="border-b px-3 py-2 text-right">P99</th>
                  <th className="border-b px-3 py-2 text-right">不可用(次)</th>
                </tr>
              </thead>
              <tbody>
                {ups.length === 0 ? (
                  <tr>
                    <td colSpan={8} className="px-3 py-10 text-center text-slate-400">
                      暂无上游数据 · 调用一次模型即可
                    </td>
                  </tr>
                ) : (
                  ups.map((u, i) => {
                    const ok = u.success_rate;
                    const toneRow =
                      ok >= 0.99
                        ? ""
                        : ok >= 0.95
                        ? "bg-amber-50/40 dark:bg-amber-900/10"
                        : "bg-rose-50/40 dark:bg-rose-900/10";
                    return (
                      <tr key={u.upstream_id} className={toneRow}>
                        <td className="border-b px-3 py-2 font-mono text-xs text-slate-400 tabular-nums">
                          {i + 1}
                        </td>
                        <td className="border-b px-3 py-2">
                          <div className="flex flex-wrap items-center gap-2 text-xs">
                            <span
                              className={cn(
                                "rounded px-1.5 py-0.5 font-semibold",
                                u.kind.toLowerCase().includes("openai")
                                  ? "bg-indigo-100 text-indigo-700 dark:bg-indigo-900/40 dark:text-indigo-200"
                                  : "bg-emerald-100 text-emerald-700 dark:bg-emerald-900/40 dark:text-emerald-200"
                              )}
                            >
                              {u.kind}
                            </span>
                            <span
                              className="max-w-[260px] truncate font-mono text-slate-700 dark:text-slate-200"
                              title={u.base_url}
                            >
                              {u.base_url}
                            </span>
                            <span
                              className="rounded bg-slate-100 px-1.5 py-0.5 font-mono text-[0.75rem] text-slate-500 dark:bg-slate-800 dark:text-slate-400"
                              title="key fingerprint"
                            >
                              {u.key_fingerprint}
                            </span>
                          </div>
                          <div
                            className="mt-1 truncate font-mono text-[0.75rem] text-slate-400"
                            title={u.upstream_id}
                          >
                            {u.upstream_id}
                          </div>
                        </td>
                        <td className="border-b px-3 py-2 text-right tabular-nums">{fmtInt(u.requests)}</td>
                        <td
                          className={cn(
                            "border-b px-3 py-2 text-right tabular-nums font-semibold",
                            ok >= 0.99
                              ? "text-emerald-600 dark:text-emerald-400"
                              : ok >= 0.95
                              ? "text-amber-600 dark:text-amber-400"
                              : "text-rose-600 dark:text-rose-400"
                          )}
                        >
                          {fmtPct(ok)}
                        </td>
                        <td className="border-b px-3 py-2 text-right tabular-nums">
                          {fmtBuckets(u.tpm, "")}
                        </td>
                        <td className="border-b px-3 py-2 text-right tabular-nums text-slate-600 dark:text-slate-300">
                          {fmtMs(u.avg_ms)}
                        </td>
                        <td
                          className={cn(
                            "border-b px-3 py-2 text-right tabular-nums",
                            u.p99_ms < 2000
                              ? "text-slate-700 dark:text-slate-200"
                              : u.p99_ms < 8000
                              ? "text-amber-600 dark:text-amber-400"
                              : "text-rose-600 dark:text-rose-400"
                          )}
                        >
                          {fmtMs(u.p99_ms)}
                        </td>
                        <td
                          className={cn(
                            "border-b px-3 py-2 text-right tabular-nums",
                            u.fail_unavailable === 0
                              ? "text-slate-400"
                              : "font-semibold text-rose-600 dark:text-rose-400"
                          )}
                        >
                          {fmtInt(u.fail_unavailable)}
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        </CardContent>
      </Card>
      </div>
    </div>
  );
}

// ======================== 请求链路追踪 ========================

function attemptStatusColor(status: number): string {
  if (status === 200) return "text-emerald-600 bg-emerald-50 ring-emerald-200";
  if (status === -1) return "text-amber-600 bg-amber-50 ring-amber-200";
  if (status === 499) return "text-sky-600 bg-sky-50 ring-sky-200";
  if (status >= 500) return "text-rose-600 bg-rose-50 ring-rose-200";
  if (status > 0) return "text-orange-600 bg-orange-50 ring-orange-200";
  return "text-muted-foreground bg-muted";
}

function attemptStatusLabel(status: number): string {
  if (status === 200) return "200 OK";
  if (status === -1) return "熔断跳过";
  if (status === 499) return "499 客户端中断";
  if (status === 503) return "503 不可用";
  if (status === 0) return "未尝试";
  return `${status}`;
}

// 变更方法配色:DELETE 红(最危险)、PUT/PATCH 黄(修改)、POST 靛(新建)。
function auditMethodColor(m: string): string {
  if (m === "DELETE") return "bg-rose-500/10 text-rose-700 ring-1 ring-rose-500/20";
  if (m === "PUT" || m === "PATCH") return "bg-amber-500/10 text-amber-700 ring-1 ring-amber-500/20";
  return "bg-indigo-500/10 text-indigo-700 ring-1 ring-indigo-500/20";
}

function AuditPanel() {
  const [rows, setRows] = useState<AuditLogRow[]>([]);
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState("");
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [total, setTotal] = useState(0);

  const load = async () => {
    setLoading(true); setErr("");
    try {
      const r = await api.auditLogs(page, pageSize);
      setRows(r.data); setTotal(r.total);
    } catch (e: any) {
      setErr(e?.message || "加载失败");
    } finally { setLoading(false); }
  };

  useEffect(() => { load(); }, [page, pageSize]);

  const fmtTime = (ts: number) => new Date(ts * 1000).toLocaleString("zh-CN", { hour12: false });

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <div>
              <CardTitle className="text-base">操作审计({loading ? "…" : total})</CardTitle>
              <p className="mt-1 text-xs text-muted-foreground">记录管理后台的人工操作（谁、何时、从哪个 IP 改了什么配置）与登录行为。数据面 API 调用的自动追踪在「请求链路」。</p>
            </div>
            <Button size="sm" variant="outline" className="h-8" onClick={() => load()}>
              <RefreshCw className="h-3.5 w-3.5" />
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          {err ? (
            <div className="flex flex-col items-center gap-2 py-8">
              <p className="text-sm text-destructive">{err}</p>
              <Button size="sm" variant="outline" onClick={() => load()}>重试</Button>
            </div>
          ) : loading ? (
            <p className="text-sm text-muted-foreground">加载中…</p>
          ) : rows.length === 0 ? (
            <p className="text-sm text-muted-foreground">暂无审计记录</p>
          ) : (
            <>
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>时间</TableHead>
                    <TableHead>操作者</TableHead>
                    <TableHead>方法</TableHead>
                    <TableHead>路径</TableHead>
                    <TableHead>状态</TableHead>
                    <TableHead>IP</TableHead>
                    <TableHead className="text-right">耗时</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {rows.map((r, i) => (
                    <TableRow key={i}>
                      <TableCell className="mono text-xs whitespace-nowrap">{fmtTime(r.ts)}</TableCell>
                      <TableCell className="text-xs font-medium">{r.actor}</TableCell>
                      <TableCell>
                        <span className={cn("inline-flex items-center rounded-md px-1.5 py-0.5 text-[0.75rem] font-semibold", auditMethodColor(r.method))}>
                          {r.method}
                        </span>
                      </TableCell>
                      <TableCell className="mono max-w-[320px] truncate text-xs" title={r.path}>{r.path}</TableCell>
                      <TableCell>
                        <span className={cn("inline-flex items-center rounded-md px-1.5 py-0.5 text-[0.75rem] font-semibold ring-1 ring-inset", attemptStatusColor(r.status))}>
                          {r.status}
                        </span>
                      </TableCell>
                      <TableCell className="mono text-xs text-muted-foreground">{r.ip}</TableCell>
                      <TableCell className="text-right text-xs whitespace-nowrap">{r.latency_ms}ms</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
              <PaginationBar page={page} pageSize={pageSize} total={total} onPageChange={setPage} onPageSizeChange={(s) => { setPage(1); setPageSize(s); }} />
            </>
          )}
        </CardContent>
      </Card>
    </div>
  );
}

/** 耗时分解:总耗时 = 上游耗时(最终成功尝试) + 网关耗时(认证/路由/编排/回传)。 */
/** 链路耗时拆分:总 / 上游(首响应) / token 消耗(流式生成) / 网关(其余处理)。
 * 口径:总 = 上游 + token消耗 + 网关;流式下下游回传与 token 生成同步进行,不单列。 */
function splitLatency(r: { latency_ms: number; stream: boolean; first_byte_ms: number | null; attempts: RequestAttempt[] }) {
  const ok = r.attempts.find((a) => a.status === 200);
  const upstream = ok?.latency_ms ?? 0;
  const generate = r.stream && r.first_byte_ms != null ? Math.max(0, r.latency_ms - r.first_byte_ms) : null;
  const gateway = Math.max(0, r.latency_ms - upstream - (generate ?? 0));
  const retryMs = r.attempts.filter((a) => a.status !== 200 && a.status !== -1 && a.latency_ms > 0).reduce((s, a) => s + a.latency_ms, 0);
  return { upstream, generate, gateway, retryMs };
}


/** 耗时数字色阶:快速=常规,慢速=琥珀,极慢=红。 */
const latencyTone = (ms: number | null) =>
  ms == null ? "text-muted-foreground" : ms < 1000 ? "" : ms < 5000 ? "text-amber-600 dark:text-amber-400" : "text-rose-600 dark:text-rose-400";

function LatencyBreakdown({ row }: { row: RequestLogRow }) {
  const { upstream, generate, gateway, retryMs } = splitLatency(row);
  const pct = (v: number) => (row.latency_ms > 0 ? Math.min(100, Math.round((v * 100) / row.latency_ms)) : 0);
  return (
    <div className="space-y-1.5">
      <p className="text-xs font-medium text-muted-foreground">耗时分解</p>
      {row.latency_ms > 0 ? (
        <div className="flex h-2 w-full max-w-md overflow-hidden rounded-full bg-muted">
          <div className="h-full bg-sky-500/80" style={{ width: `${pct(upstream)}%` }} title={`上游 ${fmtMs(upstream)}`} />
          {generate != null && <div className="h-full bg-violet-500/70" style={{ width: `${pct(generate)}%` }} title={`token 消耗 ${fmtMs(generate)}`} />}
          <div className="h-full bg-slate-400/60" style={{ width: `${pct(gateway)}%` }} title={`网关 ${fmtMs(gateway)}`} />
        </div>
      ) : null}
      <div className="flex flex-wrap gap-x-4 gap-y-0.5 text-xs text-muted-foreground">
        <span>请求总耗时 <span className="mono text-foreground">{fmtMs(row.latency_ms)}</span></span>
        <span title="上游建连并返回首个响应的耗时(成功尝试)">上游耗时 <span className={cn("mono", latencyTone(upstream || null))}>{fmtMs(upstream)}</span></span>
        {generate != null && <span title="流式:上游首块到达后持续生成/回传 tokens 的耗时;下游回传与之同步">token 消耗 <span className="mono text-foreground">{fmtMs(generate)}</span></span>}
        <span title="网关侧处理:鉴权/路由/改写/计费等(含未拆分余量)">网关耗时 <span className="mono text-foreground">{fmtMs(gateway)}</span></span>
        {retryMs > 0 && <span title="失败尝试(重试)累计耗时,已计入总耗时">含失败重试 <span className="mono text-foreground">{fmtMs(retryMs)}</span></span>}
      </div>
    </div>
  );
}

function RequestLogPanel() {
  const [rows, setRows] = useState<RequestLogRow[]>([]);
  const [q, setQ] = useState("");
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState("");
  // 详情改为右侧抽屉(手风琴分区),不再嵌在表格行内
  const [detail, setDetail] = useState<RequestLogRow | null>(null);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [total, setTotal] = useState(0);
  // 状态筛选:all=全部 ok=仅成功 fail=仅失败 其余=精确状态码
  const [statusSel, setStatusSel] = useState<string>("all");
  const [hours, setHours] = useState<number | null>(null);
  // 时间筛选:preset=快捷项 custom=自定义起止(datetime-local)
  const [timeMode, setTimeMode] = useState<"preset" | "custom">("preset");
  const [fromLocal, setFromLocal] = useState("");
  const [toLocal, setToLocal] = useState("");
  // 筛选:用户(下拉选用户名,按 user_id 精确过滤) + 模型(下拉选对外模型名)
  const [fUser, setFUser] = useState("");
  const [fModel, setFModel] = useState("");
  const [userRows, setUserRows] = useState<UserRow[]>([]);
  const [modelNames, setModelNames] = useState<string[]>([]);
  const qRef = useRef("");
  const userRef = useRef("");
  const modelRef = useRef("");
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const userTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const modelTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // 自定义时间:datetime-local → unix 秒;起止齐备才生效
  const fromTs = timeMode === "custom" && fromLocal ? Math.floor(new Date(fromLocal).getTime() / 1000) : null;
  const toTs = timeMode === "custom" && toLocal ? Math.floor(new Date(toLocal).getTime() / 1000) : null;
  const statusFilter = statusSel === "ok" ? false : statusSel === "fail" ? true : null;
  const statuses = ["400", "401", "403", "405", "429", "500", "502", "503"].includes(statusSel) ? [Number(statusSel)] : null;
  // 筛选签名:依赖变化即重查(自定义时间以字符串比较触发)
  const filterKey = `${statusSel}|${hours}|${fromLocal}|${toLocal}`;

  const load = async () => {
    setLoading(true); setErr("");
    try {
      const r = await api.requestLogs(
        qRef.current || undefined, page, pageSize,
        statusFilter,
        hours,
        userRef.current || undefined,
        modelRef.current || undefined,
        statuses,
        fromTs,
        toTs,
      );
      setRows(r.data); setTotal(r.total);
    } catch (e: any) {
      setErr(e?.message || "加载失败");
    } finally { setLoading(false); }
  };

  useEffect(() => { load(); }, [page, pageSize, filterKey]);
  // 用户名/模型名下拉数据:一次性拉取
  useEffect(() => {
    api.users(1, 500).then((r) => setUserRows(r.data)).catch(() => {});
    api.groups().then((r) => setModelNames(r.data.map((g) => g.name).filter(Boolean).sort())).catch(() => {});
  }, []);
  // 卸载时清掉搜索防抖定时器,避免组件销毁后 setState。
  useEffect(() => () => {
    for (const t of [timerRef, userTimerRef, modelTimerRef]) if (t.current) clearTimeout(t.current);
  }, []);

  const debounced = (ref: React.MutableRefObject<string>, v: string, set: (v: string) => void, timer: React.MutableRefObject<ReturnType<typeof setTimeout> | null>) => {
    set(v); ref.current = v;
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => { if (page !== 1) setPage(1); else load(); }, 400);
  };

  const onStatusSel = (v: string) => { setStatusSel(v); setPage(1); };
  const onUserPick = (v: string) => { debounced(userRef, v, setFUser, userTimerRef); setPage(1); };
  const onModelPick = (v: string) => { debounced(modelRef, v, setFModel, modelTimerRef); setPage(1); };

  const fmtTime = (ts: number) => {
    const d = new Date(ts * 1000);
    const p = (n: number) => String(n).padStart(2, "0");
    return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${d.toLocaleTimeString("zh-CN", { hour12: false })}.${String(d.getMilliseconds()).padStart(3, "0")}`;
  };
  // user_id → 展示名(中文名/显示名 > 用户名 > 邮箱 > 手机号 > ID 前缀)
  const nameOf = (uid: string) => {
    const u = userRows.find((x) => x.id === uid);
    return u?.display_name || u?.username || u?.email || u?.phone || `${uid.slice(0, 8)}…`;
  };
  // provider 名(prov-xxx) → 可读名(显示名/中文/域名):调用链路展示用
  const [provNames, setProvNames] = useState<Record<string, string>>({});
  useEffect(() => {
    api.providers(1, 200).then((r) => setProvNames(Object.fromEntries(r.data.map((p) => [p.name, providerDisplayName(p)])))).catch(() => { /* 静默 */ });
  }, []);
  // 每秒输出 token:流式 = 输出 ÷ 生成耗时(总耗时-首块);非流式 = 输出 ÷ 总耗时;旧数据无首块为 null
  const tokensPerSec = (r: RequestLogRow): number | null => {
    if (r.output_tokens <= 0 || r.latency_ms <= 0) return null;
    if (r.stream) {
      if (r.first_byte_ms == null || r.latency_ms <= r.first_byte_ms) return null;
      return r.output_tokens / ((r.latency_ms - r.first_byte_ms) / 1000);
    }
    return r.output_tokens / (r.latency_ms / 1000);
  };

  const selectCls = "h-8 rounded-lg border border-input bg-card px-2 text-xs focus:outline-none focus:ring-2 focus:ring-ring";

  return (
    <div className="space-y-5">
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <CardTitle className="text-base">调用明细({loading ? "…" : total.toLocaleString()})</CardTitle>
              <p className="mt-1 text-xs text-muted-foreground">每次 API 调用的链路追踪;点击行在右侧展开完整详情,支持按请求 ID / 模型 / 用户 / 状态码 / 时间检索。</p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative">
                <Search className="absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
                <Input
                  placeholder="搜索 request_id / 模型…"
                  className="h-8 w-52 pl-7 text-xs"
                  value={q}
                  onChange={(e) => debounced(qRef, e.target.value, setQ, timerRef)}
                />
              </div>
              <select value={fModel} onChange={(e) => onModelPick(e.target.value)}
                className={cn(selectCls, "max-w-44")} title="按模型过滤">
                <option value="">全部模型</option>
                {modelNames.map((m) => <option key={m} value={m}>{m}</option>)}
              </select>
              <select value={fUser} onChange={(e) => onUserPick(e.target.value)}
                className={cn(selectCls, "max-w-40")} title="按用户过滤">
                <option value="">全部用户</option>
                {userRows.map((u) => (
                  <option key={u.id} value={u.id}>{u.username || u.email || u.phone || u.id.slice(0, 8)}</option>
                ))}
              </select>
              <select value={statusSel} onChange={(e) => onStatusSel(e.target.value)}
                className={selectCls} title="按状态码过滤,便于定位 4xx/5xx 问题">
                <option value="all">全部状态</option>
                <option value="ok">仅成功(200)</option>
                <option value="fail">仅失败(非 200)</option>
                <option disabled>──── 精确状态码 ────</option>
                <option value="400">400 Bad Request</option>
                <option value="401">401 未认证</option>
                <option value="403">403 无权限</option>
                <option value="405">405 模型不可用</option>
                <option value="429">429 限流</option>
                <option value="500">500 上游错误</option>
                <option value="502">502 网关错误</option>
                <option value="503">503 不可用/熔断</option>
              </select>
              {timeMode === "preset" ? (
                <select
                  value={hours ?? ""} onChange={(e) => { if (e.target.value === "custom") { setTimeMode("custom"); } else { setHours(e.target.value ? Number(e.target.value) : null); setPage(1); } }}
                  className={selectCls} title="按时间过滤">
                  <option value="">全部时间</option>
                  <option value="1">最近 1 小时</option>
                  <option value="24">最近 24 小时</option>
                  <option value="72">最近 3 天</option>
                  <option value="168">最近 7 天</option>
                  <option value="custom">自定义…</option>
                </select>
              ) : (
                <div className="flex items-center gap-1">
                  <Input type="datetime-local" value={fromLocal} onChange={(e) => { setFromLocal(e.target.value); setPage(1); }}
                    className="h-8 w-40 text-xs" title="起始时间" />
                  <span className="text-xs text-muted-foreground">至</span>
                  <Input type="datetime-local" value={toLocal} onChange={(e) => { setToLocal(e.target.value); setPage(1); }}
                    className="h-8 w-40 text-xs" title="结束时间" />
                  <Button size="sm" variant="ghost" className="h-8 px-2 text-xs" onClick={() => { setTimeMode("preset"); setHours(null); setFromLocal(""); setToLocal(""); setPage(1); }}>
                    取消
                  </Button>
                </div>
              )}
              <Button size="sm" variant="outline" className="h-8" onClick={() => load()}>
                <RefreshCw className="h-3.5 w-3.5" />
              </Button>
            </div>
          </div>
        </CardHeader>
        <CardContent>
          {/* 固定最小高度:筛选无结果/加载时布局不跳动 */}
          <div className="min-h-[320px]">
            {err ? (
              <div className="flex h-[280px] flex-col items-center justify-center gap-2">
                <p className="text-sm text-destructive">{err}</p>
                <Button size="sm" variant="outline" onClick={() => load()}>重试</Button>
              </div>
            ) : loading ? (
              <div className="space-y-2 pt-1">
                {Array.from({ length: 6 }).map((_, i) => (
                  <div key={i} className="h-9 animate-pulse rounded-md bg-muted/60" style={{ opacity: 1 - i * 0.12 }} />
                ))}
              </div>
            ) : rows.length === 0 ? (
              <div className="flex h-[280px] flex-col items-center justify-center gap-2 text-center">
                <Inbox className="h-8 w-8 text-muted-foreground/40" />
                <p className="text-sm text-muted-foreground">没有匹配的调用记录</p>
                <p className="text-xs text-muted-foreground/70">当前筛选条件下暂无数据;可放宽状态码或时间范围重试</p>
              </div>
            ) : (
              <div className="overflow-x-auto rounded-lg border">
                <Table>
                  <TableHeader>
                    <TableRow className="bg-muted/50 hover:bg-muted/50">
                      <TableHead>时间</TableHead>
                      <TableHead>用户</TableHead>
                      <TableHead>模型</TableHead>
                      <TableHead>状态</TableHead>
                      <TableHead className="text-right" title="↑ 输入 tokens · ↓ 输出 tokens;悬停看计费值">Tokens（↑入 ↓出）</TableHead>
                      <TableHead className="text-right" title="上游建连并返回首个响应的耗时(成功尝试)">上游耗时</TableHead>
                      <TableHead className="text-right" title="流式:上游首块到达后持续生成 tokens 的耗时;下游回传与之同步;非流式/旧数据为 —">token 消耗</TableHead>
                      <TableHead className="text-right" title="每秒输出 tokens:流式 = 输出 ÷ 生成耗时;非流式 = 输出 ÷ 总耗时">Token/s</TableHead>
                      <TableHead className="text-right" title="网关侧处理:鉴权 / 路由 / 改写 / 计费等">网关耗时</TableHead>
                      <TableHead className="text-right">总耗时</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {rows.map((r) => {
                      const isFail = r.final_status !== 200;
                      const { upstream, generate, gateway } = splitLatency(r);
                      const tps = tokensPerSec(r);
                      return (
                        <TableRow
                          key={r.request_id}
                          className={cn("cursor-pointer transition-colors", isFail ? "bg-rose-500/[0.04] hover:bg-rose-500/[0.08]" : "hover:bg-muted/40")}
                          onClick={() => setDetail(r)}
                        >
                          <TableCell className="mono whitespace-nowrap text-xs" title={`请求 ID: ${r.request_id} · 点击查看完整详情`}>{fmtTime(r.ts)}</TableCell>
                          <TableCell className="whitespace-nowrap text-xs">
                            <span className="font-medium" title={r.user_id}>{nameOf(r.user_id)}</span>
                          </TableCell>
                          <TableCell className="text-xs">
                            <span className="inline-flex items-center gap-1.5">
                              <span className="font-medium">{r.requested_model}</span>
                              {r.path !== "chat" && <Badge variant="muted" className="text-[0.75rem]">{r.path}</Badge>}
                              {r.stream && <span className="text-[0.75rem] text-muted-foreground" title="流式请求">SSE</span>}
                            </span>
                          </TableCell>
                          <TableCell>
                            <span className={cn("inline-flex items-center rounded-md px-1.5 py-0.5 text-[0.75rem] font-semibold ring-1 ring-inset", attemptStatusColor(r.final_status))}>
                              {attemptStatusLabel(r.final_status)}
                            </span>
                          </TableCell>
                          <TableCell className="mono whitespace-nowrap text-right text-xs">
                            {r.input_tokens > 0 || r.output_tokens > 0 ? (
                              <span title={`输入 ${r.input_tokens.toLocaleString()} · 输出 ${r.output_tokens.toLocaleString()} · 计费 ${r.charged_tokens.toLocaleString()} tokens`}>
                                ↑{r.input_tokens.toLocaleString()} <span className="text-muted-foreground">↓</span>{r.output_tokens.toLocaleString()}
                              </span>
                            ) : <span className="text-muted-foreground">—</span>}
                          </TableCell>
                          <TableCell className={cn("mono whitespace-nowrap text-right text-xs", latencyTone(upstream || null))} title={`命中 ${r.attempts.find((a) => a.status === 200)?.provider || r.final_kind || "—"} · ${r.final_upstream_model || "—"}`}>
                            {upstream > 0 ? fmtMs(upstream) : <span className="text-muted-foreground">—</span>}
                          </TableCell>
                          <TableCell className={cn("mono whitespace-nowrap text-right text-xs", latencyTone(generate))}>
                            {generate != null ? fmtMs(generate) : <span className="text-muted-foreground">—</span>}
                          </TableCell>
                          <TableCell className={cn("mono whitespace-nowrap text-right text-xs", tps != null && tps < 1 ? "text-rose-600" : tps != null && tps < 5 ? "text-amber-600" : "")} title={tps != null ? `每秒输出约 ${tps.toFixed(1)} tokens` : "旧数据或耗时不足,无法估算"}>
                            {tps != null ? tps.toFixed(1) : <span className="text-muted-foreground">—</span>}
                          </TableCell>
                          <TableCell className={cn("mono whitespace-nowrap text-right text-xs", latencyTone(gateway || null))}>
                            {r.latency_ms > 0 ? fmtMs(gateway) : <span className="text-muted-foreground">—</span>}
                          </TableCell>
                          <TableCell className={cn("mono whitespace-nowrap text-right text-xs font-medium", latencyTone(r.latency_ms || null))}>
                            {r.latency_ms > 0 ? fmtMs(r.latency_ms) : <span className="text-muted-foreground">—</span>}
                          </TableCell>
                        </TableRow>
                      );
                    })}
                  </TableBody>
                </Table>
              </div>
            )}
          </div>
          <PaginationBar page={page} pageSize={pageSize} total={total} onPageChange={setPage} onPageSizeChange={(s) => { setPage(1); setPageSize(s); }} />
        </CardContent>
      </Card>

      {/* 右侧详情抽屉:手风琴分区展示完整链路 */}
      <Sheet open={detail != null} onOpenChange={(o) => { if (!o) setDetail(null); }}>
        {detail && <RequestLogDetail row={detail} userName={nameOf(detail.user_id)} provNames={provNames} />}
      </Sheet>
    </div>
  );
}

// ---- 右侧详情抽屉内容:手风琴分区 ----

/** 带反馈的复制按钮:成功变绿勾「已复制」,失败显示「复制失败」,2 秒后复原。 */
function CopyBtn({ text, title, className }: { text: string; title: string; className?: string }) {
  const [state, setState] = useState<"idle" | "ok" | "fail">("idle");
  useEffect(() => {
    if (state === "idle") return;
    const t = setTimeout(() => setState("idle"), 2000);
    return () => clearTimeout(t);
  }, [state]);
  return (
    <button
      className={cn(
        "flex shrink-0 items-center gap-1 rounded p-1 text-[0.75rem] transition-colors hover:bg-accent hover:text-foreground",
        state === "ok" && "text-emerald-600",
        state === "fail" && "text-rose-600",
        className
      )}
      title={state === "ok" ? "已复制" : state === "fail" ? "复制失败" : title}
      onClick={async () => {
        const ok = await copyText(text);
        setState(ok ? "ok" : "fail");
      }}
    >
      {state === "ok" ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
      {state === "ok" && <span>已复制</span>}
      {state === "fail" && <span>复制失败</span>}
    </button>
  );
}

function RequestLogDetail({ row, userName, provNames }: { row: RequestLogRow; userName: string; provNames: Record<string, string> }) {
  const [open, setOpen] = useState<Record<string, boolean>>({ info: true, latency: true, chain: true, bodies: true });
  const toggleSec = (k: string) => setOpen((p) => ({ ...p, [k]: !p[k] }));
  const hitProvider = row.attempts.find((a) => a.status === 200)?.provider || row.final_kind || "";
  const isFail = row.final_status !== 200;
  const seen = new Set<RequestAttempt>();

  const Sec = ({ id, title, extra, children }: { id: string; title: string; extra?: React.ReactNode; children: React.ReactNode }) => (
    <div className="overflow-hidden rounded-lg border">
      <button
        className="flex w-full items-center justify-between gap-2 bg-muted/40 px-3 py-2 text-left text-xs font-semibold transition-colors hover:bg-muted/70"
        onClick={() => toggleSec(id)}
      >
        <span className="flex items-center gap-2">{title}</span>
        <span className="flex items-center gap-2 text-muted-foreground">
          {extra}
          <ChevronRight className={cn("h-3.5 w-3.5 transition-transform", open[id] && "rotate-90")} />
        </span>
      </button>
      {open[id] && <div className="space-y-3 px-3 py-3">{children}</div>}
    </div>
  );

  return (
    // 抽屉加宽:覆盖基类 sm:w-[min(94vw,540px)];768px 下 40 字符请求 ID 可单行完整展示
    <SheetContent className="w-full overflow-y-auto p-0 sm:w-[min(94vw,768px)] sm:max-w-3xl">
      <SheetHeader className="border-b px-4 py-3">
        <SheetTitle className="flex flex-wrap items-center gap-2 text-sm">
          <span className={cn("inline-flex items-center rounded-md px-1.5 py-0.5 text-[0.75rem] font-semibold ring-1 ring-inset", attemptStatusColor(row.final_status))}>
            {attemptStatusLabel(row.final_status)}
          </span>
          <span>{row.requested_model}</span>
          {isFail && <span className="text-xs font-normal text-destructive">本次调用失败,可按尝试链定位</span>}
        </SheetTitle>
        <SheetDescription className="mono text-[0.8rem]">
          {fmtTimeLocal(row.ts)} · {userName} · {row.stream ? "流式" : "非流式"}
        </SheetDescription>
      </SheetHeader>
      <div className="space-y-3 px-4 py-4">
        {/* 基本信息 */}
        <Sec id="info" title="基本信息">
          <div className="grid grid-cols-[auto_1fr] items-center gap-x-3 gap-y-1.5 text-xs">
            <span className="text-muted-foreground">请求 ID</span>
            <span className="flex items-center gap-1.5">
              {/* 抽屉加宽后 40 字符 mono 可单行完整展示;break-all 兜底保证任何宽度下全量可见(不裁切、复制完整)。 */}
              <code className="mono block break-all rounded bg-muted px-1.5 py-0.5 text-[0.8rem]" title={row.request_id}>{row.request_id}</code>
              <CopyBtn text={row.request_id} title="复制请求 ID" />
            </span>
            <span className="text-muted-foreground">用户</span>
            <span className="font-medium">{userName}</span>
            <span className="text-muted-foreground">请求方式</span>
            <span className="mono">POST</span>
            <span className="text-muted-foreground">接入方式</span>
            <span>
              <span className="font-medium">{PATH_LABELS[row.path]?.name || row.path}</span>
              {PATH_LABELS[row.path]?.endpoint && <span className="mono ml-1.5 text-[0.75rem] text-muted-foreground">{PATH_LABELS[row.path].endpoint}</span>}
            </span>
            <span className="text-muted-foreground">响应形态</span>
            <span>
              {row.stream
                ? <Badge className="bg-indigo-500/10 text-indigo-700 ring-1 ring-inset ring-indigo-500/20">流式 SSE</Badge>
                : <Badge variant="muted">非流式 JSON</Badge>}
            </span>
            <span className="text-muted-foreground">最终上游</span>
            <span>{row.final_upstream_model ? <span className="inline-flex items-center gap-1"><span className="text-muted-foreground" title={`上游账号 ${hitProvider}`}>{provNames[hitProvider] || hitProvider || "—"}</span><span className="font-medium">{row.final_upstream_model}</span></span> : "—"}</span>
            <span className="text-muted-foreground">Tokens</span>
            <span className="mono">↑ {row.input_tokens.toLocaleString()} · ↓ {row.output_tokens.toLocaleString()} · 计费 {row.charged_tokens.toLocaleString()}</span>
          </div>
        </Sec>
        {/* 耗时分解 */}
        <Sec id="latency" title="耗时分解">
          <LatencyBreakdown row={row} />
        </Sec>
        {/* 调用链路:候选顺序与实际尝试合并展示 */}
        {(row.candidates.length > 0 || row.attempts.length > 0) && (
          <Sec id="chain" title={`调用链路(${row.candidates.length} 候选 / ${row.attempts.length} 次尝试)`}>
            <div className="relative ml-2 space-y-2.5 border-l border-border pl-4">
              {row.candidates.map((c, i) => {
                // 候选与其对应尝试:按 kind+模型匹配;skipped = 熔断跳过
                const att = row.attempts.find((a) => (a.kind === c.kind || a.kind === "skipped") && a.upstream_model === c.upstream_model && !seen.has(a));
                if (att) seen.add(att);
                const hit = att?.status === 200;
                const skip = att?.kind === "skipped" || att?.status === -1;
                const dot = hit ? "bg-emerald-500" : skip ? "bg-amber-500" : att ? "bg-rose-500" : "bg-slate-300 dark:bg-slate-600";
                return (
                  <div key={i} className="relative">
                    <span className={cn("absolute -left-[21px] top-1.5 h-[9px] w-[9px] rounded-full ring-2 ring-background", dot)} />
                    <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs">
                      <span className="mono text-[0.75rem] text-muted-foreground">#{i + 1}</span>
                      <span className="font-medium" title={`上游账号 ${c.provider || "—"}`}>{(c.provider && provNames[c.provider]) || c.provider || "—"}</span>
                      <span className="text-muted-foreground">{c.upstream_model}</span>
                      <span className="mono text-[0.75rem] text-muted-foreground" title="负载权重">w{c.weight}</span>
                      {att ? (
                        <>
                          <span className={cn("inline-flex items-center rounded-md px-1.5 py-0.5 text-[0.75rem] font-semibold ring-1 ring-inset", attemptStatusColor(att.status))}>
                            {attemptStatusLabel(att.status)}
                          </span>
                          {att.latency_ms > 0 && <span className="mono text-muted-foreground">{att.latency_ms}ms</span>}
                          {hit && <span className="text-[0.75rem] font-semibold text-emerald-600">✓ 命中</span>}
                          {skip && <span className="text-[0.75rem] text-amber-600">熔断跳过</span>}
                        </>
                      ) : (
                        <span className="text-[0.75rem] text-muted-foreground/70">未尝试(前面候选已命中或请求失败)</span>
                      )}
                    </div>
                    {att?.error && <p className="mt-0.5 break-all rounded bg-rose-500/5 px-1.5 py-0.5 text-[0.8rem] text-rose-700 dark:text-rose-400">{att.error}</p>}
                  </div>
                );
              })}
              {/* 未匹配到候选的额外尝试(如重试) */}
              {row.attempts.filter((a) => !seen.has(a)).map((a, i) => (
                <div key={`extra-${i}`} className="relative">
                  <span className={cn("absolute -left-[21px] top-1.5 h-[9px] w-[9px] rounded-full ring-2 ring-background", a.status === 200 ? "bg-emerald-500" : "bg-rose-500")} />
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs">
                    <span className="mono text-[0.75rem] text-muted-foreground">重试</span>
                    <span className="font-medium" title={`上游账号 ${a.provider || a.kind}`}>{provNames[a.provider || ""] || a.provider || a.kind}</span>
                    <span className="text-muted-foreground">{a.upstream_model}</span>
                    <span className={cn("inline-flex items-center rounded-md px-1.5 py-0.5 text-[0.75rem] font-semibold ring-1 ring-inset", attemptStatusColor(a.status))}>
                      {attemptStatusLabel(a.status)}
                    </span>
                    {a.latency_ms > 0 && <span className="mono text-muted-foreground">{a.latency_ms}ms</span>}
                  </div>
                  {a.error && <p className="mt-0.5 break-all text-[0.8rem] text-muted-foreground">{a.error}</p>}
                </div>
              ))}
            </div>
          </Sec>
        )}
        {/* 请求 / 响应体:滚动查看;响应按 流式SSE / JSON 双模式展示 */}
        {(row.req_body || row.resp_body) && (
          <Sec id="bodies" title="请求 / 响应体">
            <div className="space-y-3">
              {row.req_body && (
                <div>
                  <p className="mb-1 flex items-center justify-between text-xs font-medium text-muted-foreground">
                    <span>请求体</span>
                    <CopyBtn text={row.req_body || ""} title="复制请求体" />
                  </p>
                  <pre className="max-h-64 overflow-y-auto whitespace-pre-wrap break-all rounded-lg border bg-muted/30 p-2 text-[0.8rem] leading-relaxed">{prettyMaybeJson(row.req_body)}</pre>
                </div>
              )}
              {row.resp_body && (
                <div>
                  <p className="mb-1 flex items-center justify-between text-xs font-medium text-muted-foreground">
                    <span>响应体{row.stream ? "(SSE 事件流)" : ""}</span>
                    <CopyBtn text={row.resp_body || ""} title="复制响应体" />
                  </p>
                  {row.stream ? <SseEventList body={row.resp_body} /> : (
                    <pre className="max-h-64 overflow-y-auto whitespace-pre-wrap break-all rounded-lg border bg-muted/30 p-2 text-[0.8rem] leading-relaxed">{prettyMaybeJson(row.resp_body)}</pre>
                  )}
                </div>
              )}
            </div>
          </Sec>
        )}
      </div>
    </SheetContent>
  );
}

// 接入方式:path → 协议名 + 端点。
const PATH_LABELS: Record<string, { name: string; endpoint?: string }> = {
  chat: { name: "OpenAI 对话", endpoint: "/v1/chat/completions" },
  messages: { name: "Anthropic 消息", endpoint: "/v1/messages" },
  embeddings: { name: "Embeddings 向量", endpoint: "/v1/embeddings" },
};

/// 尽力 JSON 美化:解析失败原样返回。
function prettyMaybeJson(body: string): string {
  const t = body.trim();
  if (!t.startsWith("{") && !t.startsWith("[")) return body;
  try {
    return JSON.stringify(JSON.parse(t), null, 2);
  } catch {
    return body;
  }
}

/// 流式响应体 → SSE 事件序列(data: 行),解析 JSON 摘要;预览截断的事件原样展示。
function parseSseEvents(body: string): { raw: string; summary: string }[] {
  return body
    .split("\\n")
    .map((l) => l.trim())
    .filter((l) => l.startsWith("data:"))
    .map((l) => l.slice(5).trim())
    .filter((l) => l.length > 0)
    .map((raw) => {
      let summary = raw;
      try {
        const j = JSON.parse(raw);
        if (j?.type) summary = `[${j.type}]`;
        else if (j?.choices?.[0]?.delta?.content) summary = `内容片段: ${j.choices[0].delta.content}`;
        else if (j?.usage) summary = `用量: 输入 ${j.usage.prompt_tokens ?? "?"} · 输出 ${j.usage.completion_tokens ?? "?"}`;
        else if (j?.error) summary = `错误: ${j.error.message ?? JSON.stringify(j.error)}`;
        else if (j?.id) summary = `响应头: id=${j.id} model=${j.model ?? "?"}`;
      } catch {
        if (raw === "[DONE]") summary = "[DONE] 结束";
      }
      return { raw, summary };
    });
}

/// SSE 事件列表:默认显示摘要,展开看原始 data;限高滚动。
function SseEventList({ body }: { body: string }) {
  const events = parseSseEvents(body);
  const [showRaw, setShowRaw] = useState(false);
  if (events.length === 0) {
    return <pre className="max-h-64 overflow-y-auto whitespace-pre-wrap break-all rounded-lg border bg-muted/30 p-2 text-[0.8rem] leading-relaxed">{body}</pre>;
  }
  return (
    <div className="space-y-1.5">
      <button
        className="rounded border border-border px-1.5 py-0.5 text-[0.75rem] text-muted-foreground transition hover:bg-accent"
        onClick={() => setShowRaw((v) => !v)}
      >
        {showRaw ? "显示摘要" : `显示原始 data(${events.length} 个事件)`}
      </button>
      <div className="max-h-64 space-y-1 overflow-y-auto rounded-lg border bg-muted/30 p-2">
        {events.map((e, i) => (
          <div key={i} className="text-[0.8rem] leading-relaxed">
            {showRaw ? (
              <pre className="whitespace-pre-wrap break-all text-muted-foreground">{e.raw}</pre>
            ) : (
              <span className="flex gap-1.5">
                <span className="mono shrink-0 text-muted-foreground/60">{String(i + 1).padStart(2, "0")}</span>
                <span className="break-all">{e.summary}</span>
              </span>
            )}
          </div>
        ))}
      </div>
    </div>
  );
}

function fmtTimeLocal(ts: number) {
  const d = new Date(ts * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${d.toLocaleTimeString("zh-CN", { hour12: false })}`;
}
