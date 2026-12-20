# 项目进度台账

> 这份台账只记录**当前状态**与**验收证据**，不记流水账。
> 历史细节看 `git log`；逐轮的决策与踩坑记录在 `.workbuddy/memory/` 的日期日志里。
>
> **维护规则**：每次改动合入 `main` 后，更新下面「当前阶段」、把做完的条目移到「已完成」并补一行证据；
> 新增待办写进「待办」。条目状态只有三种：`待做` / `进行中` / `已完成`。

最近更新：2026-12-21

## 当前阶段

**v0.9.1 · 超级管理员统一登录修复**

支付链路已按一人付（碳基圈）契约完成「可开通但不启用」的预留；服务条款与隐私政策独立成页；
上游缺失 usage 时按字符估算计费。当前 `[payment].enabled = false`，无真实资金流。
v0.9.0 完成上线前加固；v0.9.1 修复同名门户 `admin` 账号导致的超级管理员登录回退：配置的超级管理员用户名是保留身份，密码错误直接认证失败，不再签发普通用户令牌。

## 已完成

| 领域 | 内容 | 证据 |
|---|---|---|
| 合规 | 服务条款 `/terms`、隐私政策 `/privacy` 独立页（公开、免登录、编译期嵌入二进制）；登录页弹层与门户侧栏均有入口 | `curl /terms /privacy /relay/terms` 均 200；`/admin/api/settings/terms` 未被前缀改写误伤；1280/390 视口无横向溢出；深色模式对比正常 |
| 计费 | 上游不回 usage 时按字符估算（CJK 1 token/字、其余 4 字符/token），仅在全缺失时补，日志标注 `estimated` | `fill_missing_usage` 等 5 条单测；覆盖 OpenAI chat 流式与 Anthropic 流式两条上游路径 |
| 支付 | 下单改为 **先落库后调渠道**（persist-first），渠道调用失败收成 `failed` 不回挂 `pending`；支付开关关闭时在落库前直接拒绝，避免污染订单表 | 支付关闭时下单返回 501 且不新增订单；启用后渠道调用失败仍保留 `failed` 终态供人工核对 |
| 支付 | 一人付接入自检 `GET /admin/api/payments/opcpay/readiness`（只读），对账 `capability_status` / 档位 / 价格 / 映射 | 未配置返回 200+待办；假 Key 返回 400 并透出渠道原文 401 |
| 支付 | 购买入口协议白名单（仅 `https:` / `alipays:`，禁内嵌账号信息） | 3 条单测（危险协议、账号信息、空入口） |
| 支付 | 上线开通清单 `docs/opcpay-go-live.md` | 含控制台建项目、档位映射、回调注册、自检、回滚与已知限制 |
| 后台体验 | 供应商 / 用户组 / 模型组 / 套餐的长表单底栏吸底 + 标题吸顶；列表手动刷新 | 1280×680 下滚动 68–123px，底栏位置不变、标题仍可见；1440/1280 桌面无回归 |
| 后台体验 | 模型组切组竞态（先发后至的响应被丢弃）、375px 横向裁切 | 刷新后路由行数不变；375px 下卡片右边缘完整、按钮全部可见 |
| 门户 | 独立充值页 `/portal/recharge`：余额 / 套餐余量 / 购买套餐 / 我的订单（含订单号，供支付未到账时核对）；概览改为「去充值」引导卡 | 导航项与标题正确；3 个套餐渲染；免费套餐提示「额度已直接发放」、付费套餐在未开通时提示「尚未开通」而非「下单失败」；订单空态正常；390 视口无横向溢出 |
| 门户 | 模型详情改为「概览 / 性能 / API」三 Tab；性能页展示 TPS、首字延迟、成功率、平均延迟、近 24 小时延迟趋势与可用率曲线，并给出样本数、有效延迟样本数与异常桶提示 | 新增 `GET /portal/api/model-performance`（聚合 `request_logs`，校验模型权限）；`model_performance_aggregates_first_token_and_tps` 单测；修复口径后实测新流式请求 `latency_ms=1066 / first_byte_ms=296 / output_tokens=73` → TPS 94.8 t/s，样本平均首字 399.5ms、成功率 100%，2 个图表正常渲染（`_analysis/release-verify.json`、`_analysis/ux/`） |
| 门户 | 概览新手三步引导（创建 Key → 获取额度 → 发送请求，可隐藏并本机记住）、快捷操作卡、顶栏常驻余额与「已用完」状态；对话空态 4 个入门提示词（点击只填入输入框，不自动发送） | 临时新用户实测「开始使用 1/3 已完成」与三步卡可见（验证后已删除该用户）；已有用户引导自动隐藏；Playwright 检查快捷操作/顶栏余额/提示词填充通过 |
| 门户 | 对话日志支持按模型 / 时间范围 / 状态筛选，返回筛选汇总（请求数、输入/输出/计费 tokens、费用）并支持导出 CSV（按当前筛选导出全部页，含 BOM） | `/portal/api/usage` 复用 `UsageQuery` 并返回 `summary`；实测模型筛选与 CSV 下载，表头 `时间,模型,供应商,输入tokens,...` 正常 |
| 权限 | 统一登录明确区分 `user` / `admin` 角色：普通用户只进入门户；管理员从后台切换门户时由服务端签名携带 `role=admin`，只有该门户会话显示「返回管理端」；普通登录同步清除同浏览器残留的管理员令牌 | 新增 2 条 JWT 边界单测：管理员门户令牌仍不能跨 `kind` 调用管理端 API，普通门户登录保持 `role=user`；`cargo test --locked` 318 项全过；Playwright 实测普通用户直访 `/admin/` 被送回 `/login`，管理员后台→门户→后台闭环通过，1440×900 / 1280×680 / 390×844 三视口无横向溢出 |
| 权限 | 超级管理员用户名成为统一登录保留身份：正确密码固定返回 `role=admin`；密码错误不再回退同名门户账号，避免 SSO 创建的门户 `admin` 把超级管理员登录变成普通用户会话 | 新增 `configured_admin_username_is_reserved_from_portal_fallback` 单测；QA 库实测同名门户 admin 密码走统一登录返回 401，超级管理员返回 admin，普通用户返回 user；`cargo test --locked` 332 项全过；v0.9.1 内置浏览器从干净会话走查 23 个场景（管理员/普通用户/错误密码/退出/同浏览器换号/SSO 往返/移动端/同名 QA 碰撞），报告见 `_analysis/auth-ui-walkthrough-2026-12-20/report.md` |
| 安全默认 | 公开注册默认关闭，开启前必须配置并测试 SMTP；手机号注册默认关闭；未配置 SMTP / 短信网关时正式模式拒绝发码，只有显式 `server.dev_mode=true` 才回显开发验证码。新安装不再自动赠送 1 亿默认套餐或 100 万主余额 | `portal/api/config` 返回 `registration_enabled=false`；匿名注册/发码均 400；登录页隐藏注册入口；`Defaults::default().signup_grant_tokens=0`；新库不播种默认套餐 |
| 额度安全 | 免费套餐每位用户仅可领取一次：购买上限为 0 也强制一次性，注册默认发放占用同一领取名额；数据库唯一 `claim_key` 阻止并发重复领取；门户已领取后按钮禁用并显示「已领取」 | 新增单测 `free_plan_claim_is_one_time_even_when_purchase_limit_is_zero`、`concurrent_free_claims_create_only_one_bucket`；接口实测首次 200、第二次 400「仅可领取一次」，库中仅 1 个额度桶 |
| 按量充值 | `[topup]` 后端按人民币金额换算主余额 tokens，支持快捷档位与任意自定义金额；默认最低 ¥5，¥10/20/50/100 分别赠送 2%/5%/8%/10%；余额不过期，调用按 tokens×倍率从主余额扣减 | `topup::tests` 5 条全过；实测报价 ¥5→5,000,000、¥10→10,200,000、¥20→21,000,000、¥12.34→12,586,800；Playwright 验证快捷档位、自定义金额、支付未开通提示及 1440/390 无横向溢出 |
| 计费 | 缺失 usage 的估算从部分流式路径补齐到全部数据面：OpenAI / Anthropic / Responses、直通 / 翻译、流式 / 非流式均按请求和实际输出字符估算，避免上游漏报 usage 时记 0 | 新增 OpenAI/Anthropic 非流式输出权重单测；`fill_missing_usage` 路径覆盖 8 个结算点；`cargo test --locked` 327 项全过 |
| 定价与套餐边界 | 未定价候选默认在调用前过滤，全部未定价则拒绝并提示配置单价；用户组显式绑定可购套餐后，门户列表、免费领取和下单均强制命中绑定集合，无法用已知 plan_id 越权 | `allow_unpriced_models` 安全默认 false；新增 `list_user_group_plan_ids` 并同时用于列表过滤与订单校验；配置安全单测通过 |
| 登录 | 可配置 GitHub OAuth App 快捷登录：未配置时入口隐藏；首次授权读取 GitHub 数字 ID 与 verified 邮箱，创建或绑定普通门户用户；已有绑定直接登录。管理员身份永不由 GitHub 授予；凭据可在后台「设置 → 通信与门户 → GitHub 快捷登录」页面化维护，保存即时热生效 | `github_oauth` URL/配置就绪单测；state 一次性且绑定 HttpOnly Cookie；交换码 120 秒一次性使用，JWT 不进 URL；未配置时 `/portal/api/config` 返回 false、start 返回 501；Client Secret 加密入库不回显；管理端构建通过 |
| 文档 | README、AGENTS、部署清单与 Wiki 按 v0.9.0 当前实现同步：协议入口与语音边界、单实例运行时状态、统一登录角色、门户/后台导航和部署包名 | 对照 `Cargo.toml` 0.9.0、`src/main.rs` 路由表、`frontend/{admin,portal}` 导航与 `config/default.toml` 默认值逐项核对；文档检查无旧版本、旧测试数、旧密钥前缀和旧包名残留 |
| 后台体验 | 390 移动端用户管理 / 上游与模型 / 上游监控头部不再竖排或出屏，供应商卡片操作换行；侧栏切换路由后自动将当前项滚入可视区；菜单按钮补 aria-label；管理端 API 文档示例模型动态为当前第一个对外模型（`f2c-deepseek-v4-flash`） | 390 下三页 `outer.scrollWidth=390`、主按钮均在视口内；1280×680 设置页 active 菜单 `visible=true`；`/admin/docs` 实测显示当前模型且无 `"model": "chat"` |
| 后台体验 | 用户管理「可用余额」显示主余额 + 套餐余量，新增 `plan_balance` / `available_balance` 字段，`granted` 含套餐余量；编辑抽屉注明「当前主余额不含套餐余量」 | 实测 admin 用户行显示可用余额 11,399,539，与门户概览「余额」口径一致；管理端 API 文档示例已验证 |
| 验证 | 三视口全量自动化 UI 走查：27 个路由 × 3 视口（1440×900 / 1280×680 / 390×844）= 81 次页面访问 + 模型性能/引导/日志/后台专项检查 | Playwright 实测：0 页面级横向溢出、0 标题竖排、0 按钮出屏、8/8 侧栏 active 可见、控制台仅 1 条 `/favicon.svg` 404；报告与截图见 `_analysis/ui-walkthrough/walkthrough-report.md`（临时测试用户已删除） |
| 质量与安全 | 红队对抗性审查并修复：性能指标改用请求收口时的真实总耗时；缓存命中/499/旧日志异常耗时分别排除或单列；小时桶与统计窗口对齐；分页聚合 200,000 条并返回 `truncated`；复合索引；管理端 ECharts tooltip HTML 转义修复存储型 XSS；CSV 公式注入/筛选竞态/静默截断；API 文档示例模型安全选型与替换；超大 page 溢出；日志加载错误与新手引导状态修复 | `cargo test --locked` 332 项全过（lib 56 + bin 260 + integration 16）；`_analysis/release-verify.json` 实测新流式请求真实耗时/首字/TPS、大 page 返回 200、缺 model 返回 JSON 400、管理端文档仅显示真实对话模型；release.yml 已增加发布前测试 job |
| 发布 | v0.9.1 GitHub Release 正式发布 x86_64 / arm64 两个 musl 静态安装包 | Actions run `50645236075` 全绿；下载后实测大小与 Release 元数据一致、SHA-256 逐字匹配；归档均含可执行 `relay`、`config/default.toml`、`install.sh` / `upgrade.sh` / `relay-cli.sh`、`relay.service` 和两端构建产物 |

