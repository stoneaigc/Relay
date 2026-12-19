# Relay 上线前 UI 验收记录（2026-12-19）

## 结论

已实现页面的本轮 UI 走查通过：注册安全默认、后台页面化开启注册、GitHub 登录入口、邮箱验证码注册、门户普通用户角色、按量充值页面、支付关闭提示、API Key 创建、条款/隐私页面及三视口布局均未发现新的界面阻断问题。

本轮结果只证明当前构建在受控 QA 环境下可用，不等于正式生产上线批准。生产 SMTP、真实 GitHub OAuth 回调、正式 Linux Release 包以及 GitHub Star/公众号关注自动领奖仍需单独验收。

## 环境与方法

- 验收时间：2026-12-19（Asia/Shanghai）。
- 服务：当前工作区功能构建，发布版本号为 `0.9.0`；走查当时尚未执行版本号 bump，因此部分截图侧栏仍显示验收前的 `0.8.1`。
- 数据库：`target/oauth-ui-check.db`，独立 QA 库，不触碰仓库根目录已有 `relay.db` 数据。
- 启动条件：`RELAY_SERVER__DEV_MODE=true`，用于在本地验收邮箱验证码界面；正式环境必须保持 `dev_mode=false`。
- 支付：保持关闭。GitHub：使用 dummy Client ID/Secret 验证页面配置与跳转，不执行真实 GitHub 授权。
- 主走查工具：Codex 内置浏览器（真实点击、填写、登录、跳转与截图）。
- 视口补测：使用同一 QA 实例，对 1440×900、1280×680、390×844 做精确响应式与横向溢出检查。

## 验证记录

| 步骤 | 场景 | 操作与结果 | 截图 |
|---|---|---|---|
| 01 | 默认登录页安全状态 | QA 库初始 `registration_enabled=false`；注册 Tab 为 `display:none`；GitHub 按钮按已配置的 dummy OAuth 显示；宽度 582 时 `scrollWidth=567`，无横向溢出。 | [01-login-oauth-entry.png](assets/2026-12-19-launch/01-login-oauth-entry.png) |
| 02 | 管理员统一登录 | 输入管理员账号，登录后准确落到 `/admin/metrics`，默认实时监控页可见。 | [02-admin-landing-metrics.png](assets/2026-12-19-launch/02-admin-landing-metrics.png) |
| 03 | GitHub OAuth 页面化配置 | 后台「设置 → 通信与门户」显示 GitHub 快捷登录已完成配置；Client ID、回调地址可见，Secret 显示“已设置，留空保持不变”，不回显明文；卡片状态“已启用”。 | [03-admin-github-oauth-settings.png](assets/2026-12-19-launch/03-admin-github-oauth-settings.png) |
| 04 | 后台开启公开注册 | 在门户设置打开“开放公开注册”，手机号注册保持关闭，点击保存后出现“已保存，即时生效”。 | [04-admin-portal-registration-enabled.png](assets/2026-12-19-launch/04-admin-portal-registration-enabled.png) |
| 05 | GitHub 与邮箱注册入口 | 返回统一登录页后，注册 Tab 与“使用 GitHub 账号登录”同时显示。 | [05-login-registration-and-github.png](assets/2026-12-19-launch/05-login-registration-and-github.png) |
| 06 | 邮箱验证码发送 | 注册页提交 `launchcheck@example.test` 后收到验证码。QA 使用 `dev_mode=true`，界面显示本地开发验证码；仅验证前端/接口链路，真实 SMTP 需要生产联调。 | [06-email-register-code-dev.png](assets/2026-12-19-launch/06-email-register-code-dev.png) |
| 07 | 邮箱注册成功 | 填写验证码、密码并勾选同意条款后提交，成功跳到 `/portal/`。新用户余额为 0，引导显示 0/3，未自动获得免费额度。QA 库确认用户来源为 `email`、余额 0。 | [07-portal-new-user-overview.png](assets/2026-12-19-launch/07-portal-new-user-overview.png) |
| 08 | 普通用户角色边界 | 门户用户直接访问 `/admin/` 被送回 `/login`，不能进入管理后台。 | [08-portal-user-admin-denied.png](assets/2026-12-19-launch/08-portal-user-admin-denied.png) |
| 09 | 按量充值页面 | `/portal/recharge` 显示不过期按量余额、¥5/10/20/50/100 档位、赠送比例与自定义金额；390 与 1440 视口均无横向溢出。 | [09-portal-recharge.png](assets/2026-12-19-launch/09-portal-recharge.png)、[17-portal-recharge-390.png](assets/2026-12-19-launch/17-portal-recharge-390.png)、[18-portal-recharge-1440.png](assets/2026-12-19-launch/18-portal-recharge-1440.png) |
| 10 | 支付关闭保护 | 点击“立即充值 ¥10”出现“在线支付尚未开通。请联系管理员为账户充值按量余额。” QA 库确认没有新增订单，也没有增加余额。 | [10-portal-recharge-payment-disabled.png](assets/2026-12-19-launch/10-portal-recharge-payment-disabled.png) |
| 11 | API Key 管理 | 空 Key 状态显示 Base URL 与五个兼容端点；点击“创建 Key”后仅一次性显示完整值，关闭弹层后只显示 `rk_live_****` 掩码。QA 库确认创建 1 条 Key。 | [11-portal-api-keys.png](assets/2026-12-19-launch/11-portal-api-keys.png)、[12-portal-api-key-created.png](assets/2026-12-19-launch/12-portal-api-key-created.png) |
| 12 | 服务条款 | `/terms` 可公开打开；未出现“一切解释权/最终解释权”；包含平衡的责任限制说明和联系条款。 | [19-terms.png](assets/2026-12-19-launch/19-terms.png) |
| 13 | 隐私政策 | `/privacy` 可公开打开；显示 GitHub 第三方登录信息、默认日志保留 30 天、正文预览 8KB 等说明。 | [20-privacy.png](assets/2026-12-19-launch/20-privacy.png) |

