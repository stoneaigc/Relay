import { useEffect, useRef, useState, ReactNode } from "react";
import { BrowserRouter, NavLink, useLocation, useNavigate } from "react-router-dom";
import {
  KeyRound, Copy, RefreshCw, Plus, LogOut, Check,
  LayoutDashboard, Receipt, MessageSquare, Menu, X, SendHorizontal, Boxes,
  Gift, Star, Code2, Clock, CheckCircle2, XCircle, ExternalLink, ImagePlus, Lightbulb, BookOpen,
  Gauge, Zap, Timer, CalendarDays, KeySquare, Eye, EyeOff, ShieldCheck, Sparkles, Square, Trash2, ShoppingCart, Search,
  PanelLeftClose, PanelLeftOpen, ChevronRight,
} from "lucide-react";
import { api, getToken, clearToken, healthz, SITE_PREFIX, KeyInfo, ModelCard, ModelPerformance, UsageSummary, QuotaInfo, PlanCard, MyOrder, TopupOptions, TopupQuote, chatStream, ChatMsg, RewardInfo, RewardClaim, RewardTask, EvidenceType, makeCostFormatter } from "./api";
import { copyText } from "./clipboard";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Badge } from "@/components/ui/badge";
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription } from "@/components/ui/dialog";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { cn } from "@/lib/utils";
import EChart, { cssVar } from "@/components/EChart";
import type { EChartsCoreOption } from "echarts/core";
import PaginationBar from "./PaginationBar";
import DocsView from "./ApiDocs";

const GRANT = 10_000_000;

// 子路径反代兼容:部署在 https://host/relay/portal/ 这类前缀下时,路由 basename 探测为 "/relay/portal"。
const APP_BASE = (() => {
  const m = window.location.pathname.match(/^(.*)\/portal(?=\/|$)/);
  return (m?.[1] ?? "") + "/portal";
})();

const fmtDay = (ts: number) => { const d = new Date(ts * 1000); return `${d.getMonth() + 1}/${d.getDate()}`; };
const csvCell = (v: unknown) => {
  let s = v == null ? "" : String(v);
  // Excel 会把 = + - @ 开头的文本当公式执行；仅对字符串字段加前导单引号，数值保持原样。
  if (typeof v === "string" && /^\s*[=+\-@]/.test(s)) s = "'" + s;
  return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
};
/** 顶栏余额的保守缩写（向下取整，避免 1,600 显示成 2K 这种高报）；精确值放在 title。 */
const fmtBalanceShort = (n: number) => {
  if (n >= 1_000_000) return `${(Math.floor(n / 100_000) / 10).toFixed(1)}M`;
  if (n >= 1_000) return `${(Math.floor(n / 100) / 10).toFixed(1)}K`;
  return n.toLocaleString();
};

/** Key 脱敏展示:仅保留前缀与后缀,中间以 **** 遮蔽(与管理端同一规则)。 */
function maskKey(plain: string): string {
  const n = plain.length;
  if (n <= 12) return n <= 6 ? "*".repeat(n) : plain.slice(0, 4) + "****" + plain.slice(n - 2);
  return plain.slice(0, 12) + "****" + plain.slice(n - 4);
}

/** 复制到剪贴板,并给出 ~1.4s 的“已复制”反馈状态;复制失败(HTTP 环境异常等)不误报。 */
function useCopy(): [boolean, (t: string) => void] {
  const [copied, setCopied] = useState(false);
  const copy = (t: string) => {
    void copyText(t).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    });
  };
  return [copied, copy];
}

/** 值旁边的复制图标按钮:点击后短暂变成品牌色对勾。 */
function CopyButton({ value, label = "复制" }: { value: string; label?: string }) {
  const [copied, copy] = useCopy();
  return (
    <button type="button" onClick={() => copy(value)} title={label} aria-label={label}
      className="shrink-0 rounded-md border border-border bg-background p-1.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground">
      {copied ? <Check className="h-3.5 w-3.5 text-primary" /> : <Copy className="h-3.5 w-3.5" />}
    </button>
  );
}

/** 语音、搜索等能力当前仅做上游连通性探测,不作为可转发模型展示。 */
const isUnsupportedModel = (m: ModelCard) =>
  m.tags.some((t) => /语音|搜索|asr|speech|transcri|search|tts/i.test(t));

/** 纯向量模型只走 /v1/embeddings,不能用于对话。 */
const isEmbeddingModel = (m: ModelCard) =>
  m.tags.some((t) => t.toLowerCase().includes("向量") || t.toLowerCase().includes("embedding"));

/** 模型广场卡片(百炼风格):名称 + 描述 + 输入/输出单价 + 关键指标;点击查看详情,悬浮复制模型名。 */
function ModelCardView({ m, onDetail }: { m: ModelCard; onDetail: (m: ModelCard) => void }) {
  const [copied, copy] = useCopy();
  const unsupported = isUnsupportedModel(m);
  const fmtTok = (v: number) =>
    v >= 1_000_000 ? `${(v / 1_000_000).toFixed(v % 1_000_000 ? 1 : 0)}M` : `${Math.round(v / 1000)}K`;
  const ctx = m.context_length != null && m.context_length > 0 ? fmtTok(m.context_length) : null;
  // 描述:优先管理员填写的模型描述,回退展示名备注。
  const desc = m.description || (m.labels.length > 0 ? m.labels.join(" · ") : "");
  const priced = m.input_price != null && m.output_price != null;
  // 实际计费单价 = 模型单价 × 路由倍率。
  const effIn = m.input_price != null ? m.input_price * m.multiplier : null;
  const effOut = m.output_price != null ? m.output_price * m.multiplier : null;
  return (
    <button type="button" onClick={() => onDetail(m)} title="点击查看模型详情"
      className={cn(
        "group flex flex-col gap-2.5 rounded-xl border p-4 text-left transition-all hover:border-primary/40 hover:shadow-md",
        copied && "border-primary/50 bg-primary/5"
      )}>
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <div className="truncate text-[0.95rem] font-semibold text-foreground" title={m.name}>{m.name}</div>
          {(unsupported || m.labels.length > 0 || m.tags.length > 0) && (
            <div className="mt-1 flex flex-wrap gap-1">
              {m.labels.map((l) => <Badge key={l}>{l}</Badge>)}
              {m.tags.slice(0, 3).map((t) => <Badge key={t} variant="muted">{t}</Badge>)}
              {unsupported && <Badge variant="default" className="border-destructive/30 bg-destructive/15 text-destructive">暂不转发</Badge>}
            </div>
          )}
        </div>
        {copied
          ? <span className="inline-flex shrink-0 items-center gap-1 text-xs text-primary"><Check className="h-3.5 w-3.5" />已复制</span>
          : <Copy className="h-4 w-4 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-60" onClick={(e) => { e.stopPropagation(); copy(m.name); }} />}
      </div>
      <p className="line-clamp-2 min-h-[2.4rem] text-[0.82rem] leading-relaxed text-muted-foreground" title={desc || undefined}>
        {desc || "暂无描述"}
      </p>
      <div className="grid grid-cols-2 gap-x-3 text-xs text-muted-foreground">
        <span className="flex items-center gap-1" title="每 1M tokens 输入单价(已含路由倍率)">输入<span className="mono truncate text-foreground">{priced ? `$${effIn!.toFixed(2)}/M` : "未定价"}</span></span>
        <span className="flex items-center gap-1" title="每 1M tokens 输出单价(已含路由倍率)">输出<span className="mono truncate text-foreground">{priced ? `$${effOut!.toFixed(2)}/M` : "未定价"}</span></span>
      </div>
      <div className="mt-auto grid grid-cols-3 gap-x-3 border-t pt-2.5 text-xs text-muted-foreground">
        <span className="flex items-center gap-1" title="上下文窗口">上下文<span className="mono text-foreground">{ctx ?? "—"}</span></span>
        <span className="flex items-center gap-1" title="该模型聚合的上游部署数">上游<span className="mono text-foreground">{m.upstreams}</span></span>
        <span className="flex items-center gap-1" title="该模型所在模型组的总并发上限,0 表示不限">并发<span className="mono text-foreground">{m.group_concurrency === 0 ? "不限" : m.group_concurrency}</span></span>
      </div>
      {m.cache && <span className="inline-flex items-center gap-1 text-xs text-success" title="支持提示词缓存,命中按折扣计费"><Star className="h-3 w-3" />支持上下文缓存</span>}
    </button>
  );
}

