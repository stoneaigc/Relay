# AGENTS.md — Relay 项目约定

> 本文件供 DeepSeek Harness 及其他支持 `AGENTS.md` 的编码 Agent 自动加载（DSH 会读取从仓库根目录到工作目录的 `AGENTS.md` / `CLAUDE.md` 链）。
> 它合并了此前在其他 Agent 平台沉淀的项目长期约定，已对照 2026-12-20 的 v0.9.1 代码逐条核对。
> 更细的当前状态与待办见 `docs/progress.md`；逐轮历史记录见 `.workbuddy/memory/*.md`（本地记忆，已 gitignore）。

## 1. 项目概览

- **Relay**：自托管 LLM API 网关，单进程 Rust 二进制（axum 0.7 + sqlx + reqwest，Cargo 包名 `relay`）。
- 数据面：OpenAI 兼容入口（`/v1/chat/completions`、`/v1/responses`、`/v1/embeddings`、`/v1/models`）与 Anthropic Messages（`/v1/messages`），支持流式/非流式、协议互转、多候选路由、failover/熔断、语义缓存（L1 精确 + L2 相似度）、token 计费与限额、请求链路日志、管理审计。语音/音频、搜索与 rerank 当前只做标签展示和连通性探测，不转发。
- 管控面：用户门户（`/portal/`）、运营后台（`/admin/`）、统一登录（`/login`）、`/terms`、`/privacy`、`/healthz`、`/metrics`。
- 目录：`src/`（后端，`payment/` 为支付模块）、`migrations/`（SQLite 与 PostgreSQL 两套 DDL）、`frontend/admin/`、`frontend/portal/`（React + Vite + TS）、`config/default.toml`、`deploy/`、`docs/`、`tests/`、`scripts/`。
- 默认形态：All-in-One + SQLite（仓库根 `relay.db`）；PostgreSQL 主库、Redis 缓存、Elasticsearch 链路日志是可选项，但**公开支持的路径必须保持可用**。

## 2. 构建、测试与验证

- 后端全量：`cargo test --locked` —— 当前 332 项全部通过（lib 56 + bin 260 + integration 16，2026-12-20 实测）。
  本 crate 是 binary 优先：`src/lib.rs` 只暴露 `config` / `error` / `pricing` / `routing`，所以 `cargo test --lib` 只覆盖这四块；其余单测在 `--bin relay`。
- 若本机 `relay.exe` 正在运行，`cargo test` 会因无法重新链接 `target/debug/relay.exe`（拒绝访问）而失败；用独立的 `CARGO_TARGET_DIR` 验证，或先停掉服务。不要为了跑测试去动用户正在运行的实例。
- 前端：`cd frontend/admin && npm run build`、`cd frontend/portal && npm run build`（`tsc -b && vite build`）。
- **Linux Release 包只在 Linux/CI 通过 `deploy/build.sh` 产出**（x86_64 / arm64，musl 静态链接）。不要在本机构建 tar.gz，也不要模拟在线安装、升级、自定义目录安装；本地验证边界 = 构建正确性 + 本地启动 + UI 走查。
- 本地 UI 调试默认使用仓库根目录已有的 `relay.db`（用户已有真实配置数据）；除用户明确要求，不要为「隔离」另建 SQLite 库。
- UI 改动需按 1280×680、1440×900、390×844 三个视口走查，并确认深色模式下没有低对比度文字（见 `docs/progress.md`）。
- 用户实时编辑文件期间不要改他正在改的文件，只做构建/验证重试。

## 3. 架构与数据约定

- **权限主链路**：用户组（`user_groups`）→ 模型组（`model_groups`）绑定（`user_group_model_groups`）是模型权限主体；`users.group_id` 仅作兼容旧数据与个别例外覆盖（空绑定回落旧行为）。
- 默认负载策略为 `weighted_random`；策略名必须在数据库默认值、新建组 SQL、运行时兜底、前端标签四处一致（v0.7.0 已统一，勿再分叉）。
- 迁移：SQLite（`migrations/0001_init.sql`）与 PostgreSQL（`migrations/0001_init.postgres.sql`）必须同步维护；增量补列在 `src/storage.rs` 里按库分支处理。新增列/表或改 SQL 方言时必须两边都验证。
- 默认管理员 `admin / Relay@123`（`config/default.toml`；README / FAQ / 部署清单同口径）；生产必须用 `RELAY_ADMIN__PASSWORD` 覆盖默认口令，JWT 密钥同理。
- 供应商密钥、API Key 明文列、SMTP/短信/embedding 凭据都由 `auth.jwt_secret` 经 HKDF-SHA256 派生 AES-256-GCM 密钥加密。**JWT 密钥定稿后不可更换**，否则这些密文全部无法解密、会话全部失效。
- 限流（RPM/TPM）、日/月预算、余额、并发槽、熔断器均在进程内存中（单实例定位）；不要在文档或代码中假设多实例共享。
- 计费口径：`token × 路由倍率 × 用户倍率`；语义缓存命中按折扣计费；上游缺失 usage 时，所有流式 / 非流式路径按字符估算（CJK 1 token/字、其余 4 字符/token，并记录估算告警）。
- 安全默认：`[server].dev_mode=false`，公开注册与手机号注册默认关闭；未配置 SMTP/短信网关时禁止发码，只有显式 `dev_mode=true` 才允许开发验证码回显。新安装注册赠送为 0，不自动播种/绑定免费套餐；免费套餐按用户一次性领取，由数据库唯一 `claim_key` 约束。
- 按量充值：`[topup]` 配置人民币→主余额 tokens、最小/最大金额和阶梯赠送；客户端只能提交 `amount_cents`，到账 tokens 由后端计算，主余额不过期并作为套餐桶耗尽后的扣费余额。
- 定价与套餐边界：`defaults.allow_unpriced_models=false` 时未定价候选在调用前被过滤，全部未定价则拒绝；用户组显式绑定 `user_group_plans` 时，门户套餐列表和自助下单/免费领取都必须命中绑定集合。
- GitHub 快捷登录：`[github_oauth]` / `RELAY_GITHUB_OAUTH__*` 可提供初始值，后台「设置 → 通信与门户 → GitHub 快捷登录」可页面化配置并热更新；Client Secret 加密入 DB、不回显。OAuth App 只签发门户普通用户令牌，永不授予管理员。外部身份按 GitHub 数字 ID 存 `user_identities(provider, external_id)`，使用 verified 邮箱创建/绑定；state 绑定 HttpOnly Cookie，回调只发一次性交换码。
- 路由/供应商/模型配置以数据库为准，进程内 `ArcSwap` 热替换；改配置后要重新加载，不要只改内存或只改库。