## 待办

按建议优先级排序（可直接排期）：

| 优先级 | 条目 | 说明 |
|---|---|---|
| P2 | 一人付真实联调 | 需控制台项目、`yrp_live_` Key、档位与 `opcpay_skus` 映射、`PUT /webhook` 拿到签名密钥；先跑 `readiness` 全绿再开 `enabled` |
| P2 | 余额不足提醒（邮件 / Webhook + 可配阈值） | 参考 Token 秘密花园个人资料页；需新增个人偏好存储与后台提醒任务 |
| P2 | 全站深色模式 | 当前仅统一登录页跟随系统深色；admin / portal 仍为亮色，需主题变量与逐页对比度走查 |
| P2 | 登录会话列表与退出其他设备 | 门户个人中心；需会话记录/令牌版本号支持 |
| P2 | 模型广场筛选排序与详情价格明细分档 | 等多模型场景；可参考 Token / LMU 的供应商筛选、排序与渠道价格对比 |
| P2 | 后台审计日志增强（客户端 UA / 人性化事件名 / 结果详情） | 可参考 Token 审计日志字段 |
| P3 | 后台「调用明细」补汇总与 CSV 导出 | 门户对话日志已实现，可复用同一后端筛选与汇总口径 |
| P3 | 第三方登录（微信 / 支付宝） | 体量较大，单独排期 |
| P3 | 英文版文档 | README / Wiki 双语 |
| P3 | 前端 code split | 单包 1.26 MB，Vite 持续提示 >500 kB |
| P4 | `DESIGN.md` 更新或作废 | 仍是 2026-06-29 的 v0.1 草案，与双前端 / 支付 / 语义缓存的现状不符 |

