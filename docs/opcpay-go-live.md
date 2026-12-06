# 一人付（碳基圈）上线开通清单

> 面向运维/交付：项目当前是**预留状态**（`[payment].enabled = false`、`provider = "none"`），
> 代码与配置已按官方契约就位。等项目上线、拿到凭据后，照这份清单逐项填完即可开通，
> 不需要改代码。
>
> 官方资料：接入文档 <https://ai6666.com/opcpay/docs/> ·
> OpenAPI（v1.1.2）<https://ai6666.com/opcpay/api/v1/pay/developer/openapi.json>

## 0. 先理解这条通道和本地记账的关系

一人付是「支付宝托管权益」的模式：**用户买到的权益存在支付宝侧**，我们通过 API 查权益、
核销次数/积分。它和我们本地的「套餐 + token 额度」不是同一套账本，两者要在两处对齐：

| 对齐点 | 渠道侧 | 本地 | 谁来核对 |
|---|---|---|---|
| 有哪些档位、多少钱 | 支付宝/碳基圈控制台配置（`sku_id`、`price`） | `plans` 表（`price_cents`） | `readiness` 自检 |
| 哪个套餐对应哪个档位 | `sku_id` | `[payment.opcpay_skus]` 映射 | `readiness` 自检 |
| 用户付完钱给什么 | 权益变化通知（`entitlement.*`） | 回调后按本地订单发货 | 回调 + `/access` 复核 |

**关键约束**：该通道金额由档位决定，**回调不回传金额**。所以价格错位只能在下单前拦住，
事发后无法纠正 —— 这也是必须跑 `readiness` 的原因。

## 1. 控制台侧（人工，一次性）

1. 在 <https://ai6666.com/opcpay/console/> 建项目，填写**项目官网域名**（必须与部署域名完全一致）。
2. 选收费模式。按 Relay 的套餐形态选：
   - 卖「一段时间内可用」的额度包 → **时长包**（`ONE_TIME_DURATION`）；
   - 卖「永久可用」的一次性额度 → **永久买断**（`ONE_TIME`）。
   - 次数包/积分包（`QUANTITY`）对应的是逐次核销，Relay 目前不走这条路（回调里 `consumption.*`
     事件会被显式忽略），除非将来做按次计费，否则不要选。
3. 建立档位（`sku_id`）：每个要卖的套餐建一个，**价格必须与本地 `plans.price_cents` 完全一致**。
4. 提交审核，等 `capability_status` 变成 `ENABLED`。

## 2. 凭据（环境变量，不要写进仓库）

```bash
# 项目专属服务端凭证，形如 yrp_live_...
export RELAY_PAYMENT__OPCPAY_API_KEY='yrp_live_xxx'
# 通知验签密钥：首次 PUT /webhook 时由服务端返回，只返回一次
export RELAY_PAYMENT__OPCPAY_WEBHOOK_SECRET='whsec_xxx'
```

凭证只放服务端。文档明确：Cookie 不授权该 API，凭证写进客户端/日志等于泄露。

## 3. 域名与回调

```toml
[payment]
# 官网地址：决定回调与页面返回地址的推导，必须与控制台登记的同域
opcpay_site_url = "https://你的域名"

[payment.opcpay_skus]
plan-basic = "sku_xxxxxxxx"
plan-pro   = "sku_yyyyyyyy"
```

- 回调地址自动推导为 `{opcpay_site_url}/admin/api/payments/opcpay/webhook`。
- 服务端硬性要求：HTTPS、仅 443、与官网同域、不带账号/查询参数/片段。境外部署同样满足
  （只看公网可达，不看 ICP 备案）。
- 本地会先校验一遍，不合规直接拒绝，不会等到注册时才拿到 `400 INVALID_WEBHOOK_URL`。

**注册回调**（`secret` 只返回这一次，立刻写进环境变量并重启）：

```bash
curl -X POST https://你的域名/admin/api/payments/opcpay/webhook \
  -H "Authorization: Bearer <管理员 token>" \
  -H "Content-Type: application/json" \
  -d '{}'
```

查询当前注册状态：`GET /admin/api/payments/opcpay/webhook`。

## 4. 自检（开卖前的最后一道闸）

```bash
curl https://你的域名/admin/api/payments/opcpay/readiness \
  -H "Authorization: Bearer <管理员 token>"
```

这是只读接口，不建单、不动钱。期望 `ready: true`，且 `unmapped_plans`、`orphan_skus` 为空。

| 字段 | 判读 |
|---|---|
| `ready` | 为 `false` 时看 `blockers`，逐条修 |
| `capability_status` | 不是 `ENABLED` = 控制台审核没过，配置再对也收不到钱 |
| `blockers` 含「价格…不一致」 | 档位价格和 `plans.price_cents` 对不上，用户会按渠道价付款 |
| `blockers` 含「SKU…不存在」 | 映射里的 `sku_id` 写错，或档位被删除重建过 |
| `unmapped_plans` 非空 | 这些套餐点击支付会被直接拒绝 |
| `orphan_skus` 非空 | 渠道有档位本地没映射 —— 用户能在支付宝页直接买，但我们不知道发什么货。确认是废弃档位后在控制台下架 |

## 5. 打开开关

```toml
[payment]
enabled = true
provider  = "opcpay"   # 别名 yirenfu / carbon 同样识别
```

重启后 `GET /admin/api/payments/orders` 可见下单记录。

## 6. 上线后要知道的坑

- **没有沙箱**：文档写明「示例使用正式服务端凭证，没有额外沙箱步骤」。第一次下单就是真实扣款，
  建议先用 ¥0.01 或最低档位自测一单，验完立即退款（退款接口尚未开放，需人工处理）。
- **通知不代表某笔付款成功**：事件只有权益变化（`entitlement.observed/updated`），没有
  `payment.succeeded`。所以本项目的发货逻辑是「验签 → 再调 `/access` 复核 → 按本地订单金额发货」，
  绝不单凭通知内容发货。
- **通知会重复、乱序**：按 `event.id` 幂等（本项目用订单表的状态闸门兜底），重复事件也回 2xx。
  最多投递 8 次，间隔 1m/2m/5m/15m/1h/6h/24h，之后标 `DEAD`。
- **限流**：每凭证 120 次/分钟，429 带 `Retry-After: 60`。自检会并发打两个只读接口，注意别在
  压测时反复点。
- **退款、对账、交易列表尚未开放**：出争议订单只能人工处理。
- **补单/对账要用的两个接口**（OpenAPI 已定义，本项目暂未接 UI，需要时按契约调用即可）：
  - `POST /purchase/query`（`user_id` + `idempotency_key`）—— 找回下单入口的原始结果，请求超时后
    用它，**不要换编号重下单**；
  - `POST /transactions/query`（同上）—— 唯一能证明「某笔真的付了」的接口，返回
    `PAID/PENDING/REFUNDED/UNKNOWN` 与 `checked_at`；`trade_no` 仅 PAID/REFUNDED 有值。

## 7. 回滚

把 `enabled` 改回 `false` 即可：支付端点恢复 501 语义，已有订单与已发权益不受影响。
已注册的回调可以 `PUT /webhook` 传 `enabled: false` 停用（原队列暂停，重新启用后不补发历史）。