## 4. 前端约定（用户明确，勿回退）

- **布局**：经典全幅分区——侧边栏上下顶天立地贴左缘（右侧仅 `border-r`），内容区紧贴侧栏且上下/右缘顶满，顶栏固定，只有下方内容随菜单切换。**不做浮动卡片**（四周留白 + 圆角 + 阴影 + gaps 是错的）。
- 两端字体必须像素级一致：字体栈 `-apple-system,"Segoe UI","PingFang SC","Microsoft YaHei","Noto Sans SC"`；`html` 根字号同为 106.25%（1rem=17px）；勿在 body 写死 px 字号。
- portal / admin 的 `index.css` 中 `@theme` 令牌块应逐字一致，改动设计令牌必须两端同步。
- 1Panel 密度：菜单 `text-[0.95rem]`、图标 18px、`py-2.5`、栏宽 `w-60`。
- 管理后台默认落地页 `/metrics`（实时监控）。
- 已知非阻断项：前端单包大于 500 kB 的 chunk 警告；后端 `revoke_key_by_id` dead_code 警告。

## 5. 浏览器走查（playwright-cli）

- `playwright-cli` 会话不跨 Bash 调用保留，须把 open / 登录 / 遍历串在同一条命令里。
- `run-code` 的代码须写进 `--filename` 的 `.js`，是 `async (page) => {...}` 函数体；`console.log` 不落日志，量测结果用 `return` 回显。
- `getByLabel` 默认子串匹配会撞「设置密码 / 新密码」，登录表单用 `{ exact: true }`。
- 表格含 `<select>` 时 `innerText` 会包含所有 option 文本，判断选中值要读 `value` / `selectedIndex`。
- admin API 走 Bearer 而非 cookie；走查产生的临时数据（临时用户/配置）用后即清。

## 6. 支付、合规与部署现状（截至 2026-12）

- 部署：服务器与域名在境外，因此**不办 ICP 备案**（备案按服务器属地判定，境外节点无需也无法备案）。
- 定位：**个人学习网站**（对标 New API），对外口径以 README「项目说明」为准；面向境内公众开放注册/收费则属经营性服务，需自行评估备案与许可。`/terms`、`/privacy` 已编译期内置为独立页（模板，不构成法律意见，部署者需替换联系方式与保留天数）；注册流程需勾选同意条款。
- 支付默认关闭：`config/default.toml` 中 `[payment].enabled = false`、`provider = "none"`；三通道代码共存于 `src/payment/`：`alipay` 直连（须 ICP 备案）、`opcpay` 碳基圈/一人付、`watcha` 爱猹收。启用时需配置 `enabled = true`、选择 `provider` 并补齐凭据；凭据一律走 `RELAY_PAYMENT__*` 环境变量或仓库外的 key 文件（`.gitignore` 已屏蔽 `*.pem` / `*.key` / `.env`）。
- `opcpay` 已按官方契约完成「可开通但不启用」预留，上线清单见 `docs/opcpay-go-live.md`。硬约束：回调与页面返回地址必须与控制台登记域名同域 + 公网 HTTPS + 仅 443、无查询参数/片段；无沙箱、回调不回传金额（发货以本地订单金额为准）、退款/对账未开放。
- 商业模式与合规分析见 `docs/small-scale-strategy.md`。未获用户明确同意，不改变商业/合规/收款渠道定位。

## 7. 文档与版本维护

- 每次改动合入 `main` 后更新 `docs/progress.md`（当前阶段、已完成及证据、待办；只记当前状态与验收证据，不记流水账）。
- 发布版本一致性：`Cargo.toml` 的 `version`、`Cargo.lock` 根包、`CHANGELOG.md`、git tag（`release.yml` 有 tag == Cargo.toml version 门禁，并已内置发布前 `cargo test --locked` job）、README 能力描述同步更新。当前 `Cargo.toml` / `CHANGELOG.md` 最新为 0.9.1（2026-12-20）；发布新版本时先 bump 版本与 CHANGELOG 再打新 tag，不要复用已有 tag。
- 测试基线以 `docs/progress.md` 为准；改测试数量时同步更新其中「验证基线」。

## 8. 旧平台记忆（仅作历史参考）

- `.workbuddy/memory/`：长期约定与逐轮日志（`MEMORY.md` 已部分过时，本文件与 `docs/progress.md` 为准）。
- `.trae/skills/dev-expert/`：通用 dev-expert 技能及 Trae hooks（自动备份/lint/密钥扫描等）；这些 hooks 在 Harness 中**不会自动执行**，不要依赖它们。
- `.omc/project-memory.json`（自动扫描，较旧）、`.ai-memory/`（2026-09 日志）。
- 以上目录都在 `.gitignore` 中，DSH 不会加载；需要长期留给所有平台的内容请写入本文件或 `docs/`。