## 已知边界与技术债

- **估算偏差**：所有路径缺失 usage 时均估算，但 CJK 1 token/字、其余 4 字符/token 是行业经验值，与真实分词器有 ±10–20% 偏差；
  日志会打 `[billing] 上游未返回 usage` 便于事后抽查。
- **数据面能力边界**：只转发对话、Responses、Messages 与 Embeddings；语音/音频（TTS、ASR、Realtime）、搜索与 rerank 模型仅作标签展示和上游连通性探测，不提供转发。
- **进程内运行态**：RPM/TPM、日/月预算、余额、并发槽与熔断器不跨实例共享；PostgreSQL + Redis 可共享持久化数据与缓存，但当前不能把多个活跃实例当作全局一致的配额与限流池。
- **同用户可有多条未决订单**：官方参考实现用数据库唯一索引限制"同时只有一条未决购买"，
  本项目语义是"每点一次 = 一次下单意图"，未收紧。
- **回调兜底匹配的短窗口**：从"落库 pending"到"渠道建单返回"之间约一次 HTTP RTT，
  此间不带单号的回调理论上能命中该记录；要彻底消除需给订单加中间状态（需迁移）。
- **免费套餐是「领取」而不是下单**：`price_cents = 0` 的套餐后端直接发放额度、不产生订单，
  前端按钮文案已区分为「免费领取」；购买上限仍由 `purchase_limit` 约束。
