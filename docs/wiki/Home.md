# Relay · LLM API 转发网关

> **单进程 Rust 二进制**。对外提供 OpenAI 兼容的 Chat / Responses / Embeddings 接口与 Anthropic Messages 接口，对内接入任意多家供应商——智能路由、协议互转、故障转移、语义缓存、计费管控、全链路追踪；自带**用户门户**与**运营后台**，默认零外部依赖。当前版本 **v0.9.0**。

主仓库与 Release：<https://github.com/stoneaigc/Relay>

## 它解决什么问题

接入多家模型供应商时，团队通常会撞上同一批问题：不同供应商协议不一致、某家挂了业务就断、用量和成本说不清、给外部发 Key 之后更是黑盒。Relay 把这些收敛成一个入口：

```
客户端 SDK ──▶ Relay 网关 ──▶ OpenAI / Anthropic / DeepSeek / 通义 / 智谱 / 私有部署 …
门户用户  ──▶ (鉴权 → 路由 → 协议互转 → 故障转移 → 计费 → 链路追踪)
运营后台 ──▶
```

**一句话定位：面向个人开发者与中小团队的自托管 LLM API 网关**——把任意多家模型供应商收敛成一个 OpenAI / Anthropic 兼容入口，且天生自带「运营」属性：发 Key、计费、限流、审计、门户，开箱即用。

## 核心能力

### 转发核心

- **多协议入口**：`/v1/chat/completions`、`/v1/responses`、`/v1/messages`、`/v1/embeddings` 与 `/v1/models`；对话支持流式 / 非流式、工具调用与多模态图片。
- **协议互转**：OpenAI Chat 与 Anthropic Messages 可双向转换，流式逐 chunk 回译；Responses 请求先转换为 Chat Completions 后复用同一路由、计费与链路管道。
- **智能路由**：一个对外模型名映射多个上游；加权随机 / 加权轮询 / 智能自适应（综合延迟与成本）三种负载策略；优先级为路由属性分档（高优先级档先走，档内按策略分流、失败可降档 failover）。
- **故障转移 + 熔断**：连接失败 / 超时 / 429 / 5xx 自动切换下一候选；连续失败熔断、半开探测自动恢复。
- **语义缓存**：L1 精确命中 + L2 embedding 相似度命中，路由级开关、仅缓存确定性请求、命中折扣率可配、`x-relay-cache-control: no-cache` 逃生口。

### 计费与运营

- **计费管控**：token 计费、模型/用户级倍率热更新、日/月预算（耗尽返回 429）、RPM/TPM 限流、并发槽。
- **用户门户**：公开注册与手机号注册默认关闭（按门户开关显式开启）、API Key 创建与轮换（同一把 Key 通用各协议端点）、按量充值（¥5 起、任意金额、阶梯赠送、余额不过期）与套餐余量、模型广场与近 24 小时性能、在线对话、对话日志筛选与 CSV 导出、奖励申领。
- **运营后台**：实时监控、用户组 / 用户与额度、上游与模型 / 模型组 / 路由、套餐管理、API 密钥、奖励任务配置与审核、调用日志、操作审计、语义缓存、邮箱 / 短信与门户设置、内置 API 文档。

### 可观测与安全

- **请求链路追踪**：每次请求完整记录候选顺序、failover 链、熔断跳过、tokens 与请求/响应体预览；链路日志支持 SQLite / Elasticsearch 双后端，保留期自动清理。
- **指标**：仪表盘（ECharts）+ Prometheus `GET /metrics` 导出，可直接接入 Grafana。
- **安全**：登录防爆破、入站 payload 校验、上游错误统一脱敏；统一登录由服务端签发 `user` / `admin` 角色，普通用户只能进入门户，管理员从后台切换门户时签发带 `role=admin` 的独立门户令牌，并清理同浏览器残留的跨角色令牌。

### 当前边界