/// 手风琴分区:标题行点击开合,指示箭头随状态旋转。
function AccSection({ title, defaultOpen, children }: { title: string; defaultOpen?: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(!!defaultOpen);
  return (
    <div className="border-b border-border last:border-b-0">
      <button type="button" onClick={() => setOpen((o) => !o)} aria-expanded={open}
        className="flex w-full items-center justify-between gap-2 px-4 py-3 text-left text-[0.9rem] font-medium text-foreground transition-colors hover:bg-muted/50">
        {title}
        <svg viewBox="0 0 24 24" className={cn("h-4 w-4 shrink-0 text-muted-foreground transition-transform duration-200", open && "rotate-180")}
          fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><path d="m6 9 6 6 6-6" /></svg>
      </button>
      {open && <div className="px-4 pb-4">{children}</div>}
    </div>
  );
}

/** 模型详情「性能」Tab：最近 24 小时 request_logs 聚合（TPS / 首字延迟 / 成功率 / 趋势）。 */
function ModelPerformancePanel({ name }: { name: string }) {
  const [perf, setPerf] = useState<ModelPerformance | null>(null);
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState("");
  const load = () => {
    setLoading(true);
    setErr("");
    api.modelPerformance(name, 24)
      .then((d) => setPerf(d))
      .catch((e: any) => setErr(e?.message || "加载性能数据失败"))
      .finally(() => setLoading(false));
  };
  useEffect(() => { load(); }, [name]);

  const border = cssVar("--color-border", "#e4e4e7");
  const muted = cssVar("--color-muted-foreground", "#71717a");
  const fmtMs = (v: number | null) => (v == null ? "—" : v >= 1000 ? `${(v / 1000).toFixed(2)} s` : `${Math.round(v)} ms`);
  const fmtRate = (v: number | null) => (v == null ? "—" : `${v.toFixed(2)}%`);
  const fmtTps = (v: number | null) => (v == null ? "—" : `${v.toFixed(1)} t/s`);

  if (loading) {
    return <div className="px-4 py-12 text-center text-sm text-muted-foreground">正在加载性能数据…</div>;
  }
  if (err) {
    return (
      <div className="px-4 py-12 text-center">
        <p className="text-sm text-destructive">{err}</p>
        <Button variant="outline" size="sm" className="mt-3 gap-1.5" onClick={load}><RefreshCw className="h-3.5 w-3.5" />重试</Button>
      </div>
    );
  }
  if (!perf || perf.requests === 0) {
    return (
      <div className="px-4 py-12 text-center text-sm text-muted-foreground">
        <Gauge className="mx-auto mb-3 h-8 w-8 opacity-40" />
        最近 24 小时暂无调用数据
        <div className="mt-1 text-xs">发起一次对话或 API 调用后，这里会显示延迟、TPS 与成功率。</div>
        <Button variant="outline" size="sm" className="mt-3 gap-1.5" onClick={load}><RefreshCw className="h-3.5 w-3.5" />刷新</Button>
      </div>
    );
  }

  const buckets = perf.buckets ?? [];
  const hourLabels = buckets.map((b) => {
    const d = new Date(b.ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:00`;
  });
  const hasLatency = buckets.some((b) => b.avg_first_token_ms != null);
  const hasAvailability = buckets.some((b) => b.success_rate != null);

  const latencyOption: EChartsCoreOption = {
    grid: { left: 8, right: 10, top: 26, bottom: 0, containLabel: true },
    tooltip: {
      trigger: "axis",
      confine: true,
      formatter: (params: any) => {
        const p = Array.isArray(params) ? params[0] : params;
        const v = p?.value;
        return `${p?.axisValue ?? ""}<br/>${p?.marker ?? ""} 首字延迟 <b>${v == null ? "暂无数据" : fmtMs(Number(v))}</b>`;
      },
    },
    xAxis: {
      type: "category", data: hourLabels, boundaryGap: false,
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 10, interval: 3 },
    },
    yAxis: {
      type: "value", name: "ms", nameTextStyle: { color: muted, fontSize: 10 },
      splitLine: { lineStyle: { type: "dashed", color: border } },
      axisLabel: { color: muted, fontSize: 10 },
    },
    series: [{
      type: "line", data: buckets.map((b) => b.avg_first_token_ms), smooth: true, connectNulls: false,
      symbol: "circle", symbolSize: 4, lineStyle: { width: 2, color: "#6366f1" }, itemStyle: { color: "#6366f1" },
      areaStyle: { color: "rgba(99,102,241,0.08)" },
    }],
  };
  const availabilityOption: EChartsCoreOption = {
    grid: { left: 8, right: 10, top: 26, bottom: 0, containLabel: true },
    tooltip: {
      trigger: "axis",
      confine: true,
      formatter: (params: any) => {
        const p = Array.isArray(params) ? params[0] : params;
        const v = p?.value;
        return `${p?.axisValue ?? ""}<br/>${p?.marker ?? ""} 成功率 <b>${v == null ? "暂无数据" : fmtRate(Number(v))}</b>`;
      },
    },
    xAxis: {
      type: "category", data: hourLabels, boundaryGap: false,
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 10, interval: 3 },
    },
    yAxis: {
      type: "value", min: 0, max: 100, name: "%", nameTextStyle: { color: muted, fontSize: 10 },
      splitLine: { lineStyle: { type: "dashed", color: border } },
      axisLabel: { color: muted, fontSize: 10, formatter: "{value}%" },
    },
    series: [{
      type: "line", data: buckets.map((b) => b.success_rate), smooth: true, connectNulls: false,
      symbol: "circle", symbolSize: 4, lineStyle: { width: 2, color: "#10b981" }, itemStyle: { color: "#10b981" },
      areaStyle: { color: "rgba(16,185,129,0.10)" },
    }],
  };

  return (
    <div className="space-y-4 px-4 py-4">
      <div className="flex items-start justify-between gap-2">
        <div>
          <div className="text-sm font-medium text-foreground">性能</div>
          <div className="text-xs text-muted-foreground">最近 {perf.window_hours} 小时 · 来自请求日志</div>
        </div>
        <Button variant="ghost" size="sm" className="h-7 gap-1 px-2 text-xs text-muted-foreground" onClick={load}>
          <RefreshCw className="h-3.5 w-3.5" />刷新
        </Button>
      </div>

      <div className="grid grid-cols-3 gap-2">
        {[
          { icon: Gauge, label: "TPS", value: fmtTps(perf.tps), hint: "持续每秒 Token 数" },
          { icon: Timer, label: "首字延迟", value: fmtMs(perf.avg_first_token_ms), hint: "流式首块平均" },
          { icon: CheckCircle2, label: "成功率", value: fmtRate(perf.success_rate), hint: "final_status = 200" },
        ].map((k) => (
          <div key={k.label} className="rounded-lg border bg-muted/20 px-2.5 py-2.5">
            <div className="flex items-center gap-1 text-[0.7rem] text-muted-foreground"><k.icon className="h-3.5 w-3.5" />{k.label}</div>
            <div className="mono mt-1 text-[0.95rem] font-semibold text-foreground">{k.value}</div>
            <div className="mt-0.5 truncate text-[0.65rem] text-muted-foreground" title={k.hint}>{k.hint}</div>
          </div>
        ))}
      </div>

      <div className="overflow-hidden rounded-lg border">
        <div className="grid grid-cols-4 border-b bg-muted/30 px-3 py-2 text-[0.7rem] text-muted-foreground">
          <span>TPS</span><span>平均首字延迟</span><span>平均延迟</span><span>成功率</span>
        </div>
        <div className="mono grid grid-cols-4 px-3 py-2 text-xs text-foreground">
          <span>{fmtTps(perf.tps)}</span><span>{fmtMs(perf.avg_first_token_ms)}</span><span>{fmtMs(perf.avg_latency_ms)}</span><span>{fmtRate(perf.success_rate)}</span>
        </div>
      </div>

      <div>
        <div className="mb-1 flex items-center justify-between gap-2">
          <div className="text-sm font-medium text-foreground">延迟趋势（最近 24 小时）</div>
          <span className="text-[0.7rem] text-muted-foreground">平均首 Token 延迟</span>
        </div>
        {hasLatency ? <EChart option={latencyOption} height={180} /> : <p className="py-6 text-center text-xs text-muted-foreground">暂无首字延迟数据（仅统计流式请求）</p>}
      </div>

      <div>
        <div className="mb-1 flex items-center justify-between gap-2">
          <div className="text-sm font-medium text-foreground">可用率（最近 24 小时）</div>
          <span className="text-[0.7rem] text-muted-foreground">成功率 {fmtRate(perf.success_rate)}{perf.anomalies > 0 ? ` · ${perf.anomalies} 个异常桶` : ""}</span>
        </div>
        {hasAvailability ? <EChart option={availabilityOption} height={160} /> : <p className="py-6 text-center text-xs text-muted-foreground">暂无可用率数据</p>}
      </div>

      <p className="text-[0.7rem] leading-5 text-muted-foreground">
        样本 {perf.requests.toLocaleString()} 次上游请求（成功 {perf.success.toLocaleString()} / 失败 {perf.failed.toLocaleString()}
        {perf.aborted ? ` / 客户端取消 ${perf.aborted.toLocaleString()}` : ""}）；缓存命中不计入。
        延迟 / TPS 有效样本 {perf.timing_samples != null ? perf.timing_samples.toLocaleString() : "—"} 次{perf.first_token_samples != null ? `，首字延迟 ${perf.first_token_samples.toLocaleString()} 次` : ""}。
        TPS = 输出 tokens ÷ 生成耗时（单块返回时按总耗时计算）；首字延迟仅统计流式请求；数据按小时分桶，暂无数据的时段不绘制。
      </p>
      {perf.truncated && (
        <p className="rounded-md border border-amber-500/30 bg-amber-500/10 px-2.5 py-2 text-[0.7rem] leading-5 text-amber-700">
          请求量较大，当前仅统计最新 200,000 条；请缩短统计时长以获得完整结果。
        </p>
      )}
    </div>
  );
}

/// 模型详情右侧抽屉:点击卡片从右侧滑出,内容按手风琴分区(介绍 / 规格与计费 / 连接方式 / 调用示例)。
function ModelDetailSheet({ m, onClose }: { m: ModelCard | null; onClose: () => void }) {
  const [tab, setTab] = useState<"overview" | "performance" | "api">("overview");
  useEffect(() => { setTab("overview"); }, [m?.name]);
  const baseUrl = `${window.location.origin}${SITE_PREFIX}/v1`;
  const ctx = m?.context_length != null && m.context_length > 0
    ? (m.context_length >= 1_000_000
        ? `${(m.context_length / 1_000_000).toFixed(m.context_length % 1_000_000 ? 1 : 0)}M`
        : `${Math.round(m.context_length / 1000)}K`) + " tokens"
    : "—";
  const unsupported = m ? isUnsupportedModel(m) : false;
  const isEmbedding = m ? isEmbeddingModel(m) : false;
  const protos: [string, string][] = unsupported
    ? []
    : isEmbedding
      ? [["/v1/embeddings", "向量 Embeddings(输入文本,返回向量)"]]
      : [
          ["/v1/chat/completions", "OpenAI 对话补全"],
          ["/v1/responses", "OpenAI Responses"],
          ["/v1/messages", "Anthropic Messages"],
        ];
  // 实际计费单价 = 模型单价 × 路由倍率。
  const effIn = m?.input_price != null ? m.input_price * m.multiplier : null;
  const effOut = m?.output_price != null ? m.output_price * m.multiplier : null;
  const apiBase = baseUrl.replace(/\/v1$/, "");
  // curl 示例:按模型能力给对话 / 向量两种,Anthropic 兼容端点一并列出。
  const curlOpenai = `curl ${baseUrl}/chat/completions \\
  -H "Authorization: Bearer $RELAY_API_KEY" \\
  -H "Content-Type: application/json" \\
  -d '{
    "model": "${m?.name ?? "model-name"}",
    "messages": [{ "role": "user", "content": "你好" }],
    "stream": true
  }'`;
  const curlClaude = `curl ${baseUrl}/messages \\
  -H "x-api-key: $RELAY_API_KEY" \\
  -H "anthropic-version: 2023-06-01" \\
  -H "Content-Type: application/json" \\
  -d '{
    "model": "${m?.name ?? "model-name"}",
    "max_tokens": 1024,
    "messages": [{ "role": "user", "content": "你好" }]
  }'`;
  const curlEmbed = `curl ${baseUrl}/embeddings \\
  -H "Authorization: Bearer $RELAY_API_KEY" \\
  -H "Content-Type: application/json" \\
  -d '{ "model": "${m?.name ?? "model-name"}", "input": "文本内容" }'`;
  return (
    <>
      {/* 遮罩:点击空白处关闭。 */}
      {m && <div className="fixed inset-0 z-40 bg-[#0b0d18]/25" onClick={onClose} />}
      <aside className={cn(
        "fixed inset-y-0 right-0 z-50 flex w-full max-w-md flex-col overflow-hidden border-l border-border bg-card shadow-drawer transition-transform duration-300 ease-out",
        m ? "translate-x-0" : "translate-x-full"
      )}>
        {m && (
          <>
            <div className="flex shrink-0 items-start justify-between gap-2 border-b border-border px-4 py-3.5">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <span className="mono truncate text-[1rem] font-semibold text-foreground" title={m.name}>{m.name}</span>
                  <CopyButton value={m.name} label="复制模型名" />
                </div>
                <p className="mt-0.5 text-xs text-muted-foreground">
                  {unsupported ? "暂不转发,仅用于上游连通性探测" : isEmbedding ? "向量模型 · 经 /v1/embeddings 调用" : "网关自动完成协议互转,实际计费以「规格与计费」为准"}
                </p>
              </div>
              <button className="shrink-0 rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted" onClick={onClose} title="关闭详情">
                <X className="h-5 w-5" />
              </button>
            </div>
            <div className="flex shrink-0 items-center gap-1 border-b border-border px-3 py-2">
              {([["overview", "概览"], ["performance", "性能"], ["api", "API"]] as const).map(([k, label]) => (
                <button key={k} type="button" onClick={() => setTab(k)}
                  className={cn(
                    "rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
                    tab === k ? "bg-primary/10 text-primary" : "text-muted-foreground hover:bg-muted hover:text-foreground"
                  )}>
                  {label}
                </button>
              ))}
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto">
              {tab === "overview" && (
                <>
              <AccSection title="模型介绍" defaultOpen>
                <p className="text-[0.85rem] leading-relaxed text-muted-foreground">
                  {m.description || "暂无介绍。"}
                </p>
                {(m.labels.length > 0 || m.tags.length > 0) && (
                  <div className="mt-2 flex flex-wrap gap-1">
                    {m.labels.map((l) => <Badge key={l}>{l}</Badge>)}
                    {m.tags.map((t) => <Badge key={t} variant="muted">{t}</Badge>)}
                  </div>
                )}
                {unsupported && (
                  <div className="mt-2 rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs leading-5 text-destructive">
                    当前网关不转发此类语音、搜索等模型,不承诺转发能力。
                  </div>
                )}
              </AccSection>
              <AccSection title="规格与计费" defaultOpen>
                <div className="grid grid-cols-2 gap-x-4 gap-y-3 text-[0.85rem]">
                  <div><div className="text-xs text-muted-foreground">上下文窗口</div><div className="mono">{ctx}</div></div>
                  <div><div className="text-xs text-muted-foreground">计费倍率</div><div className="mono">×{m.multiplier}</div></div>
                  <div><div className="text-xs text-muted-foreground">模型单价(输入/输出)</div><div className="mono">{m.input_price != null && m.output_price != null ? `$${m.input_price.toFixed(2)} / $${m.output_price.toFixed(2)} · 1M` : "未定价"}</div></div>
                  <div><div className="text-xs text-muted-foreground">上游部署数</div><div className="mono">{m.upstreams}</div></div>
                  <div><div className="text-xs text-muted-foreground">模型组总并发</div><div className="mono">{m.group_concurrency === 0 ? "不限" : m.group_concurrency}</div></div>
                  <div><div className="text-xs text-muted-foreground">上下文缓存</div><div>{m.cache ? <span className="text-success">支持(命中按折扣)</span> : <span className="text-muted-foreground">不支持</span>}</div></div>
                </div>
                <div className="mt-3 rounded-lg bg-muted/40 px-3 py-2 text-xs leading-5">
                  {effIn != null && effOut != null ? (
                    <>实际计费单价(= 模型单价 × 倍率):输入 <b className="mono">${effIn.toFixed(2)}</b> / 输出 <b className="mono">${effOut.toFixed(2)}</b> 每 1M tokens</>
                  ) : (
                    <>该模型未定价,调用按 $0 计。</>
                  )}
                </div>
              </AccSection>
                </>
              )}
              {tab === "performance" && (
                <ModelPerformancePanel key={m.name} name={m.name} />
              )}
              {tab === "api" && (
                <>
              <AccSection title="连接方式">
                <div className="space-y-2.5">
                  <div>
                    <div className="mb-1 text-xs text-muted-foreground">Base URL</div>
                    <div className="flex items-center gap-2">
                      <div className="mono flex-1 rounded-lg border bg-muted/50 px-2.5 py-1.5 text-xs break-all">{baseUrl}</div>
                      <CopyButton value={baseUrl} label="复制 Base URL" />
                    </div>
                  </div>
                  <div>
                    <div className="mb-1 text-xs text-muted-foreground">兼容端点(同一把 Key 通用)</div>
                    <div className="space-y-1">
                      {protos.map(([p, d]) => (
                        <div key={p} className="flex items-center justify-between gap-2 rounded-md bg-muted/40 px-2 py-1 text-xs">
                          <span className="mono">{p}</span>
                          <span className="text-muted-foreground">{d}</span>
                        </div>
                      ))}
                    </div>
                  </div>
                  <p className="text-xs leading-5 text-muted-foreground">
                    认证方式:HTTP Header 携带 <span className="mono">Authorization: Bearer &lt;API Key&gt;</span>(Anthropic 端点用 <span className="mono">x-api-key</span>);API Key 在左侧「API 密钥」页创建与复制。
                  </p>
                </div>
              </AccSection>
              {!unsupported && (
                <AccSection title="调用示例">
                  <div className="space-y-3">
                    {isEmbedding ? (
                      <div>
                        <div className="mb-1 text-xs font-medium text-muted-foreground">OpenAI 兼容 · Embeddings</div>
                        <pre className="mono overflow-x-auto rounded-lg bg-muted/50 p-2.5 text-[0.72rem] leading-5">{curlEmbed}</pre>
                      </div>
                    ) : (
                      <>
                        <div>
                          <div className="mb-1 text-xs font-medium text-muted-foreground">OpenAI 兼容 · Chat(流式)</div>
                          <pre className="mono overflow-x-auto rounded-lg bg-muted/50 p-2.5 text-[0.72rem] leading-5">{curlOpenai}</pre>
                        </div>
                        <div>
                          <div className="mb-1 text-xs font-medium text-muted-foreground">Anthropic 兼容 · Messages</div>
                          <pre className="mono overflow-x-auto rounded-lg bg-muted/50 p-2.5 text-[0.72rem] leading-5">{curlClaude}</pre>
                        </div>
                      </>
                    )}
                    <p className="text-xs leading-5 text-muted-foreground">
                      将 <span className="mono">$RELAY_API_KEY</span> 替换为你的 API Key;非流式调用去掉 <span className="mono">"stream": true</span> 即可。完整参数说明见「API 文档」。
                    </p>
                  </div>
                </AccSection>
              )}
                </>
              )}
            </div>
          </>
        )}
      </aside>
    </>
  );
}

/** 模型广场独立页:搜索 + 能力标签筛选 + 模型卡片网格(点击查看详情)。 */
function ModelsView({ models }: { models: ModelCard[] }) {
  const [tag, setTag] = useState<string | null>(null);
  const [q, setQ] = useState("");
  const [detail, setDetail] = useState<ModelCard | null>(null);
  const allTags: string[] = [];
  for (const m of models) {
    for (const t of m.tags) {
      if (!allTags.some((x) => x.toLowerCase() === t.toLowerCase())) allTags.push(t);
    }
  }
  const kw = q.trim().toLowerCase();
  const shown = models
    .filter((m) => !tag || m.tags.some((t) => t.toLowerCase() === tag.toLowerCase()))
    .filter((m) => !kw || m.name.toLowerCase().includes(kw) || (m.description ?? "").toLowerCase().includes(kw) || m.labels.some((l) => l.toLowerCase().includes(kw)));
  const cacheCount = models.filter((m) => m.cache).length;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-sm text-muted-foreground">
          共 <span className="mono font-medium text-foreground">{models.length}</span> 个可用模型
          {cacheCount > 0 && <> · <span className="mono font-medium text-foreground">{cacheCount}</span> 个支持缓存</>}
        </span>
        <div className="relative ml-auto">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
          <Input className="h-9 w-56 pl-8" placeholder="搜索模型名 / 描述" value={q} onChange={(e) => setQ(e.target.value)} />
        </div>
      </div>
      {allTags.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <button onClick={() => setTag(null)}
            className={cn("rounded-full border px-3 py-1 text-xs transition-colors",
              tag === null ? "border-primary/40 bg-primary/15 text-primary" : "border-border text-muted-foreground hover:bg-accent")}>
            全部
          </button>
          {allTags.map((t) => (
            <button key={t} onClick={() => setTag(tag === t ? null : t)}
              className={cn("rounded-full border px-3 py-1 text-xs transition-colors",
                tag === t ? "border-primary/40 bg-primary/15 text-primary" : "border-border text-muted-foreground hover:bg-accent")}>
              {t}
            </button>
          ))}
        </div>
      )}
      {models.length === 0 ? (
        <Card>
          <CardContent className="py-12 text-center text-sm text-muted-foreground">
            暂无可用模型,请联系管理员为你分配模型组。
          </CardContent>
        </Card>
      ) : shown.length === 0 ? (
        <Card>
          <CardContent className="py-12 text-center text-sm text-muted-foreground">
            {tag ? `没有「${tag}」标签的模型。` : `没有匹配「${q}」的模型。`}
          </CardContent>
        </Card>
      ) : (
        <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
          {shown.map((m) => <ModelCardView key={m.name} m={m} onDetail={setDetail} />)}
        </div>
      )}
      <p className="text-xs text-muted-foreground">点击卡片查看模型详情与兼容的调用入口;悬浮复制图标可直接复制模型名。单价已含路由倍率,实际计费以此为准。</p>
      <ModelDetailSheet m={detail} onClose={() => setDetail(null)} />
    </div>
  );
}

type SeriesPoint = { ts: number; tokens: number; input_tokens: number; output_tokens: number; cost_usd: number; calls: number };

/** 用量趋势图:输入/输出 tokens 堆叠柱(左轴)+ 调用次数折线(右轴隐藏,tooltip 里体现)。 */
function UsageCharts({ points }: { points: SeriesPoint[] }) {
  const border = cssVar("--color-border", "#e4e4e7");
  const muted = cssVar("--color-muted-foreground", "#71717a");
  const fmtDay2 = (ts: number) => { const d = new Date(ts * 1000); return `${d.getMonth() + 1}/${d.getDate()}`; };
  const compact = (v: number) => (v >= 1_000_000 ? `${(v / 1_000_000).toFixed(1)}M` : v >= 1_000 ? `${(v / 1_000).toFixed(0)}K` : String(v));
  const option: EChartsCoreOption = {
    grid: { left: 8, right: 8, top: 34, bottom: 0, containLabel: true },
    legend: {
      top: 0, left: "center", itemWidth: 10, itemHeight: 10, textStyle: { color: muted, fontSize: 11 },
      data: ["输入 tokens", "输出 tokens", "调用次数"],
    },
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
      type: "category", data: points.map((p) => fmtDay2(p.ts)), boundaryGap: true,
      axisTick: { show: false }, axisLine: { lineStyle: { color: border } },
      axisLabel: { color: muted, fontSize: 11 },
    },
    yAxis: [
      { type: "value", splitLine: { lineStyle: { type: "dashed", color: border } }, axisLabel: { color: muted, fontSize: 11, formatter: compact } },
      { type: "value", show: false },
    ],
    series: [
      // 柱色用靛紫系(数据可视化强调色),输入深、输出浅,堆叠体现总量构成。
      { name: "输入 tokens", type: "bar", stack: "tokens", data: points.map((p) => p.input_tokens ?? 0), barMaxWidth: 18, itemStyle: { color: "#6366f1" } },
      { name: "输出 tokens", type: "bar", stack: "tokens", data: points.map((p) => p.output_tokens ?? 0), barMaxWidth: 18, itemStyle: { color: "#a5b4fc", borderRadius: [3, 3, 0, 0] } },
      { name: "调用次数", type: "line", yAxisIndex: 1, data: points.map((p) => p.calls), smooth: true, symbol: "circle", symbolSize: 5, itemStyle: { color: "#f59e0b" }, lineStyle: { width: 2, color: "#f59e0b" } },
    ],
  };
  return <EChart option={option} height={220} />;
}