- **下单失败会留下 `failed` 订单**：这是 persist-first 的预期行为（先落库再调渠道），
  运维在订单列表里看到 `failed` 属正常，不是漏单。
- **法律文本是模板**：`/terms`、`/privacy` 不含具体联系方式与保留天数，需部署者按实际情况替换。
- **模型性能页数据来源**：目前只聚合 SQLite/PostgreSQL 的 `request_logs` 表；若部署选择
  `[logging].store = "elasticsearch"`，该表不会写入，性能页会显示「暂无调用数据」（后续可补 ES 聚合）。
- **性能指标口径与上限**：v0.8.0 起 `request_logs.latency_ms` 记录真实端到端耗时；旧版本流式日志中
  `first_byte_ms > latency_ms` 的行只计入请求数/首字延迟，不参与平均延迟与 TPS。性能单次最多分页读取
  200,000 条，超出时返回 `truncated=true` 并由页面提示；高流量模型仍建议关注单次聚合开销。
- **CSV 导出上限**：门户单次最多导出 5,000 条（超出会明确提示缩小筛选范围）；不支持流式导出超大日志集。
- **用量时间筛选**：仍沿用 `CAST(REPLACE(created_at,'@',''))` 表达式（与既有 `usage_rows_page` 一致），
  大表下无法命中 `usage_logs` 的时间索引；后续可切换到已写入的 `ts` 列并合并 COUNT/SUM 扫描。

## 验证基线

改动合入前应在本地跑通：

```bash
# 后端:56(lib) + 260(bin) + 16(integration) = 332
cargo test

# 前端(改动哪个构建哪个)
cd frontend/admin && npm run build
cd frontend/portal && npm run build

# 公开页可达性(服务起来后)
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:9000/terms
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:9000/privacy
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:9000/relay/terms   # 子路径反代
```

UI 改动需按 1280×680（验证吸底/滚动）、1440×900（桌面）、390×844（移动端）三个尺寸走查，
并确认深色模式下没有低对比度文字。