## 三视口量测

| 页面 | 1440×900 | 1280×680 | 390×844 | 结果 |
|---|---|---|---|---|
| 统一登录页 | `scrollWidth=1440` | 未单独补测（同一 CSS 登录页） | 内置浏览器 582 宽无溢出 | 通过 |
| 后台 GitHub OAuth 设置卡 | `scrollWidth=1440` | `scrollWidth=1280` | `scrollWidth=390` | 通过，输入框与按钮均可操作 |
| 门户按量充值页 | `scrollWidth=1440` | 未单独补测 | `scrollWidth=390` | 通过，档位自动换行 |

桌面/移动补充截图：[13-login-1440.png](assets/2026-12-19-launch/13-login-1440.png)、[14-admin-github-oauth-1440.png](assets/2026-12-19-launch/14-admin-github-oauth-1440.png)、[15-admin-github-oauth-1280.png](assets/2026-12-19-launch/15-admin-github-oauth-1280.png)、[16-admin-github-oauth-390.png](assets/2026-12-19-launch/16-admin-github-oauth-390.png)。

## 发现与处理

1. 自定义充值金额连续变化时，旧报价请求可能覆盖新金额。已加入取消保护；本轮复测档位、自定义报价和支付关闭提示正常。
2. 支付关闭时下单原本会留下 `failed` 订单。已改为落库前直接拒绝；本轮 UI 点击后 QA 库订单数保持 0。
3. 本轮最终页面走查未发现新的阻断性视觉问题。内置浏览器控制台未捕获 error。

## 尚未通过的生产门槛

- **真实 SMTP 未验收**：本轮只验证 `dev_mode=true` 的验证码界面链路；必须在正式环境用真实邮箱完成发送、查收、注册、找回密码。
- **真实 GitHub OAuth 未验收**：本轮 dummy 配置只证明配置页、入口显示与本地跳转；必须登记真实 OAuth App 并完成新用户创建、已有绑定登录、取消授权和错误 state 测试。
- **自动领奖未实现**：GitHub Star 与公众号关注尚未实现一键 Start、回调验签、外部身份去重和自动发额度；当前奖励仍是人工审核模型。
- **正式 Release 未验收**：当前改动未提交，仍是源码工作区；需提交、CI 测试、Linux x86_64/arm64 打包并在测试服务器按正式包安装。
- **生产运维未验收**：默认管理员强密码、JWT 密钥备份、HTTPS、数据备份恢复、监控与告警仍需实机确认。
- **支付不在本轮范围**：仅验证关闭时安全提示、不入账、不产生订单。