// token 数紧凑格式(预算条用):1.2M / 45K / 800。
const compactTokens = (n: number) =>
  n >= 1_000_000 ? `${(n / 1_000_000).toFixed(n % 1_000_000 ? 1 : 0)}M` : n >= 1_000 ? `${(n / 1_000).toFixed(0)}K` : String(n);

/** 充值页:余额 · 套餐余量 · 可购买套餐 · 我的订单。
 *
 * 独立成页的原因:原来充值卡片塞在概览里,支付开通后用户从「额度不足」的提示点过来,
 * 得先在概览里翻找;而订单也需要固定入口 —— 支付成功但额度没到账时,
 * 用户手里唯一能提供的线索就是订单号。
 */
function RechargePanel({ summary, quota, onChanged }: {
  summary: { granted: number; used: number; balance: number } | null;
  quota: QuotaInfo | null;
  onChanged: () => void;
}) {
  const [plans, setPlans] = useState<PlanCard[]>([]);
  const [orders, setOrders] = useState<MyOrder[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [topup, setTopup] = useState<TopupOptions | null>(null);
  const [topupQuote, setTopupQuote] = useState<TopupQuote | null>(null);
  const [topupCustom, setTopupCustom] = useState("");
  const [topupBusy, setTopupBusy] = useState(false);
  const [flash, setFlash] = useState<{ kind: "ok" | "warn" | "err"; text: string; payUrl?: string } | null>(null);
  const [ordersLoaded, setOrdersLoaded] = useState(false);

  const loadOrders = async () => {
    try { const r = await api.myOrders(); setOrders(r.data ?? []); }
    catch { /* 订单拉取失败不影响购买 */ }
    finally { setOrdersLoaded(true); }
  };

  useEffect(() => {
    api.plans().then((r) => setPlans(r.data ?? [])).catch(() => { /* 静默 */ });
    api.topupOptions().then((r) => {
      setTopup(r);
      const preferred = r.presets.find((q) => q.amount_cents === 1_000) ?? r.presets[0];
      if (preferred) setTopupQuote(preferred);
    }).catch(() => { /* 规则未加载时仍可查看套餐 */ });
    void loadOrders();
  }, []);

  // 自定义金额防抖取后端权威报价;tokens 永远由后端按配置换算。
  useEffect(() => {
    if (!topupCustom.trim()) return;
    const cents = Math.round(Number(topupCustom) * 100);
    if (!Number.isSafeInteger(cents) || cents <= 0) { setTopupQuote(null); return; }
    let cancelled = false;
    const t = window.setTimeout(() => {
      api.topupQuote(cents).then((q) => { if (!cancelled) setTopupQuote(q); }).catch(() => { if (!cancelled) setTopupQuote(null); });
    }, 250);
    return () => { cancelled = true; window.clearTimeout(t); };
  }, [topupCustom]);

  const planName = (id: string | null) => id ? (plans.find((p) => p.id === id)?.name ?? id) : "按量充值";
  const pad = (n: number) => String(n).padStart(2, "0");
  const fmtTime = (ts: number) => {
    const d = new Date(ts * 1000);
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  };
  const STATUS: Record<string, { label: string; cls: string }> = {
    pending: { label: "待支付", cls: "text-amber-600" },
    paid: { label: "已完成", cls: "text-emerald-600" },
    failed: { label: "已失败", cls: "text-destructive" },
  };
  const liveBuckets = (quota?.plan_buckets ?? []).filter((b) => !b.expired && b.remaining_tokens > 0);

  const buy = async (p: PlanCard) => {
    setBusy(p.id); setFlash(null);
    try {
      const order = await api.createPaymentOrder(p.id);
      // 免费套餐(price=0)后端直接发放,返回 {free:true},没有订单号 ——
      // 早期版本在这里拼出"订单 undefined",会让人以为下了个坏单。
      if (order.free) {
        setFlash({ kind: "ok", text: `「${p.name}」为免费套餐,额度已直接发放到账户` });
        onChanged();
        return;
      }
      setFlash({
        kind: "ok",
        text: `已生成订单 ${order.order_id ?? ""}${order.pay_url ? ",请在新窗口完成支付" : ",请完成支付"}`,
        payUrl: order.pay_url ?? undefined,
      });
      // 自动拉起 + 保底可点链接:被浏览器拦截弹窗时用户仍能继续,而不是以为没反应。
      if (order.pay_url) window.open(order.pay_url, "_blank", "noopener");
      void loadOrders();
    } catch (e: any) {
      if (e?.status === 501) {
        // 501 = 部署方还没接支付渠道。这是部署状态而非故障,别让用户反复重试。
        setFlash({ kind: "warn", text: "在线支付尚未开通。请联系管理员充值,或前往「奖励」页领取额度。" });
      } else {
        setFlash({ kind: "err", text: e?.message ?? "下单失败,请稍后重试" });
      }
    } finally { setBusy(null); }
  };

  const buyTopup = async () => {
    if (!topupQuote) return;
    setTopupBusy(true); setFlash(null);
    try {
      const order = await api.createTopupOrder(topupQuote.amount_cents);
      setFlash({
        kind: "ok",
        text: `已生成按量充值订单 ${order.order_id ?? ""}${order.pay_url ? ",请在新窗口完成支付" : ",请完成支付"}`,
        payUrl: order.pay_url ?? undefined,
      });
      if (order.pay_url) window.open(order.pay_url, "_blank", "noopener");
      void loadOrders();
    } catch (e: any) {
      if (e?.status === 501) setFlash({ kind: "warn", text: "在线支付尚未开通。请联系管理员为账户充值按量余额。" });
      else setFlash({ kind: "err", text: e?.message ?? "按量充值下单失败,请稍后重试" });
    } finally { setTopupBusy(false); }
  };

  return (
    <div className="space-y-5">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.3fr)]">
        <Card>
          <CardHeader className="pb-2"><CardTitle className="text-base">按量余额（不过期）</CardTitle></CardHeader>
          <CardContent>
            <div className="mono text-3xl font-bold tracking-tight">
              {quota ? quota.balance.toLocaleString() : "…"}
              <span className="ml-1 text-sm font-medium text-muted-foreground">tokens</span>
            </div>
            <p className="mt-2 text-xs text-muted-foreground">
              {summary ? `可用总额（含套餐）${summary.balance.toLocaleString()} · 累计已消耗 ${summary.used.toLocaleString()}`
                : "正在加载…"}
            </p>
            {quota && quota.balance < 0 && (
              <p className="mt-2 text-xs text-destructive">已欠费,调用会被拒绝。</p>
            )}
          </CardContent>
        </Card>
        <Card>
          <CardHeader className="pb-2"><CardTitle className="text-base">套餐余量</CardTitle></CardHeader>
          <CardContent>
            {liveBuckets.length === 0 ? (
              <p className="text-sm text-muted-foreground">暂无生效中的套餐额度。</p>
            ) : (
              <div className="space-y-2">
                {liveBuckets.map((b) => (
                  <div key={b.id} className="flex items-center justify-between gap-3 rounded-lg border bg-muted/30 px-3 py-2">
                    <div className="min-w-0">
                      <div className="truncate text-sm font-medium">{b.plan_name}</div>
                      <div className="text-xs text-muted-foreground">到期 {fmtTime(b.expires_at)}</div>
                    </div>
                    <div className="mono shrink-0 text-sm font-semibold">{compactTokens(b.remaining_tokens)}</div>
                  </div>
                ))}
              </div>
            )}
          </CardContent>
        </Card>
      </div>

      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="text-base">按量充值</CardTitle>
              <p className="mt-1 text-xs text-muted-foreground">充值进入主余额，按每次 API 实际消耗的 tokens 扣费；主余额不过期，充值金额越高赠送比例越高。</p>
            </div>
            {topup && <Badge variant="muted">¥1 = {compactTokens(topup.tokens_per_yuan)} tokens</Badge>}
          </div>
        </CardHeader>
        <CardContent className="space-y-4">
          {!topup ? (
            <p className="text-sm text-muted-foreground">正在读取按量充值规则…</p>
          ) : !topup.enabled ? (
            <p className="text-sm text-muted-foreground">按量充值当前未开放。</p>
          ) : (
            <>
              <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-5">
                {topup.presets.map((q) => {
                  const selected = !topupCustom && topupQuote?.amount_cents === q.amount_cents;
                  return (
                    <button key={q.amount_cents} type="button" onClick={() => { setTopupCustom(""); setTopupQuote(q); }}
                      className={cn("relative rounded-xl border bg-card p-3 text-left transition-colors hover:border-primary/50",
                        selected && "border-primary bg-primary/5 ring-2 ring-primary/15")}>
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-base font-semibold">¥{(q.amount_cents / 100).toFixed(q.amount_cents % 100 ? 2 : 0)}</span>
                        {q.bonus_bps > 0 && <Badge variant="success">+{(q.bonus_bps / 100).toFixed(q.bonus_bps % 100 ? 1 : 0)}%</Badge>}
                      </div>
                      <div className="mono mt-1 text-xs text-muted-foreground">到账 {compactTokens(q.total_tokens)} tokens</div>
                    </button>
                  );
                })}
              </div>
              <div className="grid gap-3 rounded-xl border bg-muted/25 p-3 md:grid-cols-[minmax(0,220px)_minmax(0,1fr)_auto] md:items-center">
                <div>
                  <label htmlFor="topup-custom" className="mb-1 block text-xs font-medium text-muted-foreground">自定义金额（元）</label>
                  <Input id="topup-custom" type="number" inputMode="decimal" min={topup.min_cents / 100} max={topup.max_cents / 100}
                    step="1" placeholder={`${topup.min_cents / 100}–${topup.max_cents / 100}`} value={topupCustom}
                    onChange={(e) => { setTopupCustom(e.target.value); setTopupQuote(null); }} />
                </div>
                <div className="min-w-0 text-sm">
                  {topupQuote ? (
                    <>
                      <div className="font-semibold text-foreground">预计到账 <span className="mono">{topupQuote.total_tokens.toLocaleString()}</span> tokens</div>
                      <div className="mt-0.5 text-xs text-muted-foreground">基础 {topupQuote.base_tokens.toLocaleString()}
                        {topupQuote.bonus_tokens > 0 ? ` + 赠送 ${topupQuote.bonus_tokens.toLocaleString()}（+${(topupQuote.bonus_bps / 100).toFixed(topupQuote.bonus_bps % 100 ? 1 : 0)}%）` : "，满 ¥10 起有阶梯赠送"}</div>
                    </>
                  ) : (
                    <span className="text-xs text-muted-foreground">请输入 ¥{(topup.min_cents / 100).toFixed(0)}–¥{(topup.max_cents / 100).toLocaleString()} 之间的金额，系统会自动计算到账额度。</span>
                  )}
                </div>
                <Button onClick={() => void buyTopup()} disabled={topupBusy || !topupQuote}>
                  {topupBusy ? "处理中…" : topupQuote ? `立即充值 ¥${(topupQuote.amount_cents / 100).toFixed(topupQuote.amount_cents % 100 ? 2 : 0)}` : "输入金额"}
                </Button>
              </div>
            </>
          )}
        </CardContent>
      </Card>

      {flash && (
        <div className={cn("rounded-lg border px-3 py-2 text-xs",
          flash.kind === "ok" ? "border-emerald-500/30 bg-emerald-500/5 text-emerald-700"
            : flash.kind === "warn" ? "border-amber-500/30 bg-amber-500/5 text-amber-700"
              : "border-destructive/30 bg-destructive/5 text-destructive")}>
          {flash.text}
          {flash.payUrl && (
            <a href={flash.payUrl} target="_blank" rel="noopener noreferrer" className="ml-2 font-semibold underline">打开支付页</a>
          )}
        </div>
      )}

      <Card>
        <CardHeader>
          <div className="flex items-center gap-2">
            <CardTitle className="text-base">购买套餐</CardTitle>
            <ShoppingCart className="h-4 w-4 text-primary" />
          </div>
          <p className="text-xs text-muted-foreground">额度到账后优先消耗临期套餐,耗尽再扣主余额。</p>
        </CardHeader>
        <CardContent className="space-y-3">
          {plans.length === 0 ? (
            <p className="text-sm text-muted-foreground">管理员还没有上架可购买的套餐。</p>
          ) : (
            <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
              {plans.map((p) => (
                <div key={p.id} className="flex flex-col rounded-xl border bg-card p-4 shadow-card">
                  <div className="flex items-start justify-between gap-2">
                    <div className="text-[0.95rem] font-semibold">{p.name}</div>
                    <div className="text-xl font-bold tracking-tight">
                      ¥{(p.price_cents / 100).toFixed(p.price_cents % 100 ? 2 : 0)}
                    </div>
                  </div>
                  <div className="mt-1 text-[0.8rem] text-muted-foreground">
                    {compactTokens(p.token_quota)} tokens
                    {p.reset_period && p.reset_period !== "none" ? "/周期" : ""}
                    {" · "}
                    {p.reset_period === "daily" ? "每日重置" : p.reset_period === "weekly" ? "每周重置"
                      : p.reset_period === "monthly" ? "每月重置" : `有效期 ${p.validity_days} 天`}
                    {p.reset_period && p.reset_period !== "none" ? `(总有效期 ${p.validity_days} 天)` : ""}
                  </div>
                  {p.description && (
                    <p className="mt-1.5 line-clamp-2 text-[0.8rem] text-muted-foreground" title={p.description}>{p.description}</p>
                  )}
                  <button
                    onClick={() => void buy(p)}
                    disabled={busy === p.id || !!p.limit_reached}
                    className="mt-3 inline-flex h-9 items-center justify-center rounded-lg bg-primary px-3 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:opacity-60"
                  >
                    {busy === p.id ? "处理中…" : p.limit_reached ? (p.price_cents === 0 ? "已领取" : "已达购买上限") : p.price_cents === 0 ? "免费领取" : "立即购买"}
                  </button>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <div className="flex items-center justify-between gap-3">
            <CardTitle className="text-base">我的订单</CardTitle>
            <Button variant="ghost" size="sm" onClick={() => void loadOrders()}>
              <RefreshCw className="h-4 w-4" />刷新
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          {!ordersLoaded ? (
            <p className="text-sm text-muted-foreground">正在加载…</p>
          ) : orders.length === 0 ? (
            <p className="text-sm text-muted-foreground">还没有订单。</p>
          ) : (
            <div className="overflow-x-auto">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>订单号</TableHead>
                    <TableHead>类型</TableHead>
                    <TableHead>金额</TableHead>
                    <TableHead>状态</TableHead>
                    <TableHead>下单时间</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {orders.map((o) => (
                    <TableRow key={o.order_id}>
                      <TableCell className="mono text-xs">{o.order_id}</TableCell>
                      <TableCell className="text-sm">{planName(o.plan_id)}{!o.plan_id && <span className="mono ml-1 text-xs text-muted-foreground">+{o.tokens.toLocaleString()} tokens</span>}</TableCell>
                      <TableCell className="text-sm">¥{(o.amount_cents / 100).toFixed(2)}</TableCell>
                      <TableCell className={cn("text-sm", STATUS[o.status]?.cls ?? "text-muted-foreground")}>
                        {STATUS[o.status]?.label ?? o.status}
                      </TableCell>
                      <TableCell className="text-xs text-muted-foreground">{fmtTime(o.created_at)}</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}
          <p className="mt-3 text-xs text-muted-foreground">
            支付后若额度未到账,请把订单号提供给管理员核对;同一笔订单不要重复下单。
          </p>
        </CardContent>
      </Card>
    </div>
  );
}

/** 我的套餐卡:品牌渐变底,展示套餐名 + 余额 + 消耗进度。 */
function PlanHero({ quota, summary }: { quota: QuotaInfo | null; summary: { granted: number; used: number; balance: number } | null }) {
  const pct = summary && summary.granted > 0 ? Math.max(0, Math.min(100, Math.round((summary.used / summary.granted) * 100))) : 0;
  const lim = (v: number | null | undefined) => (v == null ? "不限" : v.toLocaleString());
  return (
    <div className="brand-gradient relative overflow-hidden rounded-2xl p-5 text-white shadow-sm md:p-6">
      <div className="pointer-events-none absolute -right-10 -top-14 h-44 w-44 rounded-full bg-white/10" />
      <div className="pointer-events-none absolute -bottom-16 right-24 h-36 w-36 rounded-full bg-white/10" />
      <div className="relative flex flex-wrap items-start justify-between gap-4">
        <div>
          <div className="flex items-center gap-1.5 text-[0.8rem] font-medium text-white/80">
            <Sparkles className="h-3.5 w-3.5" /> 当前套餐
          </div>
          <div className="mt-1 text-2xl font-bold tracking-tight md:text-3xl">{quota?.plan?.name ?? "默认套餐"}</div>
          <p className="mt-1.5 text-[0.8rem] text-white/80">
            并发 {lim(quota?.concurrency.limit)} · RPM {lim(quota?.rpm.limit)} · TPM {lim(quota?.tpm.limit)}
          </p>
        </div>
        <div className="text-right">
          <div className="text-[0.8rem] text-white/80">余额(tokens)</div>
          <div className="mono text-3xl font-bold tracking-tight md:text-4xl">{summary ? summary.balance.toLocaleString() : "…"}</div>
        </div>
      </div>
      <div className="relative mt-4">
        <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/25">
          <div className="h-full rounded-full bg-white/90 transition-all" style={{ width: `${pct}%` }} />
        </div>
        <p className="mt-1.5 text-xs text-white/75">
          已用 {summary ? summary.used.toLocaleString() : "…"} / 总量 {summary ? summary.granted.toLocaleString() : "…"}({pct}%)
        </p>
      </div>
      {quota?.plan_buckets && quota.plan_buckets.length > 0 && (
        <div className="relative mt-3 flex flex-wrap gap-1.5">
          {quota.plan_buckets.map((b) => (
            <span key={b.id} className={"rounded-full px-2.5 py-1 text-xs font-medium " + (b.expired ? "bg-white/10 text-white/50 line-through" : "bg-white/15 text-white")}
              title={b.expired ? "已过期" : `到期:${new Date(b.expires_at * 1000).toLocaleDateString()}`}>
              {b.plan_name} {b.remaining_tokens.toLocaleString()}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

/** 限额格:图标 + 名称 + 已用/上限 + 进度条(limit=null 视为不限,不画进度)。hint = 限额来源标注。 */
function QuotaCell({ icon: Icon, label, limit, used, fmt, hint }: {
  icon: any; label: string; limit: number | null; used: number; fmt?: (n: number) => string; hint?: string;
}) {
  const unlimited = limit == null;
  const pct = !unlimited && limit > 0 ? Math.min(100, Math.round((used / limit) * 100)) : 0;
  const danger = !unlimited && pct >= 90;
  const f = fmt ?? ((n: number) => n.toLocaleString());
  return (
    <div className="rounded-xl border bg-card p-4 shadow-card">
      <div className="flex items-center gap-1.5 text-[0.8rem] text-muted-foreground"><Icon className="h-4 w-4" />{label}</div>
      <div className="mono mt-1.5 truncate text-xl font-bold tracking-tight" title={`${f(used)} / ${unlimited ? "不限" : f(limit)}`}>
        {f(used)}<span className="text-[0.8rem] font-normal text-muted-foreground"> / {unlimited ? "不限" : f(limit)}</span>
      </div>
      <div className="mt-2 h-1 w-full overflow-hidden rounded-full bg-muted">
        <div className={cn("h-full rounded-full transition-all", danger ? "bg-destructive" : "bg-primary")}
          style={{ width: `${unlimited ? 0 : pct}%` }} />
      </div>
      {hint && <div className="mt-1.5 text-xs text-muted-foreground/70" title="该限额的配置来源:用户显式设置 > 用户组 > 全局默认">来源:{hint}</div>}
    </div>
  );
}

/** 密码输入框(带小眼睛切换)。 */
function PwInput({ value, onChange, placeholder, autoFocus }: {
  value: string; onChange: (v: string) => void; placeholder: string; autoFocus?: boolean;
}) {
  const [show, setShow] = useState(false);
  return (
    <div className="relative">
      <Input type={show ? "text" : "password"} placeholder={placeholder} value={value}
        onChange={(e) => onChange(e.target.value)} autoFocus={autoFocus} className="pr-9" />
      <button type="button" onClick={() => setShow(!show)} title={show ? "隐藏密码" : "显示密码"}
        className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-1 text-muted-foreground hover:text-foreground">
        {show ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
      </button>
    </div>
  );
}

/** 修改密码弹窗:旧密码校验 + 新密码两遍输入,成功后自动关闭。 */
function PasswordDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [oldPw, setOldPw] = useState("");
  const [newPw, setNewPw] = useState("");
  const [confirmPw, setConfirmPw] = useState("");
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const [ok, setOk] = useState(false);
  useEffect(() => {
    if (open) { setOldPw(""); setNewPw(""); setConfirmPw(""); setErr(""); setOk(false); }
  }, [open]);
  const submit = async () => {
    setErr("");
    if (newPw.length < 8) { setErr("新密码至少 8 位"); return; }
    if (newPw !== confirmPw) { setErr("两次输入的新密码不一致"); return; }
    setBusy(true);
    try {
      await api.changePassword(oldPw, newPw);
      setOk(true);
      window.setTimeout(onClose, 1200);
    } catch (e: any) { setErr(e.message); } finally { setBusy(false); }
  };
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>修改密码</DialogTitle>
          <DialogDescription>修改成功后请用新密码重新登录(其他已登录会话不受影响)。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <PwInput value={oldPw} onChange={setOldPw} placeholder="当前密码" autoFocus />
          <PwInput value={newPw} onChange={setNewPw} placeholder="新密码(至少 8 位)" />
          <PwInput value={confirmPw} onChange={setConfirmPw} placeholder="再输一遍新密码" />
          {ok && <p className="flex items-center gap-1 text-sm text-success"><CheckCircle2 className="h-4 w-4" />密码已修改</p>}
          {err && <p className="text-sm text-destructive">{err}</p>}
        </div>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose} disabled={busy}>取消</Button>
          <Button onClick={submit} disabled={busy || !oldPw || !newPw || !confirmPw}>
            <ShieldCheck className="h-4 w-4" />{ok ? "已完成" : busy ? "提交中…" : "确认修改"}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

export default function App() {
  const [authed, setAuthed] = useState(!!getToken());
  // 全局 401:api 层广播 relay:auth-expired,这里清 token 并跳回统一登录页。
  useEffect(() => {
    const onExpired = () => { clearToken(); setAuthed(false); };
    window.addEventListener("relay:auth-expired", onExpired);
    return () => window.removeEventListener("relay:auth-expired", onExpired);
  }, []);
  // 无登录态:一律跳转统一登录页(登录/注册/重置都集中在那里,本应用不再内置认证页)。
  useEffect(() => {
    if (!authed) window.location.replace(SITE_PREFIX + "/login");
  }, [authed]);
  if (!authed) return null;
  return (
    <BrowserRouter basename={APP_BASE}>
      <Dashboard onLogout={() => { clearToken(); localStorage.removeItem("relay_admin_token"); setAuthed(false); }} />
    </BrowserRouter>
  );
}

type Section = "overview" | "recharge" | "keys" | "models" | "chat" | "rewards" | "usage" | "docs";
const NAV_ALL: { path: string; label: string; icon: any }[] = [
  { path: "/", label: "概览", icon: LayoutDashboard },
  { path: "/recharge", label: "充值", icon: ShoppingCart },
  { path: "/keys", label: "API 密钥", icon: KeyRound },
  { path: "/models", label: "模型广场", icon: Boxes },
  { path: "/chat", label: "对话", icon: MessageSquare },
  { path: "/rewards", label: "奖励", icon: Gift },
  { path: "/usage", label: "对话日志", icon: Receipt },
  { path: "/docs", label: "API 文档", icon: BookOpen },
];

function Dashboard({ onLogout }: { onLogout: () => void }) {
  const loc = useLocation();
  const navigate = useNavigate();
  const [mobileOpen, setMobileOpen] = useState(false);
  const [summary, setSummary] = useState<{ granted: number; used: number; balance: number } | null>(null);
  const [quota, setQuota] = useState<QuotaInfo | null>(null);
  const [phone, setPhone] = useState("");
  const [keys, setKeys] = useState<KeyInfo[]>([]);
  const [usage, setUsage] = useState<any[]>([]);
  const [usageTotal, setUsageTotal] = useState(0);
  const [usagePage, setUsagePage] = useState(1);
  const [usagePageSize, setUsagePageSize] = useState(20);
  const [usageSummary, setUsageSummary] = useState<UsageSummary | null>(null);
  const [usageModel, setUsageModel] = useState("");
  const [usageDays, setUsageDays] = useState<number | null>(null);
  const [usageStatus, setUsageStatus] = useState<"all" | "ok" | "fail">("all");
  const [usageExporting, setUsageExporting] = useState(false);
  const [usageExportErr, setUsageExportErr] = useState("");
  const [usageErr, setUsageErr] = useState("");
  // 快速切换筛选时丢弃先发后至的旧响应，避免表格/汇总与当前筛选条件错位。
  const usageReqSeq = useRef(0);
  const [booted, setBooted] = useState(false);
  const [onboardingDismissed, setOnboardingDismissed] = useState(() => localStorage.getItem("relay_portal_onboarding_dismissed") === "1");
  const [models, setModels] = useState<ModelCard[]>([]);
  const [series, setSeries] = useState<SeriesPoint[]>([]);
  const [seriesDays, setSeriesDays] = useState(30);
  const [reveal, setReveal] = useState<{ kind: string; key: string; pending_approval?: boolean } | null>(null);
  const [rewardsEnabled, setRewardsEnabled] = useState(false);
  const [version, setVersion] = useState("");
  const [pwOpen, setPwOpen] = useState(false);
  // 管理员身份(SSO 进入的账号):侧边栏显示「返回管理端」。
  const [isAdmin, setIsAdmin] = useState(false);
  // 费用展示币种(全局配置):usd(默认)| cny。
  const [currency, setCurrency] = useState<"usd" | "cny">("usd");
  const [cnyRate, setCnyRate] = useState<number>(7.2);
  const fmtCost = makeCostFormatter(currency, cnyRate);
  useEffect(() => { healthz().then((h) => setVersion(h.version)).catch(() => {}); }, []);
  const nav = NAV_ALL.filter((n) => n.path !== "/rewards" || rewardsEnabled);
  const section: Section = loc.pathname.startsWith("/chat") ? "chat"
    : loc.pathname.startsWith("/recharge") ? "recharge"
    : loc.pathname.startsWith("/models") ? "models"
    : loc.pathname.startsWith("/keys") ? "keys"
    : loc.pathname.startsWith("/rewards") ? "rewards"
    : loc.pathname.startsWith("/usage") ? "usage"
    : loc.pathname.startsWith("/docs") ? "docs" : "overview";
  // 奖励功能关闭时,强制回退到概览页
  const effectiveSection = section === "rewards" && !rewardsEnabled ? "overview" as Section : section;
  // 标题与内容一致(按 effectiveSection 而非原始路径判断),避免奖励关闭时标题/内容不一致。
  const title = effectiveSection === "chat" ? "对话" : effectiveSection === "recharge" ? "充值" : effectiveSection === "models" ? "模型广场" : effectiveSection === "rewards" ? "奖励"
    : effectiveSection === "keys" ? "API 密钥" : effectiveSection === "usage" ? "对话日志" : effectiveSection === "docs" ? "API 文档" : "概览";

  const loadUsage = async () => {
    const seq = ++usageReqSeq.current;
    setUsageErr("");
    try {
      const now = Math.floor(Date.now() / 1000);
      const u = await api.usage(usagePage, usagePageSize, {
        model: usageModel || undefined,
        status: usageStatus === "all" ? undefined : usageStatus,
        start: usageDays ? now - usageDays * 86400 : undefined,
        end: usageDays ? now : undefined,
      });
      if (seq !== usageReqSeq.current) return;
      setUsage(u.data); setUsageTotal(u.total); setUsageSummary(u.summary ?? null);
    } catch (e: any) {
      if (seq !== usageReqSeq.current) return;
      if (String(e.message).includes("auth")) { onLogout(); return; }
      // 失败时不能把旧表格/旧汇总继续挂在新的筛选条件下。
      setUsage([]); setUsageTotal(0); setUsageSummary(null);
      setUsageErr(e?.message || "加载失败，请稍后重试");
    }
  };
  useEffect(() => { loadUsage(); }, [usagePage, usagePageSize, usageModel, usageDays, usageStatus]);
  useEffect(() => { setUsageExportErr(""); }, [usageModel, usageDays, usageStatus]);

  const exportUsageCsv = async () => {
    if (usageExporting) return;
    setUsageExporting(true);
    setUsageExportErr("");
    try {
      const now = Math.floor(Date.now() / 1000);
      const filters = {
        model: usageModel || undefined,
        status: usageStatus === "all" ? undefined : usageStatus,
        start: usageDays ? now - usageDays * 86400 : undefined,
        // 导出期间冻结上界：即使有新调用写入，分页结果也保持一致。
        end: now,
      };
      const pageSize = 100;
      const first = await api.usage(1, pageSize, filters);
      const total = first.total ?? 0;
      if (total > 5000) {
        setUsageExportErr(`筛选结果共 ${total.toLocaleString()} 条，单次最多导出 5,000 条，请缩小时间范围后再试`);
        return;
      }
      const all: any[] = [...first.data];
      const pages = Math.min(first.total_pages || 1, 50);
      for (let p = 2; p <= pages; p++) {
        const r = await api.usage(p, pageSize, filters);
        all.push(...r.data);
      }
      const header = ["时间", "模型", "供应商", "输入tokens", "输出tokens", "计费tokens", "倍率", "耗时(ms)", "费用(USD)", "状态", "缓存命中"];
      const lines = all.map((r) => {
        const raw = String(r.created_at ?? "").replace(/^@/, "");
        const tsMs = /^\d+$/.test(raw) ? Number(raw) * 1000 : NaN;
        const d = isFinite(tsMs) ? new Date(tsMs) : (r.created_at ? new Date(r.created_at) : null);
        const time = d && !isNaN(d.getTime()) ? d.toLocaleString("zh-CN", { hour12: false }) : String(r.created_at ?? "");
        return [time, r.model ?? "", r.provider ?? "", r.input_tokens ?? 0, r.output_tokens ?? 0, r.charged_tokens ?? 0,
          r.bill_multiplier ?? "", r.latency_ms ?? "", r.cost_usd ?? 0, r.status ?? "",
          r.kind === "cache" ? "精确" : r.kind === "semantic" ? "语义" : ""];
      });
      const csv = "\uFEFF" + [header, ...lines].map((row) => row.map(csvCell).join(",")).join("\r\n");
      const blob = new Blob([csv], { type: "text/csv;charset=utf-8;" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      const nowDate = new Date();
      const pad2 = (n: number) => String(n).padStart(2, "0");
      const stamp = `${nowDate.getFullYear()}${pad2(nowDate.getMonth() + 1)}${pad2(nowDate.getDate())}-${pad2(nowDate.getHours())}${pad2(nowDate.getMinutes())}`;
      a.href = url; a.download = `relay-usage-${stamp}.csv`;
      document.body.appendChild(a); a.click(); a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
    } catch (e: any) {
      setUsageExportErr(e?.message || "导出失败");
    } finally {
      setUsageExporting(false);
    }
  };

  const [loadErr, setLoadErr] = useState("");
  const refresh = async () => {
    // 并行拉取但各自独立结算:单个接口失败不应让整页数据空白。
    const [me, k, m, s, q] = await Promise.allSettled([api.me(), api.keys(), api.models(), api.summary(), api.quota()]);
    const all = [me, k, m, s, q];
    // 任一请求因鉴权失败 → 统一登出。
    if (all.some((r) => r.status === "rejected" && String((r as PromiseRejectedResult).reason?.message || "").includes("auth"))) { onLogout(); return; }
    if (me.status === "fulfilled") { setPhone(me.value.phone || ""); setIsAdmin(!!(me.value as any).is_admin); }
    if (k.status === "fulfilled") setKeys(k.value.data);
    if (m.status === "fulfilled") setModels(m.value.data);
    if (s.status === "fulfilled") setSummary(s.value);
    if (q.status === "fulfilled") setQuota(q.value);
    const failed = all.filter((r) => r.status === "rejected").length;
    setLoadErr(failed ? `有 ${failed} 项数据加载失败,其余内容已正常显示。` : "");
    setBooted(true);
  };
  useEffect(() => { refresh(); }, []);

  // 套餐限额的实时用量(RPM/TPM/并发)每 20s 轻量轮询。
  useEffect(() => {
    const t = window.setInterval(() => { api.quota().then(setQuota).catch(() => {}); }, 20_000);
    return () => window.clearInterval(t);
  }, []);

  // 配置未就绪前不重定向,避免深链 /rewards 在配置返回前被误判为「奖励已关闭」而跳回首页。
  const [configLoaded, setConfigLoaded] = useState(false);
  useEffect(() => {
    api.config().then((c) => {
      setRewardsEnabled(c.rewards_enabled);
      if (c.currency === "cny" || c.currency === "usd") setCurrency(c.currency);
      if (c.cny_rate && c.cny_rate > 0) setCnyRate(c.cny_rate);
    }).catch(() => {}).finally(() => setConfigLoaded(true));
  }, []);
  // 奖励关闭时直接访问 /rewards:把地址栏也纠正回首页,与导航/标题/内容保持一致。
  useEffect(() => {
    if (configLoaded && section === "rewards" && !rewardsEnabled) navigate("/", { replace: true });
  }, [configLoaded, section, rewardsEnabled, navigate]);

  useEffect(() => {
    api.series(seriesDays).then((ser) => setSeries(ser.data)).catch(() => {});
  }, [seriesDays]);
  // 区间汇总统计(概览页用量趋势卡顶部展示)。
  const sumIn = series.reduce((a, p) => a + (p.input_tokens ?? 0), 0);
  const sumOut = series.reduce((a, p) => a + (p.output_tokens ?? 0), 0);
  const sumCalls = series.reduce((a, p) => a + (p.calls ?? 0), 0);

  // 新用户引导:三步均完成后自动隐藏;用户也可手动隐藏并记住(本机)。
  const onboardingSteps = [
    { title: "创建 API 密钥", desc: "生成一把 Key，用于调用模型接口", done: keys.length > 0, path: "/keys", icon: KeyRound },
    { title: "获取额度", desc: "领取套餐或充值，开始使用", done: !!summary && summary.balance > 0, path: "/recharge", icon: ShoppingCart },
    // 使用累计已用 tokens（summary.used）而不是筛选后的日志 total：筛选 0 条不应让进度倒退，
    // 且在门户对话结束后 ChatView 的 onSent=refresh 会刷新 summary，自动点亮此步骤。
    { title: "发送第一个请求", desc: "在门户对话，或用自己的 Key 调用", done: !!summary && summary.used > 0, path: "/chat", icon: MessageSquare },
  ];
  const onboardingVisible = booted && !onboardingDismissed && !onboardingSteps.every((s) => s.done);
  const quickActions = [
    { label: "创建 API 密钥", desc: "生成 / 查看 API 密钥", path: "/keys", icon: KeyRound },
    { label: "查看对话日志", desc: "用量、耗时与费用", path: "/usage", icon: Receipt },
    { label: "充值 / 套餐", desc: "购买或领取套餐", path: "/recharge", icon: ShoppingCart },
    { label: "模型广场", desc: "查看模型与计费", path: "/models", icon: Boxes },
  ];

  // 桌面侧边栏收起态:与管理端同款交互(顶栏开关 + localStorage 记忆)。
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem("relay_portal_sidebar_collapsed") === "1");
  const toggleCollapsed = () => setCollapsed((c) => {
    localStorage.setItem("relay_portal_sidebar_collapsed", c ? "0" : "1");
    return !c;
  });

  // 收起/展开两态渲染:收起后为 68px 图标竖条,导航文字经 title 提示。
  const renderSidebar = (collapsed: boolean) => (
    <>
      <div className={cn("flex h-16 shrink-0 items-center justify-between", collapsed ? "justify-center px-2" : "px-4")}>
        <div className={cn("flex items-center gap-2.5", collapsed && "flex-col gap-0")}>
          <svg viewBox="0 0 64 64" className="h-9 w-9 shrink-0 drop-shadow-[0_4px_10px_rgba(99,102,241,0.35)]">
            <defs><linearGradient id="pg" x1="0%" y1="0%" x2="100%" y2="100%"><stop offset="0%" style={{stopColor:'#6366f1'}}/><stop offset="100%" style={{stopColor:'#8b5cf6'}}/></linearGradient></defs>
            <rect width="64" height="64" rx="14" fill="url(#pg)"/>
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
              <span className="mt-1 text-[0.75rem] font-medium tracking-[0.14em] text-subtle-foreground">USER PORTAL</span>
            </div>
          )}
        </div>
        {!collapsed && (
          <button className="rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted md:hidden" onClick={() => setMobileOpen(false)}><X className="h-5 w-5" /></button>
        )}
      </div>
      <nav className="flex-1 space-y-0.5 overflow-y-auto px-2.5 pb-2 pt-1">
        {nav.map((n) => (
          <NavLink key={n.path} to={n.path} end={n.path === "/"} onClick={() => setMobileOpen(false)} title={collapsed ? n.label : undefined}
            className={({ isActive }) => cn(
              "relative flex w-full items-center rounded-lg text-[0.95rem] transition-colors duration-150",
              collapsed ? "justify-center px-0 py-2.5" : "gap-3 px-3 py-2.5",
              isActive
                ? "bg-brand-50 font-semibold text-brand-700 before:absolute before:left-0 before:top-1/2 before:h-4 before:w-[3px] before:-translate-y-1/2 before:rounded-r-full before:bg-primary before:content-['']"
                : "font-medium text-muted-foreground hover:bg-muted hover:text-foreground")}>
            {({ isActive }) => (
              <>
                <n.icon className={cn("h-[18px] w-[18px] shrink-0", isActive ? "text-brand-600" : "text-subtle-foreground")} />
                {!collapsed && n.label}
              </>
            )}
          </NavLink>
        ))}
      </nav>
      <div className="space-y-0.5 border-t border-border px-2.5 py-3">
        {/* 手机号:SSO/后台创建的账号可能没有,为空时整行不渲染(避免出现孤立占位符)。 */}
        {phone && (
          <div className={cn("pb-2 text-xs text-muted-foreground", collapsed ? "px-0 text-center" : "px-3")} title={collapsed ? phone : undefined}>
            {collapsed ? <span className="mx-auto block h-1.5 w-1.5 rounded-full bg-border-strong" /> : phone}
          </div>
        )}
        {isAdmin && (
          <Button variant="ghost" size="sm" title={collapsed ? "返回管理端" : undefined}
            className={cn("text-[0.9rem] text-muted-foreground", collapsed ? "w-full justify-center" : "w-full justify-start gap-3")}
            onClick={() => { window.location.href = SITE_PREFIX + "/admin/"; }}>
            <ExternalLink className="h-[18px] w-[18px] shrink-0" />{!collapsed && "返回管理端"}
          </Button>
        )}
        <Button variant="ghost" size="sm" title={collapsed ? "修改密码" : undefined}
          className={cn("text-[0.9rem] text-muted-foreground", collapsed ? "w-full justify-center" : "w-full justify-start gap-3")}
          onClick={() => setPwOpen(true)}>
          <ShieldCheck className="h-[18px] w-[18px] shrink-0" />{!collapsed && "修改密码"}
        </Button>
        <Button variant="ghost" size="sm" title={collapsed ? "退出登录" : undefined}
          className={cn("text-[0.9rem] text-muted-foreground hover:text-destructive", collapsed ? "w-full justify-center" : "w-full justify-start gap-3")}
          onClick={onLogout}>
          <LogOut className="h-[18px] w-[18px] shrink-0" />{!collapsed && "退出登录"}
        </Button>
        {version && <div className={cn("pt-2 text-[0.8rem] tracking-wide text-subtle-foreground", collapsed ? "text-center" : "px-3")}>Relay v{version}</div>}
        {/* 法律页入口:注册弹层只放摘要,完整条款要随时可查(个保法要求「便于查阅」)。
            收起侧栏时不渲染——那里只剩图标,塞两个文字链接会把底部撑乱。 */}
        {!collapsed && (
          <div className="flex items-center gap-2 px-3 pt-1 pb-0.5 text-[0.75rem] text-subtle-foreground">
            <a href={SITE_PREFIX + "/terms"} target="_blank" rel="noopener noreferrer" className="transition-colors hover:text-foreground">服务条款</a>
            <span aria-hidden="true">·</span>
            <a href={SITE_PREFIX + "/privacy"} target="_blank" rel="noopener noreferrer" className="transition-colors hover:text-foreground">隐私政策</a>
          </div>
        )}
      </div>
    </>
  );
  const sidebar = renderSidebar(collapsed);

  return (
    // 全幅分区布局(与管理端同源):侧边栏上下顶天立地、贴住视口左缘,右侧仅一条分隔线;
    // 内容区紧贴侧栏、上下与右缘顶满,顶栏固定,只有下方内容随菜单切换。
    <div className="flex h-screen overflow-hidden bg-background">
      <aside className={cn(
        "hidden shrink-0 flex-col overflow-hidden border-r border-border bg-card transition-[width] duration-300 md:flex",
        collapsed ? "w-[68px]" : "w-60"
      )}>
        {collapsed ? renderSidebar(true) : sidebar}
      </aside>
      {mobileOpen && (
        <div className="fixed inset-0 z-40 md:hidden">
          <div className="absolute inset-0 bg-black/30 animate-[relay-veil-in_0.3s_var(--ease-out-expo)_both]" onClick={() => setMobileOpen(false)} />
          <aside className="absolute inset-y-0 left-0 flex w-64 flex-col overflow-hidden rounded-r-2xl border-r border-border bg-card shadow-drawer animate-[relay-sheet-in_0.34s_var(--ease-spring)_both]">{renderSidebar(false)}</aside>
        </div>
      )}

      <main className="flex min-w-0 flex-1 flex-col overflow-hidden bg-muted/50">
        <header className="flex h-16 shrink-0 items-center gap-3 border-b border-border bg-card px-4 md:px-6">
          <button className="rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted md:hidden" aria-label="打开菜单" onClick={() => setMobileOpen(true)}><Menu className="h-5 w-5" /></button>
          {/* 桌面侧边栏收起/展开开关:与管理端同款。 */}
          <button className="hidden rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted md:block" title={collapsed ? "展开菜单" : "收起菜单"} onClick={toggleCollapsed}>
            {collapsed ? <PanelLeftOpen className="h-5 w-5" /> : <PanelLeftClose className="h-5 w-5" />}
          </button>
          <h1 className="truncate text-[15px] font-semibold tracking-tight text-foreground">{title}</h1>
          <div className="ml-auto flex shrink-0 items-center gap-2">
            {summary && (
              <button type="button" onClick={() => navigate("/recharge")} title={`可用余额 ${summary.balance.toLocaleString()} tokens（点击查看/充值）`}
                className="inline-flex items-center gap-1.5 rounded-lg border bg-muted/40 px-2.5 py-1 text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground">
                <span>余额</span>
                <span className={cn("mono font-semibold", summary.balance < 0 ? "text-destructive" : "text-foreground")}>
                  {summary.balance < 0 ? `欠费 ${fmtBalanceShort(Math.abs(summary.balance))}` : fmtBalanceShort(summary.balance)}
                </span>
                {summary.balance === 0 && <span className="font-medium text-destructive">已用完</span>}
              </button>
            )}
          </div>
        </header>

        {loadErr && (
          <div className="flex shrink-0 flex-wrap items-center gap-3 border-b bg-destructive/5 px-4 py-2 text-xs text-destructive md:px-6">
            <span>{loadErr}</span>
            <Button variant="outline" size="sm" onClick={refresh}>重试</Button>
          </div>
        )}

        {effectiveSection === "chat" ? (
          // 对话页只能走三大对话端点:与卡片/详情保持一致,过滤掉网关暂不转发(语音/搜索)与纯向量模型。
          <ChatView models={models.filter((m) => !isUnsupportedModel(m) && !isEmbeddingModel(m)).map((m) => m.name)} onSent={refresh} />
        ) : effectiveSection === "models" ? (
          <div className="min-h-0 flex-1 overflow-auto">
            <div className="p-4 md:p-6">
              <ModelsView models={models} />
            </div>
          </div>
        ) : effectiveSection === "recharge" ? (
          <div className="min-h-0 flex-1 overflow-auto">
            <div className="p-4 md:p-6">
              <RechargePanel summary={summary} quota={quota} onChanged={refresh} />
            </div>
          </div>
        ) : effectiveSection === "keys" ? (
          <div className="min-h-0 flex-1 overflow-auto">
            <div className="p-4 md:p-6">
              <InterfaceCard baseUrl={`${window.location.origin}${SITE_PREFIX}/v1`} keys={keys} onReveal={setReveal} onChanged={refresh} />
            </div>
          </div>
        ) : effectiveSection === "docs" ? (
          <div className="min-h-0 flex-1 overflow-auto">
            <div className="p-4 md:p-6">
              <DocsView />
            </div>
          </div>
        ) : (
          <div className="min-h-0 flex-1 overflow-auto">
            <div className="p-4 md:p-6">
              {effectiveSection === "overview" ? (
                <div className="space-y-5">
                  <PlanHero quota={quota} summary={summary} />
                  {summary && summary.balance <= 0 && (
                    <div className="flex items-center gap-2 rounded-xl border border-destructive/30 bg-destructive/5 px-4 py-2.5 text-sm text-destructive">
                      余额已用完{summary.balance < 0 ? "(已欠费)" : ""},调用接口会被拒绝;请联系管理员充值或前往「奖励」页领取 token。
                    </div>
                  )}
                  {onboardingVisible && (
                    <Card>
                      <CardHeader>
                        <div className="flex flex-wrap items-start justify-between gap-2">
                          <div className="min-w-0">
                            <CardTitle className="text-base">开始使用</CardTitle>
                            <p className="mt-1 text-xs text-muted-foreground">几分钟内完成首次调用：{onboardingSteps.filter((s) => s.done).length}/3 已完成</p>
                          </div>
                          <Button variant="ghost" size="sm" className="h-7 px-2 text-xs text-muted-foreground"
                            onClick={() => { localStorage.setItem("relay_portal_onboarding_dismissed", "1"); setOnboardingDismissed(true); }}>
                            隐藏引导
                          </Button>
                        </div>
                      </CardHeader>
                      <CardContent>
                        <div className="grid gap-2 md:grid-cols-3">
                          {onboardingSteps.map((s, i) => (
                            <button key={s.title} type="button" onClick={() => navigate(s.path)}
                              className={cn("group flex flex-col rounded-xl border p-3 text-left transition-colors hover:border-primary/40 hover:bg-accent/40",
                                s.done && "border-success/30 bg-success/5")}>
                              <div className="flex items-center justify-between">
                                <span className={cn("inline-flex h-6 w-6 items-center justify-center rounded-full text-[0.7rem] font-semibold",
                                  s.done ? "bg-success/15 text-success" : "bg-primary/10 text-primary")}>
                                  {s.done ? <Check className="h-3.5 w-3.5" /> : i + 1}
                                </span>
                                <ChevronRight className="h-4 w-4 text-muted-foreground transition-transform group-hover:translate-x-0.5" />
                              </div>
                              <div className="mt-2 flex items-center gap-1.5 text-sm font-medium text-foreground">
                                <s.icon className="h-3.5 w-3.5 text-muted-foreground" />{s.title}
                              </div>
                              <div className="mt-0.5 text-xs text-muted-foreground">{s.desc}</div>
                            </button>
                          ))}
                        </div>
                      </CardContent>
                    </Card>
                  )}
                  <Card>
                    <CardHeader><CardTitle className="text-base">快捷操作</CardTitle></CardHeader>
                    <CardContent>
                      <div className="grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
                        {quickActions.map((a) => (
                          <button key={a.label} type="button" onClick={() => navigate(a.path)}
                            className="group flex items-center gap-3 rounded-xl border p-3 text-left transition-colors hover:border-primary/40 hover:bg-accent/40">
                            <span className="inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-primary/10 text-primary"><a.icon className="h-4 w-4" /></span>
                            <span className="min-w-0 flex-1">
                              <span className="block truncate text-sm font-medium text-foreground">{a.label}</span>
                              <span className="block truncate text-xs text-muted-foreground">{a.desc}</span>
                            </span>
                            <ChevronRight className="h-4 w-4 shrink-0 text-muted-foreground transition-transform group-hover:translate-x-0.5" />
                          </button>
                        ))}
                      </div>
                    </CardContent>
                  </Card>
                  <div className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-5">
                    <QuotaCell icon={Gauge} label="并发" limit={quota?.concurrency.limit ?? null} used={quota?.concurrency.used ?? 0} hint={quota?.concurrency.source} />
                    <QuotaCell icon={Zap} label="RPM · 次/分" limit={quota?.rpm.limit ?? null} used={quota?.rpm.used ?? 0} hint={quota?.rpm.source} />
                    <QuotaCell icon={Timer} label="TPM · tokens/分" limit={quota?.tpm.limit ?? null} used={quota?.tpm.used ?? 0} hint={quota?.tpm.source} />
                    <QuotaCell icon={CalendarDays} label="日预算" limit={quota?.budget.daily.limit ?? null} used={quota?.budget.daily.used ?? 0} fmt={compactTokens} hint={quota?.budget.daily.source} />
                    <QuotaCell icon={KeySquare} label="月预算" limit={quota?.budget.monthly.limit ?? null} used={quota?.budget.monthly.used ?? 0} fmt={compactTokens} hint={quota?.budget.monthly.source} />
                  </div>
                  {/* 概览只留入口:完整套餐与订单在独立充值页,避免两处维护同一套卡片 */}
                  <Card>
                    <CardContent className="flex flex-wrap items-center justify-between gap-3 py-4">
                      <div className="min-w-0">
                        <div className="text-sm font-medium">需要更多额度?</div>
                        <p className="mt-0.5 text-xs text-muted-foreground">查看可购买套餐,或在「我的订单」里核对支付状态。</p>
                      </div>
                      <Button size="sm" onClick={() => navigate("/recharge")}>
                        <ShoppingCart className="h-4 w-4" />去充值
                      </Button>
                    </CardContent>
                  </Card>
                  <Card>
                    <CardHeader>
                      <div className="flex items-center justify-between gap-3">
                        <CardTitle className="text-base">用量趋势</CardTitle>
                        <div className="flex gap-1">
                          {[7, 30, 90].map((d) => (
                            <button key={d} onClick={() => setSeriesDays(d)}
                              className={cn("rounded-md px-2 py-0.5 text-xs transition-colors",
                                d === seriesDays ? "bg-primary text-primary-foreground" : "bg-muted text-muted-foreground hover:text-foreground")}>
                              {d}天
                            </button>
                          ))}
                        </div>
                      </div>
                    </CardHeader>
                    <CardContent>
                      {series.length === 0 ? <p className="text-sm text-muted-foreground">暂无数据</p> : (
                        <>
                          {/* 区间汇总:输入/输出/调用/费用一目了然。 */}
                          <div className="mb-3 grid grid-cols-2 gap-3 md:grid-cols-4">
                            {[
                              { label: "总输入", value: `${compactTokens(sumIn)} tokens` },
                              { label: "总输出", value: `${compactTokens(sumOut)} tokens` },
                              { label: "总调用", value: `${sumCalls.toLocaleString()} 次` },
                              { label: "总费用", value: fmtCost(series.reduce((a, p) => a + (p.cost_usd ?? 0), 0)) },
                            ].map((s) => (
                              <div key={s.label} className="rounded-lg border bg-muted/30 px-3 py-2">
                                <div className="text-xs text-muted-foreground">{s.label}</div>
                                <div className="mono mt-0.5 text-[0.95rem] font-semibold text-foreground">{s.value}</div>
                              </div>
                            ))}
                          </div>
                          <UsageCharts points={series} />
                          <div className="mt-1 flex justify-between text-xs text-muted-foreground">
                            <span>{fmtDay(series[0].ts)}</span>
                            <span>峰值 {Math.max(0, ...series.map((d) => d.tokens)).toLocaleString()} tokens / 天</span>
                            <span>{fmtDay(series[series.length - 1].ts)}</span>
                          </div>
                        </>
                      )}
                    </CardContent>
                  </Card>
                </div>
              ) : effectiveSection === "rewards" ? (
                <RewardsView />
              ) : (
                <Card>
                  <CardHeader>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <CardTitle className="text-base">对话日志({usageTotal})</CardTitle>
                      <Button variant="outline" size="sm" className="h-8 gap-1.5 text-xs" disabled={usageExporting} onClick={exportUsageCsv}>
                        {usageExporting ? <RefreshCw className="h-3.5 w-3.5 animate-spin" /> : <Receipt className="h-3.5 w-3.5" />}导出 CSV
                      </Button>
                    </div>
                  </CardHeader>
                  <CardContent>
                    <div className="mb-3 flex flex-wrap items-center gap-2">
                      <select value={usageModel} onChange={(e) => { setUsageModel(e.target.value); setUsagePage(1); }} aria-label="按模型筛选"
                        className="h-8 rounded-lg border border-input bg-card px-2 text-xs">
                        <option value="">全部模型</option>
                        {models.map((m) => <option key={m.name} value={m.name}>{m.name}</option>)}
                      </select>
                      <select value={usageDays ?? ""} onChange={(e) => { setUsageDays(e.target.value ? Number(e.target.value) : null); setUsagePage(1); }} aria-label="按时间范围筛选"
                        className="h-8 rounded-lg border border-input bg-card px-2 text-xs">
                        <option value="">全部时间</option>
                        <option value="1">最近 24 小时</option>
                        <option value="7">最近 7 天</option>
                        <option value="30">最近 30 天</option>
                      </select>
                      <select value={usageStatus} onChange={(e) => { setUsageStatus(e.target.value as "all" | "ok" | "fail"); setUsagePage(1); }} aria-label="按状态筛选"
                        className="h-8 rounded-lg border border-input bg-card px-2 text-xs">
                        <option value="all">全部状态</option>
                        <option value="ok">仅成功</option>
                        <option value="fail">仅失败</option>
                      </select>
                      {(usageModel || usageDays || usageStatus !== "all") && (
                        <Button variant="ghost" size="sm" className="h-8 text-xs text-muted-foreground"
                          onClick={() => { setUsageModel(""); setUsageDays(null); setUsageStatus("all"); setUsagePage(1); }}>重置筛选</Button>
                      )}
                      {usageExportErr && <span className="text-xs text-destructive">{usageExportErr}</span>}
                    </div>
                    {usageSummary && usageSummary.requests > 0 && (
                      <div className="mb-3 grid grid-cols-2 gap-2 md:grid-cols-5">
                        {[
                          { label: "请求数", value: usageSummary.requests.toLocaleString() },
                          { label: "输入 tokens", value: usageSummary.input_tokens.toLocaleString() },
                          { label: "输出 tokens", value: usageSummary.output_tokens.toLocaleString() },
                          { label: "计费 tokens", value: usageSummary.charged_tokens.toLocaleString() },
                          { label: "费用合计", value: fmtCost(usageSummary.cost_usd) },
                        ].map((s) => (
                          <div key={s.label} className="rounded-lg border bg-muted/30 px-3 py-2">
                            <div className="text-[0.7rem] text-muted-foreground">{s.label}</div>
                            <div className="mono mt-0.5 text-xs font-semibold text-foreground">{s.value}</div>
                          </div>
                        ))}
                      </div>
                    )}
                    {usageErr ? (
                      <div className="rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2.5 text-sm text-destructive">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span>加载调用日志失败：{usageErr}</span>
                          <Button variant="outline" size="sm" className="h-7 gap-1 text-xs" onClick={loadUsage}><RefreshCw className="h-3 w-3" />重试</Button>
                        </div>
                      </div>
                    ) : usage.length === 0 ? <p className="text-sm text-muted-foreground">{usageModel || usageDays || usageStatus !== "all" ? "暂无符合筛选条件的调用记录" : "暂无调用记录"}</p> : (
                      <Table>
                        <TableHeader>
                          <TableRow>
                            <TableHead>时间</TableHead><TableHead>模型</TableHead>
                            <TableHead className="text-right">输入 (tokens)</TableHead>
                            <TableHead className="text-right">输出 (tokens)</TableHead>
                            <TableHead className="text-right">计费 (tokens)</TableHead>
                            <TableHead className="text-right" title="最终生效计费倍率 = 模型倍率 × 时段倍率 × 用户倍率">倍率</TableHead>
                            <TableHead className="text-right">耗时</TableHead>
                            <TableHead className="text-right">费用</TableHead>
                            <TableHead>缓存 / 状态</TableHead>
                          </TableRow>
                        </TableHeader>
                        <TableBody>
                          {usage.map((r, i) => {
                            // created_at 存储约定为 "@unix秒";兼容纯数字与 ISO 字符串。
                            const raw = String(r.created_at ?? "").replace(/^@/, "");
                            const tsMs = /^\d+$/.test(raw) ? Number(raw) * 1000 : NaN;
                            const d = isFinite(tsMs) ? new Date(tsMs) : (r.created_at ? new Date(r.created_at) : null);
                            const time = d && !isNaN(d.getTime())
                              ? `${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")} ${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}:${String(d.getSeconds()).padStart(2, "0")}`
                              : "—";
                            const ms = r.latency_ms;
                            const latency = ms != null ? (ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(2)} s`) : "—";
                            const cost = fmtCost(r.cost_usd);
                            const bm = r.bill_multiplier;
                            const mult = bm != null ? `×${Number.isInteger(bm) ? bm : bm.toFixed(2)}` : "—";
                            const ok = r.status != null && r.status >= 200 && r.status < 400;
                            return (
                              <TableRow key={i}>
                                <TableCell className="mono whitespace-nowrap text-xs text-muted-foreground" title={r.created_at}>{time}</TableCell>
                                <TableCell>
                                  <div className="mono text-xs">{r.model || "—"}</div>
                                  {r.provider && <div className="text-xs text-muted-foreground">{r.provider}</div>}
                                </TableCell>
                                <TableCell className="mono text-right tabular-nums">{(r.input_tokens ?? 0).toLocaleString()}</TableCell>
                                <TableCell className="mono text-right tabular-nums">{(r.output_tokens ?? 0).toLocaleString()}</TableCell>
                                <TableCell className="mono text-right tabular-nums">{(r.charged_tokens ?? 0).toLocaleString()}</TableCell>
                                <TableCell className="mono text-right tabular-nums" title="模型倍率 × 时段倍率 × 用户倍率的最终值">{mult}</TableCell>
                                <TableCell className="mono text-right tabular-nums">{latency}</TableCell>
                                <TableCell className="mono text-right tabular-nums">{cost}</TableCell>
                                <TableCell>
                                  <div className="flex items-center gap-1.5">
                                    {r.kind === "cache" && <Badge variant="success" title="精确命中缓存,按折扣率计费">精确</Badge>}
                                    {r.kind === "semantic" && <Badge variant="default" title="语义相似命中缓存,按折扣率计费">语义</Badge>}
                                    {r.status != null && (ok
                                      ? <Badge variant="muted">{r.status}</Badge>
                                      : <Badge variant="default" className="border-destructive/30 bg-destructive/15 text-destructive">{r.status || "失败"}</Badge>)}
                                  </div>
                                </TableCell>
                              </TableRow>
                            );
                          })}
                        </TableBody>
                      </Table>
                    )}
                    <PaginationBar page={usagePage} pageSize={usagePageSize} total={usageTotal} onPageChange={setUsagePage} onPageSizeChange={(s) => { setUsagePage(1); setUsagePageSize(s); }} />
                  </CardContent>
                </Card>
              )}
            </div>
          </div>
        )}
      </main>

      <Dialog open={!!reveal} onOpenChange={(o) => !o && setReveal(null)}>
        {reveal && <RevealContent kind={reveal.kind} apiKey={reveal.key} pendingApproval={reveal.pending_approval} />}
      </Dialog>

      <PasswordDialog open={pwOpen} onClose={() => setPwOpen(false)} />
    </div>
  );
}

/**
 * 思考过程独立成块:与回答分开呈现(不塞进回答气泡内),Claude Code 式折叠面板。
 * 流式思考阶段默认展开;首段正文到达后自动收起,用户可随时手动展开回看。
 */
function ThinkingBlock({ text, streaming }: { text: string; streaming: boolean }) {
  const [open, setOpen] = useState(streaming);
  const prevStreaming = useRef(streaming);
  useEffect(() => {
    if (prevStreaming.current && !streaming) setOpen(false);
    prevStreaming.current = streaming;
  }, [streaming]);
  return (
    // 收起态只是一行元信息(▸ 思考过程 · 已完成),展开时才落下左侧竖线把思考正文收进「注释区」,
    // 这样既不会与浅灰页面底融为一体,也不会出现一小截断开的边线。
    <div className={cn("min-w-0", open && "border-l-2 border-border pl-3")}>
      <button type="button" onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        className={cn("flex w-full items-center gap-1.5 py-1 text-left", !open && "rounded-md")}>
        <ChevronRight className={cn("h-3.5 w-3.5 shrink-0 text-muted-foreground transition-transform duration-150", open && "rotate-90")} />
        <span className="text-[0.8rem] font-medium text-muted-foreground">思考过程</span>
        <span className="text-[0.75rem] text-muted-foreground/70">· {streaming ? "进行中" : "已完成"}</span>
        {!open && <span className="text-[0.75rem] text-muted-foreground/60">· 点击展开</span>}
      </button>
      {open && (
        <div className="whitespace-pre-wrap pl-5 pr-1 text-[0.82rem] leading-[1.75] text-muted-foreground">
          {text}
          {streaming && <span className="ml-0.5 inline-block h-3 w-[3px] animate-pulse rounded-sm bg-muted-foreground/50 align-middle" />}
        </div>
      )}
    </div>
  );
}

function ChatView({ models, onSent }: { models: string[]; onSent: () => void }) {
  const [model, setModel] = useState("");
  // 会话持久化到 sessionStorage:门户内切页(组件卸载)或刷新后回到对话仍保留上下文。
  const [msgs, setMsgs] = useState<ChatMsg[]>(() => {
    try { const raw = sessionStorage.getItem("relay_portal_chat"); return raw ? JSON.parse(raw) : []; } catch { return []; }
  });
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const abortRef = useRef<AbortController | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  // 是否吸底:用户滚到接近底部时为 true,往上滚则停止自动吸底,滚回底部恢复。
  const stick = useRef(true);

  const onScroll = () => {
    const el = scrollRef.current;
    if (el) stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  };

  useEffect(() => { if (!model && models.length) setModel(models[0]); }, [models]);
  useEffect(() => { if (stick.current) scrollRef.current?.scrollTo(0, scrollRef.current.scrollHeight); }, [msgs]);
  useEffect(() => {
    try { sessionStorage.setItem("relay_portal_chat", JSON.stringify(msgs)); } catch { /* 配额/隐私模式错误可忽略 */ }
  }, [msgs]);
  // 卸载时中断进行中的流式请求,避免组件已卸载仍在回调更新状态。
  useEffect(() => () => { abortRef.current?.abort(); }, []);

  const clearChat = () => { setMsgs([]); try { sessionStorage.removeItem("relay_portal_chat"); } catch { /* 忽略 */ } };

  const send = async () => {
    const text = input.trim();
    if (!text || busy || !model) return;
    stick.current = true; // 发送时强制回到底部
    const next = [...msgs, { role: "user", content: text }];
    setMsgs([...next, { role: "assistant", content: "" }]);
    setInput(""); setBusy(true);
    const ac = new AbortController();
    abortRef.current = ac;
    // 超时保护:流式长时间无进展时中断,避免请求永久挂起。
    const timer = window.setTimeout(() => ac.abort(), 120_000);
    try {
      await chatStream(model, next, (d) => {
        setMsgs((cur) => {
          const copy = [...cur];
          const last = copy[copy.length - 1];
          copy[copy.length - 1] = {
            role: "assistant",
            content: last.content + (d.content || ""),
            reasoning: (last.reasoning || "") + (d.reasoning || ""),
          };
          return copy;
        });
      }, ac.signal);
    } catch (e: any) {
      const aborted = ac.signal.aborted;
      setMsgs((cur) => {
        const copy = [...cur];
        const last = copy[copy.length - 1];
        // 主动停止/超时:保留已生成内容并标注;其它错误:展示原因。
        copy[copy.length - 1] = aborted
          ? { ...last, content: (last.content || "") + (last.content ? "\n\n" : "") + "⏹ 已停止生成" }
          : { role: "assistant", content: "⚠️ " + e.message };
        return copy;
      });
    } finally { window.clearTimeout(timer); abortRef.current = null; setBusy(false); onSent(); }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-2 border-b px-4 py-2 md:px-6">
        <span className="text-xs text-muted-foreground">模型</span>
        <select value={model} onChange={(e) => setModel(e.target.value)}
          disabled={models.length === 0}
          className="h-8 rounded-lg border border-input bg-card px-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring disabled:opacity-60">
          {models.length === 0
            ? <option value="">暂无可用对话模型</option>
            : models.map((m) => <option key={m} value={m}>{m}</option>)}
        </select>
        {models.length === 0 && (
          <span className="text-xs text-muted-foreground">当前模型组仅包含网关暂不支持转发的模型(语音/搜索/向量)</span>
        )}
        {msgs.length > 0 && (
          <Button variant="ghost" size="sm" className="ml-auto gap-1.5 text-muted-foreground" onClick={clearChat} disabled={busy}>
            <Trash2 className="h-3.5 w-3.5" />清空对话
          </Button>
        )}
      </div>

      <div ref={scrollRef} onScroll={onScroll} className="min-h-0 flex-1 overflow-auto">
        <div className="mx-auto max-w-3xl space-y-5 p-4 md:p-6">
          {msgs.length === 0 ? (
            <div className="pt-14 text-center text-sm text-muted-foreground">
              <MessageSquare className="mx-auto mb-3 h-8 w-8 opacity-40" />
              <div>开始和模型对话吧 — 对话经网关真实计费,按 tokens 记入「对话日志」。</div>
              <div className="mx-auto mt-5 grid max-w-lg grid-cols-2 gap-2 text-left">
                {[
                  { icon: Gauge, title: "分析数据", desc: "让模型帮你找规律、给结论", prompt: "请帮我分析以下数据，并给出关键结论：\n" },
                  { icon: BookOpen, title: "总结文本", desc: "提炼要点、压缩成摘要", prompt: "请总结以下内容的核心要点：\n" },
                  { icon: Code2, title: "写代码", desc: "生成脚本、函数或排查问题", prompt: "请帮我写一段代码，实现以下需求：\n" },
                  { icon: Lightbulb, title: "获取建议", desc: "针对一个问题头脑风暴", prompt: "请就以下主题给我 3 条可执行的建议：\n" },
                ].map((s) => (
                  <button key={s.title} type="button" onClick={() => setInput(s.prompt)}
                    className="group flex items-start gap-2.5 rounded-xl border bg-card p-3 text-left transition-colors hover:border-primary/40 hover:bg-accent/40">
                    <s.icon className="mt-0.5 h-4 w-4 shrink-0 text-primary" />
                    <span className="min-w-0">
                      <span className="block text-xs font-medium text-foreground">{s.title}</span>
                      <span className="mt-0.5 block text-[0.7rem] leading-4 text-muted-foreground">{s.desc}</span>
                    </span>
                  </button>
                ))}
              </div>
              <div className="mt-2 text-[0.7rem] text-muted-foreground">点击后填入输入框，可修改后再发送；发送会按 tokens 真实计费。</div>
            </div>
          ) : msgs.map((m, i) => (
            <div key={i} className={cn("flex", m.role === "user" ? "justify-end" : "justify-start")}>
              {m.role === "user" ? (
                <div className="max-w-[85%] whitespace-pre-wrap rounded-2xl bg-primary px-4 py-2.5 text-sm leading-relaxed text-primary-foreground">
                  {m.content}
                </div>
              ) : (
                // 助手消息:思考过程与回答各自成块,上下分列,不混在同一容器里。
                <div className="flex w-full max-w-[85%] flex-col gap-2">
                  {m.reasoning && (
                    <ThinkingBlock text={m.reasoning} streaming={busy && i === msgs.length - 1 && !m.content} />
                  )}
                  {(m.content || !m.reasoning) && (
                    <div className="rounded-2xl border border-border bg-card px-4 py-3 text-sm leading-relaxed shadow-card">
                      <div className="whitespace-pre-wrap">
                        {m.content || <span className="opacity-50">…</span>}
                      </div>
                    </div>
                  )}
                </div>
              )}
            </div>
          ))}
        </div>
      </div>

      <div className="shrink-0 border-t bg-card/50 p-3 md:p-4">
        <div className="mx-auto flex max-w-3xl items-end gap-2">
          <textarea
            value={input} onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(); } }}
            rows={1} placeholder="输入消息,Enter 发送,Shift+Enter 换行"
            className="max-h-40 min-h-[40px] flex-1 resize-none rounded-xl border border-input bg-card px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring" />
          {busy ? (
            <Button size="icon" variant="outline" className="h-10 w-10 shrink-0" onClick={() => abortRef.current?.abort()} title="停止生成">
              <Square className="h-4 w-4" />
            </Button>
          ) : (
            <Button size="icon" className="h-10 w-10 shrink-0" disabled={!input.trim()} onClick={send}>
              <SendHorizontal className="h-4 w-4" />
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}

const STATUS_META: Record<number, { label: string; cls: string; icon: any }> = {
  0: { label: "审核中", cls: "text-amber-600", icon: Clock },
  1: { label: "已通过", cls: "text-emerald-600", icon: CheckCircle2 },
  2: { label: "已驳回", cls: "text-destructive", icon: XCircle },
};

const EVIDENCE_ICON: Record<EvidenceType, any> = {
  screenshot: Star, link: Code2, text: Lightbulb, none: Gift,
};

/** 读取图片文件,等比缩放到最长边 maxDim 后导出为 JPEG data URL(压缩,减小上传体积)。 */
function fileToDataUrl(file: File, maxDim = 1280, quality = 0.82): Promise<string> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    const url = URL.createObjectURL(file);
    img.onload = () => {
      URL.revokeObjectURL(url);
      const scale = Math.min(1, maxDim / Math.max(img.width, img.height));
      const w = Math.round(img.width * scale), h = Math.round(img.height * scale);
      const canvas = document.createElement("canvas");
      canvas.width = w; canvas.height = h;
      const ctx = canvas.getContext("2d");
      if (!ctx) { reject(new Error("无法处理图片")); return; }
      ctx.drawImage(img, 0, 0, w, h);
      resolve(canvas.toDataURL("image/jpeg", quality));
    };
    img.onerror = () => { URL.revokeObjectURL(url); reject(new Error("图片读取失败")); };
    img.src = url;
  });
}

function RewardsView() {
  const [info, setInfo] = useState<RewardInfo | null>(null);
  const [busy, setBusy] = useState<number | null>(null);
  const [err, setErr] = useState("");
  const [done, setDone] = useState("");

  const load = async () => {
    try { setInfo(await api.rewards()); } catch (e: any) { setErr(e.message); }
  };
  useEffect(() => { load(); }, []);

  const claimOf = (taskId: number) => info?.claims.find((c) => c.task_id === taskId);

  const submit = async (taskId: number, evidence?: string) => {
    setBusy(taskId); setErr(""); setDone("");
    try {
      await api.claimReward(taskId, evidence);
      setDone("申领已提交,等待后台人工审核");
      await load();
    } catch (e: any) { setErr(e.message); } finally { setBusy(null); }
  };

  if (!info) return <p className="text-sm text-muted-foreground">{err || "加载中…"}</p>;

  const fmt = (n?: number) => (n ?? 0).toLocaleString();

  return (
    <div className="space-y-5">
      <Card>
        <CardContent className="pt-5">
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <Gift className="h-4 w-4" /> 参与开源活动,领取 token 奖励
          </div>
          <p className="mt-2 text-xs text-muted-foreground">
            完成下列任务后提交申领,后台人工审核通过后 token 自动入账到你的余额。每项奖励每个账号仅可领取一次;被驳回可重新提交。
          </p>
        </CardContent>
      </Card>

      {info.tasks.length === 0 ? (
        <Card><CardContent className="pt-5"><p className="text-sm text-muted-foreground">暂无进行中的奖励活动。</p></CardContent></Card>
      ) : (
        <div className="grid gap-5 md:grid-cols-2">
          {info.tasks.map((t) => (
            <RewardTaskCard key={t.id} task={t} claim={claimOf(t.id)} busy={busy === t.id} onSubmit={(ev) => submit(t.id, ev)} />
          ))}
        </div>
      )}

      {done && <p className="text-sm text-emerald-600">{done}</p>}
      {err && <p className="text-sm text-destructive">{err}</p>}

      <Card>
        <CardHeader><CardTitle className="text-base">我的申领记录</CardTitle></CardHeader>
        <CardContent>
          {info.claims.length === 0 ? (
            <p className="text-sm text-muted-foreground">还没有申领记录</p>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>奖励</TableHead><TableHead>额度</TableHead>
                  <TableHead>状态</TableHead><TableHead>备注</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {info.claims.map((c) => {
                  const m = STATUS_META[c.status] ?? STATUS_META[0];
                  const pending = c.reward_tokens === 0 && c.status !== 1;
                  return (
                    <TableRow key={c.id}>
                      <TableCell>{c.title ?? "已下线任务"}</TableCell>
                      <TableCell className="mono">
                        {pending
                          ? <span className="text-muted-foreground">待评定</span>
                          : <>{c.status === 1 ? "+" : ""}{fmt(c.reward_tokens)}</>}
                      </TableCell>
                      <TableCell>
                        <span className={cn("inline-flex items-center gap-1 text-xs font-medium", m.cls)}>
                          <m.icon className="h-3.5 w-3.5" />{m.label}
                        </span>
                      </TableCell>
                      <TableCell className="text-xs text-muted-foreground">{c.review_note || "—"}</TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>
    </div>
  );
}

/** 单个奖励任务卡片:按 evidence_type 渲染对应的证明输入。 */
function RewardTaskCard({ task, claim, busy, onSubmit }: {
  task: RewardTask; claim?: RewardClaim; busy: boolean; onSubmit: (evidence?: string) => void;
}) {
  const [val, setVal] = useState("");   // link / text 输入
  const [shot, setShot] = useState(""); // 截图(压缩后的 data URL)
  const [err, setErr] = useState("");
  // 仅待审(0)/ 已通过(1)锁定;已驳回(2)可重新申领。
  const blocked = !!claim && claim.status !== 2;
  const m = claim ? (STATUS_META[claim.status] ?? STATUS_META[0]) : null;
  const fmt = (n: number) => n.toLocaleString();
  const et = task.evidence_type;

  const pickShot = async (file?: File) => {
    if (!file) return;
    setErr("");
    if (!file.type.startsWith("image/")) { setErr("请选择图片文件"); return; }
    try { setShot(await fileToDataUrl(file)); } catch (e: any) { setErr(e.message); }
  };

  const ready =
    et === "screenshot" ? !!shot :
    et === "link" ? !!val.trim() :
    et === "text" ? val.trim().length >= 10 :
    true; // none

  const evidence = et === "screenshot" ? shot : et === "none" ? undefined : val.trim();
  const doSubmit = () => { onSubmit(evidence); setVal(""); setShot(""); };

  const tokensLabel = task.variable
    ? <span>{fmt(task.reward_min)} ~ {fmt(task.reward_max)} <span className="text-sm font-normal text-muted-foreground">tokens · 由管理员评定</span></span>
    : <>+{fmt(task.reward_tokens)} <span className="text-sm font-normal text-muted-foreground">tokens</span></>;

  const Icon = EVIDENCE_ICON[et] ?? Gift;
  const btnLabel = busy ? "提交中…" : blocked ? "已申领"
    : task.variable
      ? `${claim?.status === 2 ? "重新" : ""}提交申领`
      : `${claim?.status === 2 ? "重新" : ""}申领 ${fmt(task.reward_tokens)} tokens`;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center justify-between gap-2 text-base">
          <span className="flex items-center gap-2"><Icon className="h-4 w-4 text-amber-500" />{task.title}</span>
          {m && <span className={cn("inline-flex items-center gap-1 text-xs font-medium", m.cls)}>
            <m.icon className="h-3.5 w-3.5" />{m.label}
          </span>}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-3">
        <div className="text-2xl font-bold tracking-tight text-primary">{tokensLabel}</div>
        {task.description && <p className="text-xs text-muted-foreground">{task.description}</p>}

        <div className="space-y-2">
          {task.link_url && (
            <a href={task.link_url} target="_blank" rel="noreferrer"
              className="flex w-full items-center justify-center gap-2 rounded-lg border bg-muted/40 px-3 py-2 text-sm hover:bg-accent">
              <ExternalLink className="h-3.5 w-3.5 opacity-60" /> 打开链接
            </a>
          )}

          {!blocked && et === "screenshot" && (
            shot ? (
              <div className="relative">
                <img src={shot} alt="截图" className="max-h-40 w-full rounded-lg border object-contain bg-muted/40" />
                <button onClick={() => setShot("")} title="移除"
                  className="absolute right-1.5 top-1.5 rounded-full bg-background/90 p-1 text-muted-foreground shadow hover:text-destructive">
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            ) : (
              <label className="flex w-full cursor-pointer items-center justify-center gap-2 rounded-lg border border-dashed px-3 py-2 text-sm text-muted-foreground hover:bg-accent">
                <ImagePlus className="h-4 w-4" /> 上传截图
                <input type="file" accept="image/*" className="hidden"
                  onChange={(e) => { pickShot(e.target.files?.[0]); e.target.value = ""; }} />
              </label>
            )
          )}

          {et === "link" && (
            <Input placeholder="填写链接,如 https://…" value={val} onChange={(e) => setVal(e.target.value)} disabled={blocked} />
          )}

          {et === "text" && (
            <>
              <textarea
                value={val} onChange={(e) => setVal(e.target.value)} disabled={blocked}
                rows={4} maxLength={5000} placeholder="请输入内容(10–5000 字)…"
                className="w-full resize-y rounded-lg border border-input bg-card px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-ring disabled:opacity-60" />
              <div className="text-right text-xs text-muted-foreground">{val.trim().length} / 5000</div>
            </>
          )}

          <Button className="w-full" disabled={blocked || !ready || busy} onClick={doSubmit}>{btnLabel}</Button>
        </div>

        {err && <p className="text-xs text-destructive">{err}</p>}
        {claim?.status === 2 && claim.review_note && <p className="text-xs text-destructive">驳回原因:{claim.review_note}</p>}
      </CardContent>
    </Card>
  );
}

/** API 接入卡:一把 Key 通吃 OpenAI / Anthropic 协议,仅端点与请求方式不同。 */
function InterfaceCard({ baseUrl, keys, onReveal, onChanged }: {
  baseUrl: string; keys: KeyInfo[];
  onReveal: (r: { kind: string; key: string; pending_approval?: boolean }) => void; onChanged: () => void;
}) {
  // 一把 Key 即可调用全部协议端点(Key 不绑定接口类型);已有 Key 时优先展示,避免重复创建。
  const active = keys.find((k) => !k.revoked && k.interface_kind === "openai")
    ?? keys.find((k) => !k.revoked);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [confirmOpen, setConfirmOpen] = useState(false);
  const create = async () => {
    setBusy(true); setErr("");
    try { const r = await api.createKey("openai"); onReveal({ kind: "openai", key: r.key, pending_approval: r.pending_approval }); onChanged(); }
    catch (e: any) { setErr(e.message); } finally { setBusy(false); }
  };
  const doRotate = async () => {
    setBusy(true); setErr("");
    try { const r = await api.rotateKey(active?.interface_kind || "openai"); setConfirmOpen(false); onReveal({ kind: active?.interface_kind || "openai", key: r.key, pending_approval: r.pending_approval }); onChanged(); }
    catch (e: any) { setErr(e.message); } finally { setBusy(false); }
  };
  const endpoints: [string, string][] = [
    ["/v1/chat/completions", "OpenAI 对话补全(流式/非流式)"],
    ["/v1/responses", "OpenAI Responses"],
    ["/v1/messages", "Anthropic 对话(流式/非流式)"],
    ["/v1/embeddings", "向量 Embeddings"],
    ["/v1/models", "模型列表"],
  ];
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <KeyRound className="h-4 w-4 text-muted-foreground" /> API 接入(OpenAI / Anthropic 兼容)
          {active
            ? (active.pending_approval
              ? <Badge variant="muted" className="border-amber-500/30 bg-amber-500/10 text-amber-600">待审批</Badge>
              : <Badge variant="success">已启用</Badge>)
            : <Badge variant="muted">未创建</Badge>}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-3">
        <div>
          <div className="mb-1 text-xs text-muted-foreground">Base URL</div>
          <div className="flex items-center gap-2">
            <div className="mono flex-1 rounded-lg border bg-muted/50 px-3 py-2 text-xs break-all">{baseUrl}</div>
            <CopyButton value={baseUrl} label="复制 Base URL" />
          </div>
        </div>
        <div>
          <div className="mb-1 text-xs text-muted-foreground">可用端点(同一把 Key 通用,仅端点不同)</div>
          <div className="space-y-1">
            {endpoints.map(([p, d]) => (
              <div key={p} className="flex items-center justify-between gap-2 rounded-md bg-muted/40 px-2 py-1 text-xs">
                <span className="mono">{p}</span>
                <span className="text-muted-foreground">{d}</span>
              </div>
            ))}
          </div>
          <p className="mt-1 text-xs text-muted-foreground">完整请求示例见「API 文档」。</p>
        </div>
        <div>
          <div className="mb-1 text-xs text-muted-foreground">API Key</div>
          {active?.key_plain ? (
            <div className="flex items-center gap-2">
              <div className="mono flex-1 rounded-lg border bg-muted/50 px-3 py-2 text-xs break-all" title="仅保留前缀与后缀,完整 Key 点右侧复制">
                {maskKey(active.key_plain)}
              </div>
              <CopyButton value={active.key_plain} label="复制 API Key" />
            </div>
          ) : (
            <div className="mono rounded-lg border bg-muted/50 px-3 py-2 text-xs break-all">{active ? active.key_prefix : "—"}</div>
          )}
          {active?.pending_approval && (
            <p className="text-xs text-amber-600">该 Key 正在等待管理员批准,批准后才能调用接口</p>
          )}
          <p className="mt-1 text-xs text-muted-foreground">
            {active?.key_plain
              ? "Key 以掩码显示、加密存储且仅你可见,点右侧按钮随时复制;泄露请「刷新 Key」重新生成(旧 Key 立即失效)。"
              : "旧版本创建的 Key 无法直接复制。点击下方「刷新 Key」重新生成一把:新 Key 可随时复制,旧 Key 立即失效。"}
          </p>
        </div>
        {active
          ? <Button variant="outline" disabled={busy} onClick={() => setConfirmOpen(true)}><RefreshCw className="h-4 w-4" />刷新 Key</Button>
          : <Button disabled={busy} onClick={create}><Plus className="h-4 w-4" />创建 Key</Button>}
        {err && <p className="text-sm text-destructive">{err}</p>}
      </CardContent>

      <Dialog open={confirmOpen} onOpenChange={(o) => !busy && setConfirmOpen(o)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>刷新 API Key?</DialogTitle>
            <DialogDescription className="text-destructive">
              ⚠️ 刷新会立即吊销当前 Key,正在使用旧 Key 的应用将中断。此操作不可撤销。
            </DialogDescription>
          </DialogHeader>
          {err && <p className="text-sm text-destructive">{err}</p>}
          <div className="flex justify-end gap-2">
            <Button variant="outline" disabled={busy} onClick={() => setConfirmOpen(false)}>取消</Button>
            <Button variant="destructive" disabled={busy} onClick={doRotate}>
              <RefreshCw className="h-4 w-4" />确认刷新
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </Card>
  );
}

function RevealContent({ kind, apiKey, pendingApproval }: { kind: string; apiKey: string; pendingApproval?: boolean }) {
  const [state, setState] = useState<"idle" | "ok" | "sel">("idle");
  const keyRef = useRef<HTMLDivElement>(null);
  const copy = async () => {
    if (await copyText(apiKey)) {
      setState("ok");
      window.setTimeout(() => setState("idle"), 2500);
      return;
    }
    // 复制命令失败(HTTP 环境被浏览器策略拦截):自动全选 Key 文本,用户 Ctrl+C 手动完成。
    if (keyRef.current) {
      const sel = window.getSelection();
      const range = document.createRange();
      range.selectNodeContents(keyRef.current);
      sel?.removeAllRanges();
      sel?.addRange(range);
    }
    setState("sel");
  };
  return (
    <DialogContent>
      <DialogHeader>
        <DialogTitle>你的新 {kind === "openai" ? "OpenAI" : "Anthropic"} Key</DialogTitle>
        <DialogDescription>请立即复制保存,关闭后无法再查看完整 Key;丢失可「刷新 Key」重新生成。{pendingApproval ? "(该 Key 需管理员批准后生效)" : ""}</DialogDescription>
      </DialogHeader>
      <div ref={keyRef} className="mono select-all rounded-lg border bg-muted/50 px-3 py-3 text-sm break-all" title="点击可全选">{apiKey}</div>
      <Button onClick={copy} variant={state === "ok" ? "secondary" : "default"}>
        {state === "ok" && <><Check className="h-4 w-4" />已复制</>}
        {state === "sel" && <><Check className="h-4 w-4" />已全选,请按 Ctrl+C 复制</>}
        {state === "idle" && <><Copy className="h-4 w-4" />复制</>}
      </Button>
      {state === "sel" && <p className="text-xs text-muted-foreground">若复制无效,可长按或双击 Key 文本手动选中;关闭后可「刷新 Key」重新生成。</p>}
    </DialogContent>
  );
}