- 数据面只转发对话、Responses、Messages 与 Embeddings。语音 / 音频（TTS、ASR、Realtime）、搜索与 rerank 模型只保留标签和上游连通性探测，不提供转发。
- RPM / TPM、日 / 月预算、余额、并发槽与熔断器属于进程内运行态，多个实例不会共享这些配额；当前产品定位为单实例，多实例部署前需要额外的全局状态方案。
- 上游不回 usage 时，所有流式 / 非流式及协议翻译路径都按请求和实际输出字符估算并记录估算告警；估算值不作为上游精确账单，存在分词偏差。

## 主要入口

| 入口 | 地址 | 给谁用 | 功能文档 |
|---|---|---|---|
| 统一登录 | `/` 或 `/login` | 所有人：按账号身份进入后台或门户；管理员从后台进入门户后可在门户返回管理端 | [架构与配置 · 请求生命周期](https://github.com/stoneaigc/Relay/wiki/架构与配置#一次请求的生命周期) |
| 数据面 API | `/v1/...` | 客户端 SDK / 应用 | [架构与配置 · 数据面接口](https://github.com/stoneaigc/Relay/wiki/架构与配置#数据面接口) |
| 用户门户 | `/portal/` | 终端用户 | [用户门户功能介绍](https://github.com/stoneaigc/Relay/wiki/功能介绍-用户门户) |
| 管理后台 | `/admin/` | 运营者 | [管理后台功能介绍](https://github.com/stoneaigc/Relay/wiki/功能介绍-管理后台) |

## 文档目录

| 章节 | 内容 |
|---|---|
| [项目总览](https://github.com/stoneaigc/Relay/wiki/Home) | 定位 / 核心能力 / 主要入口（本页） |
| [安装与升级](https://github.com/stoneaigc/Relay/wiki/安装与升级) | 在线一键安装（1Panel 风格）、离线安装、Docker Compose、升级与回滚、卸载 |
| [Nginx 反向代理](https://github.com/stoneaigc/Relay/wiki/Nginx-反向代理) | 子路径（`/relay/`）对外暴露完整配置、兜底规则与 SSE 注意事项 |
| [管理后台功能介绍](https://github.com/stoneaigc/Relay/wiki/功能介绍-管理后台) | 概览 / 实时监控与调用日志 / 上游模型与模型组 / 用户组与用户 / 套餐与密钥 / 奖励 / 系统设置，逐页说明 |
| [用户门户功能介绍](https://github.com/stoneaigc/Relay/wiki/功能介绍-用户门户) | 概览 / 充值 / API 密钥 / 模型广场与性能 / 对话 / 奖励 / 对话日志 / API 文档，逐页说明 |
| [架构与配置](https://github.com/stoneaigc/Relay/wiki/架构与配置) | 技术架构 / 请求生命周期 / 数据面接口 / 配置项 / 部署形态 / 性能基准 |
| [FAQ](https://github.com/stoneaigc/Relay/wiki/FAQ) | 常见问题与安全披露 |

## 快速导航

- 我还没装，想最快跑起来 → [安装与升级 · 在线安装](https://github.com/stoneaigc/Relay/wiki/安装与升级#在线安装推荐)
- 我的服务器不能上外网 → [安装与升级 · 离线安装](https://github.com/stoneaigc/Relay/wiki/安装与升级#离线安装)
- 装好了，怎么升级到新版本 → [安装与升级 · 升级](https://github.com/stoneaigc/Relay/wiki/安装与升级#升级)
- 想通过 `https://域名/relay/` 这种带前缀的地址对外提供 → [Nginx 反向代理](https://github.com/stoneaigc/Relay/wiki/Nginx-反向代理)
- 想知道后台每个页面是干嘛的 → [管理后台功能介绍](https://github.com/stoneaigc/Relay/wiki/功能介绍-管理后台)
- 想知道用户能看到什么、怎么用 → [用户门户功能介绍](https://github.com/stoneaigc/Relay/wiki/功能介绍-用户门户)

## 相关链接

- 版本发布（Release Notes）：<https://github.com/stoneaigc/Relay/releases>
- 问题反馈：<https://github.com/stoneaigc/Relay/issues>
- License：MIT
