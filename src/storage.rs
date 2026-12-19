use std::sync::Arc;
use std::sync::OnceLock;

use dashmap::DashMap;
use sha2::{Digest, Sha256};
use sqlx::any::AnyPoolOptions;
use sqlx::Row;
use uuid::Uuid;

use crate::config::{Config, ProviderKind};
use crate::state::{KeyEntry, UserState};

/// 统一数据库句柄:运行时按连接 URL 选择 SQLite 或 Postgres。
pub type Db = sqlx::AnyPool;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
}

static BACKEND: OnceLock<Backend> = OnceLock::new();

/// 当前运行的数据库后端(init_pool 时确定)。
pub fn backend() -> Backend {
    *BACKEND.get().unwrap_or(&Backend::Sqlite)
}

/// 字段级静态加密主密钥(main 启动时由 auth.jwt_secret 注入;未注入=测试态,跳过加密)。
static FIELD_SECRET: OnceLock<String> = OnceLock::new();

/// 密文前缀:标识库里存的是 AES-256-GCM 密文(base64),否则为旧版明文。
const FIELD_ENC_PREFIX: &str = "enc:v1:";

/// 注入字段级加密主密钥(auth.jwt_secret 派生)。必须在首次读写敏感字段之前调用。
pub fn init_field_secret(secret: &str) {
    let _ = FIELD_SECRET.set(secret.to_string());
}

/// 读取字段级加密主密钥(其它模块加密自有敏感配置用;未注入=空串,调用方自行降级)。
pub fn field_secret() -> String {
    FIELD_SECRET.get().cloned().unwrap_or_default()
}

/// 加密待入库的敏感字段(空值原样返回 None;已带密文前缀则不二次包裹;
/// 未注入密钥(测试态)或加密失败时回退明文,保证功能可用)。
fn enc_field(plain: Option<&str>) -> Option<String> {
    let k = plain?.trim();
    if k.is_empty() {
        return None;
    }
    if k.starts_with(FIELD_ENC_PREFIX) {
        return Some(k.to_string());
    }
    match FIELD_SECRET.get().map(|s| crate::settings::encrypt(s, k)) {
        Some(Ok(ct)) => Some(format!("{FIELD_ENC_PREFIX}{ct}")),
        Some(Err(e)) => {
            tracing::warn!("敏感字段加密失败,回退明文入库: {e}");
            Some(k.to_string())
        }
        None => Some(k.to_string()),
    }
}

/// 解密出库的敏感字段(旧版明文原样返回;jwt_secret 变更导致解密失败时返回 None 并告警)。
fn dec_field(stored: Option<String>) -> Option<String> {
    let v = stored?;
    if v.is_empty() {
        return None;
    }
    let Some(ct) = v.strip_prefix(FIELD_ENC_PREFIX) else {
        return Some(v); // 旧版明文兼容
    };
    match FIELD_SECRET.get().map(|s| crate::settings::decrypt(s, ct)) {
        Some(Ok(p)) => Some(p),
        Some(Err(e)) => {
            tracing::warn!("敏感字段解密失败(auth.jwt_secret 可能已变更): {e}");
            None
        }
        None => None,
    }
}

/// 占位符适配:Postgres 需 `$1..$n`,SQLite/其余保持 `?`。
/// 仅替换 SQL 文本之外的 `?`(跳过单引号字符串字面量内的)。
pub fn pq(sql: &str) -> String {
    if backend() != Backend::Postgres {
        return sql.to_string();
    }
    let mut out = String::with_capacity(sql.len() + 8);
    let mut n = 0usize;
    let mut in_str = false;
    for c in sql.chars() {
        match c {
            '\'' => {
                in_str = !in_str;
                out.push(c);
            }
            '?' if !in_str => {
                n += 1;
                out.push('$');
                out.push_str(&n.to_string());
            }
            _ => out.push(c),
        }
    }
    out
}

/// 所有查询统一经此宏,自动做占位符适配。等价于 `sqlx::query(&pq(sql))`。
macro_rules! q {
    ($sql:expr $(,)?) => {
        sqlx::query(&pq($sql))
    };
}

/// 启动迁移:把历史明文 api_key 一次性加密回写(幂等;已加密的行跳过)。
pub async fn migrate_provider_keys(pool: &Db) -> anyhow::Result<u64> {
    if FIELD_SECRET.get().is_none() {
        return Ok(0);
    }
    let rows = q!("SELECT name, api_key FROM providers").fetch_all(pool).await?;
    let mut n = 0u64;
    for r in rows {
        let name: String = r.get("name");
        let k: Option<String> = r.get("api_key");
        let Some(k) = k.filter(|k| !k.is_empty()) else { continue };
        if k.starts_with(FIELD_ENC_PREFIX) {
            continue;
        }
        if let Some(enc) = enc_field(Some(&k)) {
            q!("UPDATE providers SET api_key = ? WHERE name = ?")
                .bind(enc)
                .bind(&name)
                .execute(pool)
                .await?;
            n += 1;
        }
    }
    if n > 0 {
        tracing::info!("provider api_key 静态加密迁移: {n} 条");
    }
    Ok(n)
}

/// sha256(明文) 的十六进制串,用于 Key 校验与存储(明文绝不落库)。
pub fn hash_key(plaintext: &str) -> String {
    let mut h = Sha256::new();
    h.update(plaintext.as_bytes());
    hex::encode(h.finalize())
}

/// 生成新虚拟密钥,返回 (明文, 哈希, 掩码前缀)。
pub fn generate_key() -> (String, String, String) {
    use rand::RngCore;
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let plaintext = format!("rk_live_{}", hex::encode(bytes));
    let hash = hash_key(&plaintext);
    let prefix = format!("{}****", &plaintext[..16]);
    (plaintext, hash, prefix)
}

/// 密钥脱敏展示:仅保留前缀与后缀,中间以 **** 遮蔽(行业通用形态,如 rk_live_ab12****9f2e)。
/// 过短(≤12 字符)的串退化为前 4 后 2,避免遮蔽后剩余信息量不足或负长度。
pub fn mask_key(plain: &str) -> String {
    let chars: Vec<char> = plain.chars().collect();
    let n = chars.len();
    if n <= 12 {
        if n <= 6 {
            return "*".repeat(n);
        }
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[n - 2..].iter().collect();
        return format!("{}****{}", head, tail);
    }
    let head: String = chars[..12].iter().collect();
    let tail: String = chars[n - 4..].iter().collect();
    format!("{}****{}", head, tail)
}

/// 生成 64 位十六进制强随机密钥(32 字节熵),用于 JWT 签名(零配置启动时自动生成并持久化)。
pub fn generate_jwt_secret() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn now_secs() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn now_iso() -> String {
    format!("@{}", now_secs())
}

/// URL 百分号编码(只保留 unreserved 字符),用于把分项里的用户名/密码安全拼进连接串。
fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub async fn init_pool(cfg: &crate::config::DatabaseConfig) -> anyhow::Result<Db> {
    sqlx::any::install_default_drivers();

    // 后端由配置的 type 决定(显式优于猜测)。
    let is_pg = match cfg.kind.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" | "pg" => true,
        "sqlite" | "" => false,
        other => anyhow::bail!("database.type 不支持: {other}(可选 sqlite | postgres)"),
    };
    let _ = BACKEND.set(if is_pg { Backend::Postgres } else { Backend::Sqlite });

    let url = if is_pg {
        // Postgres:优先用完整 url;否则用分项拼接(密码等做百分号编码,特殊字符无需手动转义)。
        if !cfg.url.is_empty() {
            anyhow::ensure!(
                cfg.url.starts_with("postgres"),
                "database.type=postgres 但 url 不是 postgres:// 开头:{}",
                cfg.url
            );
            cfg.url.clone()
        } else {
            anyhow::ensure!(!cfg.host.is_empty(), "database.host 不能为空(postgres 分项配置)");
            anyhow::ensure!(!cfg.user.is_empty(), "database.user 不能为空(postgres 分项配置)");
            anyhow::ensure!(!cfg.dbname.is_empty(), "database.dbname 不能为空(postgres 分项配置)");
            let port = cfg.port.unwrap_or(5432);
            format!(
                "postgres://{}:{}@{}:{}/{}",
                pct_encode(&cfg.user),
                pct_encode(&cfg.password),
                cfg.host,
                port,
                pct_encode(&cfg.dbname),
            )
        }
    } else {
        // SQLite:Any 不暴露 create_if_missing,用 URL 参数 mode=rwc 确保文件不存在时自动创建。
        let base = if cfg.url.is_empty() { "sqlite://relay.db" } else { cfg.url.as_str() };
        anyhow::ensure!(!base.starts_with("postgres"), "database.type=sqlite 但 url 是 postgres://:{base}");
        if base.contains("mode=") {
            base.to_string()
        } else {
            let sep = if base.contains('?') { '&' } else { '?' };
            format!("{base}{sep}mode=rwc")
        }
    };

    let pool = AnyPoolOptions::new().max_connections(8).connect(&url).await?;
    Ok(pool)
}

/// SQLite 补列:列不存在时 ALTER TABLE ADD COLUMN(PG 走 IF NOT EXISTS,无需此辅助)。
pub async fn ensure_sqlite_column(pool: &Db, table: &str, column: &str, decl: &str) {
    let cols: Vec<String> = sqlx::query(&format!("PRAGMA table_info({table})"))
        .fetch_all(pool)
        .await
        .into_iter()
        .flatten()
        .filter_map(|r| r.try_get::<String, _>("name").ok())
        .collect();
    if !cols.iter().any(|c| c == column) {
        if let Err(e) = sqlx::query(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))
            .execute(pool)
            .await
        {
            tracing::warn!("补列 {table}.{column} 失败: {e}");
        }
    }
}

pub async fn init_schema(pool: &Db) -> anyhow::Result<()> {    let is_pg = backend() == Backend::Postgres;
    let raw = if is_pg {
        include_str!("../migrations/0001_init.postgres.sql")
    } else {
        include_str!("../migrations/0001_init.sql")
    };
    // 先剥掉行内 `--` 注释(避免注释里的分号干扰切分),再按分号执行。
    let sql: String = raw
        .lines()
        .map(|l| match l.find("--") {
            Some(i) => &l[..i],
            None => l,
        })
        .collect::<Vec<_>>()
        .join("\n");
    for stmt in sql.split(';') {
        let stmt = stmt.trim();
        if stmt.is_empty() {
            continue;
        }
        q!(stmt).execute(pool).await?;
    }
    // 外部登录身份:同一 GitHub 数字 ID 只能绑定一个 Relay 用户,同一用户也只能绑定一个 GitHub 身份。
    let _ = q!("CREATE TABLE IF NOT EXISTS user_identities (provider TEXT NOT NULL, external_id TEXT NOT NULL, user_id TEXT NOT NULL, username TEXT, email TEXT, created_at TEXT NOT NULL, PRIMARY KEY (provider, external_id), UNIQUE (provider, user_id))").execute(pool).await;
    // 兼容旧库:补列(列已存在则忽略)。
    if is_pg {
        // Postgres 支持 IF NOT EXISTS,直接补。
        let _ = q!("ALTER TABLE providers ADD COLUMN IF NOT EXISTS display_name TEXT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE providers ADD COLUMN IF NOT EXISTS headers TEXT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE providers ADD COLUMN IF NOT EXISTS max_concurrency BIGINT")
            .execute(pool)
            .await;
        // 最近一次连通性校验结果(健康徽标用):NULL=从未校验。
        let _ = q!("ALTER TABLE providers ADD COLUMN IF NOT EXISTS last_test_ok BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE providers ADD COLUMN IF NOT EXISTS last_test_at TEXT")
            .execute(pool)
            .await;
        // Key 明文列:门户端随时查看/复制完整 Key(认证仍走 key_hash)。
        let _ = q!("ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS key_plain TEXT")
            .execute(pool)
            .await;
        // 分级密钥管控:模型范围 + 审批状态。
        let _ = q!("ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS allowed_models TEXT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS status BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 模型广场元数据:上下文长度与能力标签(逗号分隔)。
        let _ = q!("ALTER TABLE models ADD COLUMN IF NOT EXISTS context_length BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE models ADD COLUMN IF NOT EXISTS tags TEXT")
            .execute(pool)
            .await;
        // 模型广场描述(门户卡片展示)。
        let _ = q!("ALTER TABLE models ADD COLUMN IF NOT EXISTS description TEXT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE model_groups ADD COLUMN IF NOT EXISTS is_active BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE model_groups ADD COLUMN IF NOT EXISTS strategy TEXT NOT NULL DEFAULT 'weighted_random'")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE model_groups ADD COLUMN IF NOT EXISTS max_concurrency BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS rpm_limit BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS tpm_limit BIGINT")
            .execute(pool)
            .await;
        // 用户显示名(中文昵称):平台展示优先它,空则回退登录用户名。
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS display_name TEXT")
            .execute(pool)
            .await;
        // 奖励申领接入任务:补 task_id,并放开旧 kind 的 NOT NULL。
        let _ = q!("ALTER TABLE reward_claims ADD COLUMN IF NOT EXISTS task_id BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE reward_claims ALTER COLUMN kind DROP NOT NULL")
            .execute(pool)
            .await;
        // 模型价格表($/1M tokens,可空=未定价)。
        let _ = q!("ALTER TABLE models ADD COLUMN IF NOT EXISTS input_price DOUBLE PRECISION")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE models ADD COLUMN IF NOT EXISTS output_price DOUBLE PRECISION")
            .execute(pool)
            .await;
        // L1 路由级语义缓存 opt-in。
        let _ = q!("ALTER TABLE group_routes ADD COLUMN IF NOT EXISTS cache_enabled BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 路由优先级档位(数值越大越优先;旧库补列)。
        let _ = q!("ALTER TABLE group_routes ADD COLUMN IF NOT EXISTS priority BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 周期预算(charged tokens,可空=不限)。
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS budget_daily_tokens BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS budget_monthly_tokens BIGINT")
            .execute(pool)
            .await;
        // 用户组(限额模板)+ 初始密码体系。
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS user_group_id BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS password_changed BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE users ADD COLUMN IF NOT EXISTS initial_password TEXT")
            .execute(pool)
            .await;
        // 套餐增强(旧库补列):重置周期/购买上限/升降级分组 + 桶上的周期重置三列。
        let _ = q!("ALTER TABLE plans ADD COLUMN IF NOT EXISTS reset_period TEXT NOT NULL DEFAULT 'none'")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE plans ADD COLUMN IF NOT EXISTS purchase_limit BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE plans ADD COLUMN IF NOT EXISTS upgrade_user_group_id BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE plans ADD COLUMN IF NOT EXISTS downgrade_user_group_id BIGINT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE user_plan_quota ADD COLUMN IF NOT EXISTS plan_quota BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE user_plan_quota ADD COLUMN IF NOT EXISTS next_reset_at BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE user_plan_quota ADD COLUMN IF NOT EXISTS period_secs BIGINT NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 免费套餐一次性领取闸门:NULL 允许重复(付费/后台手动发放),同一用户同一套餐只允许一个 non-NULL claim_key。
        let _ = q!("ALTER TABLE user_plan_quota ADD COLUMN IF NOT EXISTS claim_key TEXT")
            .execute(pool)
            .await;
        let _ = q!("CREATE UNIQUE INDEX IF NOT EXISTS idx_user_plan_quota_claim ON user_plan_quota(user_id, plan_id, claim_key)")
            .execute(pool)
            .await;
        // 用量日志:密钥归因 + 计费口径成本(USD)。
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN IF NOT EXISTS key_id TEXT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN IF NOT EXISTS cost_usd DOUBLE PRECISION")
            .execute(pool)
            .await;
        // 最终生效计费倍率(路由×时段×用户),账单明细解释用。
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN IF NOT EXISTS bill_multiplier DOUBLE PRECISION")
            .execute(pool)
            .await;
        // 支付订单(渠道无关):下单即落库,回调据此幂等发货。
        // id 用渠道侧单号(支付宝 out_trade_no / 一人付 idempotency_key),便于回调直接反查。
        let _ = q!(
            "CREATE TABLE IF NOT EXISTS payment_orders (
                id            TEXT PRIMARY KEY,
                provider      TEXT NOT NULL,
                user_id       TEXT NOT NULL,
                plan_id       TEXT,
                tokens        BIGINT NOT NULL DEFAULT 0,
                amount_cents  BIGINT NOT NULL DEFAULT 0,
                status        TEXT NOT NULL DEFAULT 'pending',
                trade_no      TEXT,
                created_at    BIGINT NOT NULL,
                paid_at       BIGINT
            )"
        )
        .execute(pool)
        .await;
        let _ = q!("CREATE INDEX IF NOT EXISTS idx_payment_orders_user ON payment_orders(user_id)")
            .execute(pool)
            .await;
    } else {
        // 支付订单(渠道无关):下单即落库,回调据此幂等发货。id 用渠道侧单号。
        let _ = q!(
            "CREATE TABLE IF NOT EXISTS payment_orders (
                id            TEXT PRIMARY KEY,
                provider      TEXT NOT NULL,
                user_id       TEXT NOT NULL,
                plan_id       TEXT,
                tokens        INTEGER NOT NULL DEFAULT 0,
                amount_cents  INTEGER NOT NULL DEFAULT 0,
                status        TEXT NOT NULL DEFAULT 'pending',
                trade_no      TEXT,
                created_at    INTEGER NOT NULL,
                paid_at       INTEGER
            )"
        )
        .execute(pool)
        .await;
        let _ = q!("CREATE INDEX IF NOT EXISTS idx_payment_orders_user ON payment_orders(user_id)")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE reward_claims ADD COLUMN task_id INTEGER").execute(pool).await;
        // 用户显示名(中文昵称):SQLite 不支持 ADD COLUMN IF NOT EXISTS,用 PRAGMA 判存在后补列。
        ensure_sqlite_column(pool, "users", "display_name", "TEXT").await;
        // 套餐增强(旧库补列):重置周期/购买上限/升降级分组 + 桶上的周期重置三列。
        ensure_sqlite_column(pool, "plans", "reset_period", "TEXT NOT NULL DEFAULT 'none'").await;
        ensure_sqlite_column(pool, "plans", "purchase_limit", "INTEGER NOT NULL DEFAULT 0").await;
        ensure_sqlite_column(pool, "plans", "upgrade_user_group_id", "BIGINT").await;
        ensure_sqlite_column(pool, "plans", "downgrade_user_group_id", "BIGINT").await;
        ensure_sqlite_column(pool, "user_plan_quota", "plan_quota", "INTEGER NOT NULL DEFAULT 0").await;
        ensure_sqlite_column(pool, "user_plan_quota", "next_reset_at", "INTEGER NOT NULL DEFAULT 0").await;
        ensure_sqlite_column(pool, "user_plan_quota", "period_secs", "INTEGER NOT NULL DEFAULT 0").await;
        ensure_sqlite_column(pool, "user_plan_quota", "claim_key", "TEXT").await;
        let _ = q!("ALTER TABLE users ADD COLUMN bill_multiplier REAL NOT NULL DEFAULT 1.0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE users ADD COLUMN group_id INTEGER").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN username TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN password_hash TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN email TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN source TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN rpm_limit INTEGER").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN tpm_limit INTEGER").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN budget_daily_tokens INTEGER").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN budget_monthly_tokens INTEGER").execute(pool).await;
        // 用户组(限额模板)+ 初始密码体系。
        let _ = q!("ALTER TABLE users ADD COLUMN user_group_id INTEGER").execute(pool).await;
        let _ = q!("ALTER TABLE users ADD COLUMN password_changed INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE users ADD COLUMN initial_password TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN ts INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 供应商自定义显示名(空=按 base_url 域名展示)。
        let _ = q!("ALTER TABLE providers ADD COLUMN display_name TEXT").execute(pool).await;
        // 供应商自定义请求头(JSON 对象,加密存储;随上游请求附带,如 x-opencode-session)。
        let _ = q!("ALTER TABLE providers ADD COLUMN headers TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE providers ADD COLUMN max_concurrency INTEGER").execute(pool).await;
        // 最近一次连通性校验结果(健康徽标用):NULL=从未校验。
        let _ = q!("ALTER TABLE providers ADD COLUMN last_test_ok INTEGER").execute(pool).await;
        let _ = q!("ALTER TABLE providers ADD COLUMN last_test_at TEXT").execute(pool).await;
        // Key 明文列:门户端随时查看/复制完整 Key(认证仍走 key_hash)。
        let _ = q!("ALTER TABLE api_keys ADD COLUMN key_plain TEXT").execute(pool).await;
        // 分级密钥管控:模型范围 + 审批状态。
        let _ = q!("ALTER TABLE api_keys ADD COLUMN allowed_models TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE api_keys ADD COLUMN status INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 模型广场元数据:上下文长度与能力标签(逗号分隔)。
        let _ = q!("ALTER TABLE models ADD COLUMN context_length INTEGER").execute(pool).await;
        let _ = q!("ALTER TABLE models ADD COLUMN tags TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE models ADD COLUMN description TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE model_groups ADD COLUMN is_active INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE model_groups ADD COLUMN strategy TEXT NOT NULL DEFAULT 'weighted_random'")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE model_groups ADD COLUMN max_concurrency INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // L1 路由级语义缓存 opt-in(旧库补列,已存在则忽略错误)。
        let _ = q!("ALTER TABLE group_routes ADD COLUMN cache_enabled INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 路由优先级档位(旧库补列,已存在则忽略错误)。
        let _ = q!("ALTER TABLE group_routes ADD COLUMN priority INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await;
        // 请求链路:旧库补 request_id 列(已存在则忽略错误)。
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN request_id TEXT")
            .execute(pool)
            .await;
        // 模型价格表($/1M tokens,可空=未定价)。
        let _ = q!("ALTER TABLE models ADD COLUMN input_price REAL").execute(pool).await;
        let _ = q!("ALTER TABLE models ADD COLUMN output_price REAL").execute(pool).await;
        // 用量日志:密钥归因 + 计费口径成本(USD)。
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN key_id TEXT").execute(pool).await;
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN cost_usd REAL").execute(pool).await;
        // 最终生效计费倍率(路由×时段×用户),账单明细解释用。
        let _ = q!("ALTER TABLE usage_logs ADD COLUMN bill_multiplier REAL").execute(pool).await;
        // 请求链路:请求/响应体内容预览(跟随存储后端)。
        let _ = q!("ALTER TABLE request_logs ADD COLUMN req_body TEXT")
            .execute(pool)
            .await;
        let _ = q!("ALTER TABLE request_logs ADD COLUMN resp_body TEXT")
            .execute(pool)
            .await;
        // 请求链路:流式首块到达耗时(ms,可空)——生成耗时 = latency_ms - first_byte_ms。
        let _ = q!("ALTER TABLE request_logs ADD COLUMN first_byte_ms INTEGER")
            .execute(pool)
            .await;
        // ---------- 套餐机制 ----------
        // 套餐定义:一次发放含 N token、有效期 M 天;售价字段为付费功能预留。
        // reset_period: 额度重置周期(none/daily/weekly/monthly,固定秒数近似月);
        // purchase_limit: 同一用户可获取该套餐的次数上限(0=不限,仅约束购买/充值类发放);
        // upgrade/downgrade_user_group_id: 购买升级分组 / 到期降级分组(NULL=不变)。
        let _ = q!(
            "CREATE TABLE IF NOT EXISTS plans (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                token_quota INTEGER NOT NULL,
                validity_days INTEGER NOT NULL DEFAULT 30,
                price_cents INTEGER NOT NULL DEFAULT 0,
                description TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                reset_period TEXT NOT NULL DEFAULT 'none',
                purchase_limit INTEGER NOT NULL DEFAULT 0,
                upgrade_user_group_id BIGINT,
                downgrade_user_group_id BIGINT,
                created_at TEXT NOT NULL
            )"
        )
        .execute(pool)
        .await;
        // 用户组绑定默认套餐(注册/入组自动发放的套餐)。
        let _ = q!("ALTER TABLE user_groups ADD COLUMN default_plan_id TEXT")
            .execute(pool)
            .await;
        // 用户组可追加绑定的套餐集合(该组用户可充值的范围)。
        let _ = q!(
            "CREATE TABLE IF NOT EXISTS user_group_plans (
                group_id INTEGER NOT NULL,
                plan_id TEXT NOT NULL,
                PRIMARY KEY (group_id, plan_id)
            )"
        )
        .execute(pool)
        .await;
        // 用户在某个套餐下的余量桶:扣费时按到期时间升序消费,耗尽后回落主余额。
        // 周期重置套餐另记 plan_quota(每周期额度)/next_reset_at(下次重置时间)/period_secs(0=不重置)。
        let _ = q!(
            "CREATE TABLE IF NOT EXISTS user_plan_quota (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                plan_id TEXT NOT NULL,
                remaining_tokens INTEGER NOT NULL,
                expires_at INTEGER NOT NULL,
                source TEXT NOT NULL DEFAULT 'recharge',
                created_at INTEGER NOT NULL,
                plan_quota INTEGER NOT NULL DEFAULT 0,
                next_reset_at INTEGER NOT NULL DEFAULT 0,
                period_secs INTEGER NOT NULL DEFAULT 0,
                claim_key TEXT
            )"
        )
        .execute(pool)
        .await;
        let _ = q!("CREATE INDEX IF NOT EXISTS idx_user_plan_quota_user ON user_plan_quota(user_id)")
            .execute(pool)
            .await;
        let _ = q!("CREATE UNIQUE INDEX IF NOT EXISTS idx_user_plan_quota_claim ON user_plan_quota(user_id, plan_id, claim_key)")
            .execute(pool)
            .await;
        // 语义缓存徽标:usage_logs 按 request_id 关联 request_logs 取 final_kind,两侧补索引防大表全扫。
        let _ = q!("CREATE INDEX IF NOT EXISTS idx_request_logs_request_id ON request_logs(request_id)")
            .execute(pool)
            .await;
        let _ = q!("CREATE INDEX IF NOT EXISTS idx_usage_logs_request_id ON usage_logs(request_id)")
            .execute(pool)
            .await;
        // 模型性能页按 requested_model + created_at 窗口查询；补复合索引避免整段时间窗逐行过滤。
        let _ = q!("CREATE INDEX IF NOT EXISTS idx_reqlog_model_created ON request_logs(requested_model, created_at)")
            .execute(pool)
            .await;
        // 模型防重唯一索引:旧库有重复时创建失败则跳过，幂等由 add_model 查询保证。
        let _ = q!("CREATE UNIQUE INDEX IF NOT EXISTS uniq_models_provider_model ON models(provider, upstream_model)")
            .execute(pool)
            .await;
    }
    // 用户组 ↔ 模型组绑定表(两种后端同语法;旧库补建,已存在则跳过)。
    let _ = q!(
        "CREATE TABLE IF NOT EXISTS user_group_model_groups (
          user_group_id BIGINT NOT NULL,
          group_id      BIGINT NOT NULL,
          priority      BIGINT NOT NULL DEFAULT 0,
          created_at    TEXT NOT NULL,
          UNIQUE (user_group_id, group_id)
        )"
    )
    .execute(pool)
    .await;
    // 负载策略收敛迁移(幂等):旧「priority」策略把 weight 当优先级用,
    // 迁移为「priority 路由字段 + weighted_random」;cost/latency 合并为 auto;round_robin 并入加权轮询。
    // 先迁移路由字段再改策略串,保证二次启动时条件不再命中。
    let _ = q!("UPDATE group_routes SET priority = weight \
                WHERE group_id IN (SELECT id FROM model_groups WHERE strategy = 'priority')")
        .execute(pool)
        .await;
    let _ = q!("UPDATE model_groups SET strategy = 'weighted_random' WHERE strategy = 'priority'")
        .execute(pool)
        .await;
    let _ = q!("UPDATE model_groups SET strategy = 'auto' WHERE strategy IN ('cost_aware', 'latency_aware')")
        .execute(pool)
        .await;
    let _ = q!("UPDATE model_groups SET strategy = 'weighted_round_robin' WHERE strategy = 'round_robin'")
        .execute(pool)
        .await;
    // api_keys.key_plain 旧明文迁移:统一加密为字段密文(幂等;已加密/NULL 行跳过)。
    // 0.3.4 之前为明文或 NULL;NULL(0.3.4 清空过)无法恢复,门户端以掩码+「刷新 Key」兜底。
    let legacy = q!("SELECT id, key_plain FROM api_keys WHERE key_plain IS NOT NULL")
        .fetch_all(pool)
        .await?;
    for r in legacy {
        let id: String = r.get("id");
        let k: Option<String> = r.get("key_plain");
        let Some(k) = k.filter(|k| !k.is_empty()) else { continue };
        if k.starts_with(FIELD_ENC_PREFIX) {
            continue;
        }
        if let Some(enc) = enc_field(Some(&k)) {
            let _ = q!("UPDATE api_keys SET key_plain = ? WHERE id = ?")
                .bind(enc)
                .bind(&id)
                .execute(pool)
                .await;
        }
    }
    Ok(())
}

/// 口令哈希:argon2id(随机盐,PHC 格式串)。
/// 旧版无盐 sha256 hex 哈希由 verify_password 兼容校验,登录成功后透明升级(见 upgrade_password_hash)。
pub fn hash_password(pw: &str) -> String {
    use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
    let salt = SaltString::generate(&mut OsRng);
    argon2::Argon2::default()
        .hash_password(pw.as_bytes(), &salt)
        .expect("argon2 hash password")
        .to_string()
}

/// 生成 16 位默认密码:大小写字母 + 数字(剔除易混淆的 0/O/1/l/I),保证含三类字符。
pub fn gen_default_password() -> String {
    use rand::Rng;
    const UPPER: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ";
    const LOWER: &[u8] = b"abcdefghijkmnpqrstuvwxyz";
    const DIGIT: &[u8] = b"23456789";
    let mut rng = rand::thread_rng();
    // 保证三类至少各 1 位,其余从三类混合取。
    let mut pick = |set: &[u8]| set[rng.gen_range(0..set.len())] as char;
    let mut chars: Vec<char> = vec![pick(UPPER), pick(LOWER), pick(DIGIT)];
    let all: Vec<u8> = [UPPER, LOWER, DIGIT].concat();
    while chars.len() < 16 {
        chars.push(pick(&all));
    }
    // Fisher-Yates 洗牌避免前三类固定在开头。
    for i in (1..chars.len()).rev() {
        let j = rng.gen_range(0..=i);
        chars.swap(i, j);
    }
    chars.into_iter().collect()
}

/// 校验口令:自动识别 argon2 PHC 串与旧版无盐 sha256 hex 串(历史数据)。
/// 返回 (是否匹配, 是否为旧哈希需升级为 argon2)。
pub fn verify_password(stored: &str, provided: &str) -> (bool, bool) {
    if stored.starts_with("$argon2") {
        use argon2::password_hash::{PasswordHash, PasswordVerifier};
        let Ok(parsed) = PasswordHash::new(stored) else {
            return (false, false);
        };
        let ok = argon2::Argon2::default()
            .verify_password(provided.as_bytes(), &parsed)
            .is_ok();
        (ok, false)
    } else {
        // 旧版:无盐 sha256 hex。匹配即需要升级。
        let ok = hash_key(provided) == stored;
        (ok, ok)
    }
}

/// 登录成功后把旧版 sha256 哈希升级为 argon2(透明迁移;调用方失败仅记日志,不阻断登录)。
pub async fn upgrade_password_hash(pool: &Db, user_id: Uuid, new_hash: &str) -> anyhow::Result<()> {
    q!("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(new_hash)
        .bind(user_id.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

/// RPM/TPM 解析链:用户显式 > 用户组 > 全局默认(0 本身就是"不限",无需哨兵转换)。
fn cl_free_resolve(user_v: Option<i64>, group_v: Option<i64>, default_v: u32) -> u32 {
    user_v
        .or(group_v)
        .map(|v| v.max(0) as u32)
        .unwrap_or(default_v)
}

/// 冷启动:把 users 与未吊销的 api_keys 全量加载进内存 Map。
/// 限额解析链:用户显式设置 > 用户组值 > 全局默认;0 = 显式不限。
pub async fn load_into_memory(
    pool: &Db,
    cfg: &Config,
    users: &DashMap<Uuid, Arc<UserState>>,
    keys: &DashMap<String, KeyEntry>,
) -> anyhow::Result<()> {
    let rows = q!(
        "SELECT u.id, u.status, u.token_balance, u.token_used_total, u.concurrency_limit, u.bill_multiplier, u.group_id, u.user_group_id, u.rpm_limit, u.tpm_limit, u.budget_daily_tokens, u.budget_monthly_tokens, u.username, u.display_name, \
                ug.max_concurrency AS ug_concurrency, ug.rpm_limit AS ug_rpm, ug.tpm_limit AS ug_tpm, \
                ug.budget_daily_tokens AS ug_budget_daily, ug.budget_monthly_tokens AS ug_budget_monthly \
         FROM users u LEFT JOIN user_groups ug ON ug.id = u.user_group_id",
    )
    .fetch_all(pool)
    .await?;
    for r in rows {
        let id = Uuid::parse_str(r.get::<String, _>("id").as_str())?;
        let status: i64 = r.get("status");
        let balance: i64 = r.get("token_balance");
        let used_total: i64 = r.try_get("token_used_total").unwrap_or(0);
        let cl: Option<i64> = r.get("concurrency_limit");
        let mult: f64 = r.try_get("bill_multiplier").unwrap_or(1.0);
        let group_id: i64 = r.try_get::<Option<i64>, _>("group_id").ok().flatten().unwrap_or(0);
        let user_group_id: i64 = r.try_get::<Option<i64>, _>("user_group_id").ok().flatten().unwrap_or(0);
        let ug_cl = r.try_get::<Option<i64>, _>("ug_concurrency").ok().flatten();
        let ug_rpm = r.try_get::<Option<i64>, _>("ug_rpm").ok().flatten();
        let ug_tpm = r.try_get::<Option<i64>, _>("ug_tpm").ok().flatten();
        // 并发:用户显式 > 用户组 > 全局默认;0 = 不限(以 u32::MAX 哨兵入内存)。
        let cl_resolved = cl.or(ug_cl).map(|v| v.max(0) as u32).unwrap_or(cfg.defaults.concurrency_limit);
        let limit = if cl_resolved == 0 { u32::MAX } else { cl_resolved };
        let rpm = cl_free_resolve(r.try_get::<Option<i64>, _>("rpm_limit").ok().flatten(), ug_rpm, cfg.defaults.rpm_limit);
        let tpm = cl_free_resolve(r.try_get::<Option<i64>, _>("tpm_limit").ok().flatten(), ug_tpm, cfg.defaults.tpm_limit);
        // 监控展示名:显示名(中文昵称)优先,回退登录用户名,再回退 id。
        let username: String = r.try_get::<Option<String>, _>("username").ok().flatten().unwrap_or_else(|| id.to_string());
        let username = r
            .try_get::<Option<String>, _>("display_name")
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(username);
        let us = Arc::new(UserState::new(id, &username, balance, used_total, limit, status as u8, mult, group_id, user_group_id));
        us.set_limits(rpm, tpm);
        let ug_bd = r.try_get::<Option<i64>, _>("ug_budget_daily").ok().flatten();
        let ug_bm = r.try_get::<Option<i64>, _>("ug_budget_monthly").ok().flatten();
        let bd = r.try_get::<Option<i64>, _>("budget_daily_tokens").ok().flatten().or(ug_bd).unwrap_or(0).max(0);
        let bm = r.try_get::<Option<i64>, _>("budget_monthly_tokens").ok().flatten().or(ug_bm).unwrap_or(0).max(0);
        us.set_budgets(bd, bm);
        users.insert(id, us);
    }

    // 仅加载「已启用」的 Key;待审批(status=1)不进内存 = 等效失效,审批后由管理端热插。
    let rows = q!(
        "SELECT id, user_id, key_hash, allowed_models FROM api_keys WHERE revoked = 0 AND status = 0"
    )
    .fetch_all(pool)
    .await?;
    for r in rows {
        let user_id = Uuid::parse_str(r.get::<String, _>("user_id").as_str())?;
        let id = Uuid::parse_str(r.get::<String, _>("id").as_str())?;
        let allowed_models: Option<String> = r.try_get("allowed_models").unwrap_or(None);
        let allowed = allowed_models.and_then(|s| {
            let v: Vec<String> = s
                .split(',')
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string)
                .collect();
            if v.is_empty() { None } else { Some(v) }
        });
        keys.insert(
            r.get::<String, _>("key_hash"),
            KeyEntry { id, user_id, allowed_models: allowed },
        );
    }

    // 重启恢复:从库内日/月用量初始化预算窗口(仅预算用户)。
    let any_budget = users.iter().any(|e| {
        let u = e.value();
        u.budget_daily.load(std::sync::atomic::Ordering::Relaxed) > 0
            || u.budget_monthly.load(std::sync::atomic::Ordering::Relaxed) > 0
    });
    if any_budget {
        let tz = cfg.defaults.tz_offset_hours as i64;
        let day_map = usage_by_user(pool, Some(today_start(tz))).await.unwrap_or_default();
        let month_map = usage_by_user(pool, Some(month_start(tz))).await.unwrap_or_default();
        for e in users.iter() {
            let u = e.value();
            u.record_budget(0, tz);
            let uid = u.id.to_string();
            u.used_daily.fetch_max(day_map.get(&uid).copied().unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
            u.used_monthly.fetch_max(month_map.get(&uid).copied().unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
        }
    }
    // 套餐余量桶:按用户归拢进内存(扣费临期优先消费,随余额 flush 同批落库)。
    let bucket_rows = q!(
        "SELECT q.id, q.user_id, q.plan_id, COALESCE(p.name, '') AS plan_name, q.remaining_tokens, q.expires_at, q.plan_quota, q.next_reset_at, q.period_secs
         FROM user_plan_quota q LEFT JOIN plans p ON p.id = q.plan_id
         ORDER BY q.user_id, q.expires_at ASC"
    )
    .fetch_all(pool)
    .await?;
    {
        let mut by_user: std::collections::HashMap<Uuid, Vec<crate::state::PlanBucket>> = std::collections::HashMap::new();
        for r in bucket_rows {
            let Ok(uid) = Uuid::parse_str(r.get::<String, _>("user_id").as_str()) else { continue };
            by_user.entry(uid).or_default().push(crate::state::PlanBucket {
                id: r.get("id"),
                plan_id: r.get("plan_id"),
                plan_name: r.get("plan_name"),
                remaining_tokens: r.get("remaining_tokens"),
                expires_at: r.get("expires_at"),
                plan_quota: r.try_get("plan_quota").unwrap_or(0),
                next_reset_at: r.try_get("next_reset_at").unwrap_or(0),
                period_secs: r.try_get("period_secs").unwrap_or(0),
                dirty: false,
            });
        }
        for (uid, buckets) in by_user {
            if let Some(u) = users.get(&uid) {
                *u.buckets() = buckets;
            }
        }
    }
    Ok(())
}

// ---- 供应商 / 模型 / 模型组 / 路由(持久化)----
use crate::routing::{ModelDef, ProviderConn, Routing, Target};

pub async fn upsert_provider(
    pool: &Db,
    name: &str,
    kind: &str,
    base_url: &str,
    api_key: Option<&str>,
) -> anyhow::Result<()> {
    q!(
        "INSERT INTO providers (name, kind, base_url, api_key, created_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(name) DO UPDATE SET
           kind = excluded.kind, base_url = excluded.base_url, api_key = excluded.api_key",
    )
    .bind(name).bind(kind).bind(base_url).bind(enc_field(api_key)).bind(now_iso())
    .execute(pool).await?;
    Ok(())
}

/// 按 base_url + api_key 查找已有 provider;不存在则创建。返回 provider name。
///
/// 同一个 base_url 用不同 API key 视为不同供应商（可持有不同模型集）。
/// api_key 库内为密文(AES-GCM 随机 nonce,不可按密文比对),故按 base_url 取回后解密比对。
pub async fn find_or_create_provider(
    pool: &Db,
    kind: &str,
    base_url: &str,
    api_key: Option<&str>,
) -> anyhow::Result<(String, bool)> {
    let want = api_key.filter(|k| !k.is_empty());
    let rows = q!("SELECT name, api_key FROM providers WHERE base_url = ?")
        .bind(base_url).fetch_all(pool).await?;
    let existing: Option<String> = rows.iter()
        .map(|r| (r.get::<String, _>("name"), r.get::<Option<String>, _>("api_key")))
        .find(|(_, k)| dec_field(k.clone()).as_deref() == want)
        .map(|(n, _)| n);
    if let Some(name) = existing {
        return Ok((name, false));
    }
    // 不存在则创建
    let name = format!("prov-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    upsert_provider(pool, &name, kind, base_url, api_key).await?;
    Ok((name, true))
}

/// 同 find_or_create_provider,但写入自定义显示名(空串/空白视为未提供)。
/// 新建时直接写入;复用已有 provider 时仅在其显示名为空时补写,不覆盖用户已起的名字。
pub async fn find_or_create_provider_named(
    pool: &Db,
    kind: &str,
    base_url: &str,
    api_key: Option<&str>,
    display_name: Option<&str>,
    headers: Option<&str>,
    max_concurrency: Option<i64>,
) -> anyhow::Result<(String, bool)> {
    let dn = display_name.map(str::trim).filter(|s| !s.is_empty());
    let (name, created) = find_or_create_provider(pool, kind, base_url, api_key).await?;
    if created && max_concurrency.is_some() {
        q!("UPDATE providers SET max_concurrency = ? WHERE name = ?")
            .bind(max_concurrency).bind(&name).execute(pool).await?;
    }
    if let Some(dn) = dn {
        if created {
            q!("UPDATE providers SET display_name = ? WHERE name = ?")
                .bind(dn).bind(&name).execute(pool).await?;
        } else {
            q!("UPDATE providers SET display_name = ? WHERE name = ? AND (display_name IS NULL OR display_name = '')")
                .bind(dn).bind(&name).execute(pool).await?;
        }
    }
    // 自定义请求头:创建时写入;已存在仅在从未配置过时补写(不覆盖管理员已有配置)。
    if let Some(h) = headers.map(str::trim).filter(|s| !s.is_empty() && *s != "{}") {
        if created {
            q!("UPDATE providers SET headers = ? WHERE name = ?")
                .bind(enc_field(Some(h))).bind(&name).execute(pool).await?;
        } else {
            q!("UPDATE providers SET headers = ? WHERE name = ? AND (headers IS NULL OR headers = '')")
                .bind(enc_field(Some(h))).bind(&name).execute(pool).await?;
        }
    }
    Ok((name, created))
}

/// 按 base_url + api_key 精确查找已有 provider(密文列,取回解密比对)。
pub async fn find_provider_by_credentials(
    pool: &Db,
    base_url: &str,
    api_key: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let want = api_key.filter(|k| !k.is_empty());
    let rows = q!("SELECT name, api_key FROM providers WHERE base_url = ?")
        .bind(base_url).fetch_all(pool).await?;
    Ok(rows.iter()
        .map(|r| (r.get::<String, _>("name"), r.get::<Option<String>, _>("api_key")))
        .find(|(_, k)| dec_field(k.clone()).as_deref() == want)
        .map(|(n, _)| n))
}

/// 判断供应商名是否存在。
pub async fn provider_name_exists(pool: &Db, name: &str) -> anyhow::Result<bool> {
    Ok(q!("SELECT name FROM providers WHERE name = ?")
        .bind(name).fetch_optional(pool).await?.is_some())
}

/// 读取供应商存储的 API key(密文列解密;空视为无)。
pub async fn provider_api_key(pool: &Db, name: &str) -> anyhow::Result<Option<String>> {
    let row = q!("SELECT api_key FROM providers WHERE name = ?")
        .bind(name).fetch_optional(pool).await?;
    Ok(dec_field(row.and_then(|r| r.get::<Option<String>, _>("api_key")).filter(|k| !k.is_empty())))
}

/// 列出所有 provider，附带模型数量。支持分页与关键字搜索(name / base_url / 展示名)。
pub async fn list_providers(pool: &Db, page: Option<u32>, page_size: Option<u32>, q: Option<&str>) -> anyhow::Result<(Vec<serde_json::Value>, u64)> {
    let kw = q
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", s.to_lowercase()));
    let where_sql = if kw.is_some() {
        " WHERE (LOWER(p.name) LIKE ? OR LOWER(p.base_url) LIKE ? OR LOWER(COALESCE(p.display_name, '')) LIKE ?)"
    } else {
        ""
    };
    let count_sql = format!("SELECT COUNT(*) as cnt FROM providers p{where_sql}");
    let total: i64 = match &kw {
        Some(p) => q!(&count_sql).bind(p).bind(p).bind(p).fetch_one(pool).await?.get("cnt"),
        None => q!(&count_sql).fetch_one(pool).await?.get("cnt"),
    };
    let limit = page_size.unwrap_or(20).clamp(1, 100) as i64;
    let current_page = page.unwrap_or(1).max(1);
    let offset = ((current_page - 1) as i64 * limit).max(0);
    let rows_sql = format!(
        "SELECT p.name, p.kind, p.base_url, p.display_name, p.max_concurrency,
                p.last_test_ok, p.last_test_at,
                (SELECT COUNT(*) FROM models m WHERE m.provider = p.name) as model_count
         FROM providers p{where_sql} ORDER BY p.name LIMIT ? OFFSET ?"
    );
    let rows = match &kw {
        Some(p) => q!(&rows_sql).bind(p).bind(p).bind(p).bind(limit).bind(offset).fetch_all(pool).await?,
        None => q!(&rows_sql).bind(limit).bind(offset).fetch_all(pool).await?,
    };
    Ok((rows.iter().map(|r| serde_json::json!({
        "name": r.get::<String,_>("name"),
        "kind": r.get::<String,_>("kind"),
        "base_url": r.get::<String,_>("base_url"),
        "display_name": r.try_get::<Option<String>,_>("display_name").unwrap_or(None),
        "max_concurrency": r.try_get::<Option<i64>,_>("max_concurrency").unwrap_or(None),
        "last_test_ok": r.try_get::<Option<i64>,_>("last_test_ok").unwrap_or(None),
        "last_test_at": r.try_get::<Option<String>,_>("last_test_at").unwrap_or(None),
        "model_count": r.get::<i64,_>("model_count"),
    })).collect(), total as u64))
}

/// 记录供应商最近一次连通性校验结果(健康徽标用)。
/// 返回是否命中了已存在的供应商(false = 供应商不存在,调用方可据此返回 404)。
pub async fn set_provider_test_result(pool: &Db, name: &str, ok: bool) -> anyhow::Result<bool> {
    let res = q!("UPDATE providers SET last_test_ok = ?, last_test_at = ? WHERE name = ?")
        .bind(if ok { 1i64 } else { 0i64 })
        .bind(format!("@{}", now_secs()))
        .bind(name)
        .execute(pool).await?;
    Ok(res.rows_affected() > 0)
}

/// 级联删除 provider 及其所有模型和关联路由。
pub async fn delete_provider_cascade(pool: &Db, provider_name: &str) -> anyhow::Result<()> {
    // 先删该 provider 下所有模型的路由引用
    q!("DELETE FROM group_routes WHERE model_id IN (SELECT id FROM models WHERE provider = ?)")
        .bind(provider_name).execute(pool).await?;
    // 删模型
    q!("DELETE FROM models WHERE provider = ?")
        .bind(provider_name).execute(pool).await?;
    // 删 provider
    q!("DELETE FROM providers WHERE name = ?")
        .bind(provider_name).execute(pool).await?;
    Ok(())
}

/// 更新供应商的 base_url、api_key 和显示名。
/// api_key 为 None 或空字符串时保持原值不更新;display_name 为 None 或空白时保持原值。
pub async fn update_provider(
    pool: &Db,
    name: &str,
    base_url: &str,
    api_key: Option<&str>,
    display_name: Option<&str>,
    headers: Option<&str>,
    max_concurrency: Option<Option<i64>>,
) -> anyhow::Result<()> {
    let key = api_key.filter(|k| !k.is_empty());
    let dn = display_name.map(str::trim).filter(|s| !s.is_empty());
    match (key, dn) {
        (Some(k), Some(d)) => {
            q!("UPDATE providers SET base_url = ?, api_key = ?, display_name = ? WHERE name = ?")
                .bind(base_url).bind(enc_field(Some(k))).bind(d).bind(name).execute(pool).await?;
        }
        (Some(k), None) => {
            q!("UPDATE providers SET base_url = ?, api_key = ? WHERE name = ?")
                .bind(base_url).bind(enc_field(Some(k))).bind(name).execute(pool).await?;
        }
        (None, Some(d)) => {
            q!("UPDATE providers SET base_url = ?, display_name = ? WHERE name = ?")
                .bind(base_url).bind(d).bind(name).execute(pool).await?;
        }
        (None, None) => {
            q!("UPDATE providers SET base_url = ? WHERE name = ?")
                .bind(base_url).bind(name).execute(pool).await?;
        }
    }
    // 自定义请求头:None = 不改动;Some("")|Some("{}") = 清除;其余 = 已由调用方校验的 JSON 对象,加密写入。
    if let Some(h) = headers {
        let t = h.trim();
        let enc = if t.is_empty() || t == "{}" {
            None
        } else {
            enc_field(Some(t))
        };
        q!("UPDATE providers SET headers = ? WHERE name = ?")
            .bind(enc).bind(name).execute(pool).await?;
    }
    // 三态:None=不改,Some(None)=恢复继承全局,Some(Some(n))=设置上限(0=不限)。
    if let Some(limit) = max_concurrency {
        q!("UPDATE providers SET max_concurrency = ? WHERE name = ?")
            .bind(limit).bind(name).execute(pool).await?;
    }
    Ok(())
}

/// 列出指定 provider 下的所有模型。
pub async fn list_models_by_provider(pool: &Db, provider_name: &str) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT m.id, m.upstream_model, m.label, m.input_price, m.output_price, m.context_length, m.tags, m.description
         FROM models m WHERE m.provider = ? ORDER BY m.id"
    ).bind(provider_name).fetch_all(pool).await?;
    Ok(rows.iter().map(|r| serde_json::json!({
        "id": r.get::<i64,_>("id"),
        "upstream_model": r.get::<String,_>("upstream_model"),
        "label": r.get::<Option<String>,_>("label"),
        "input_price": r.get::<Option<f64>,_>("input_price"),
        "output_price": r.get::<Option<f64>,_>("output_price"),
        "context_length": r.try_get::<Option<i64>,_>("context_length").unwrap_or(None),
        "tags": r.try_get::<Option<String>,_>("tags").unwrap_or(None),
        "description": r.try_get::<Option<String>,_>("description").unwrap_or(None),
    })).collect())
}

pub async fn add_model(
    pool: &Db,
    provider: &str,
    upstream_model: &str,
    label: Option<&str>,
    input_price: Option<f64>,
    output_price: Option<f64>,
) -> anyhow::Result<i64> {
    let existing: Option<i64> = q!("SELECT id FROM models WHERE provider = ? AND upstream_model = ?")
        .bind(provider).bind(upstream_model)
        .fetch_optional(pool).await?
        .map(|r| r.get("id"));
    if let Some(id) = existing {
        return Ok(id);
    }
    let r = q!("INSERT INTO models (provider, upstream_model, label, input_price, output_price, created_at) VALUES (?, ?, ?, ?, ?, ?) RETURNING id")
        .bind(provider).bind(upstream_model).bind(label).bind(input_price).bind(output_price).bind(now_iso())
        .fetch_one(pool).await?;
    Ok(r.get::<i64, _>("id"))
}

/// 添加模型并报告是否新建（用于批量添加时区分「新增」与「已存在」）。
pub async fn add_model_returning(
    pool: &Db,
    provider: &str,
    upstream_model: &str,
    label: Option<&str>,
    input_price: Option<f64>,
    output_price: Option<f64>,
) -> anyhow::Result<(i64, bool)> {
    let existing: Option<i64> = q!("SELECT id FROM models WHERE provider = ? AND upstream_model = ?")
        .bind(provider).bind(upstream_model)
        .fetch_optional(pool).await?
        .map(|r| r.get("id"));
    if let Some(id) = existing {
        return Ok((id, false));
    }
    let r = q!("INSERT INTO models (provider, upstream_model, label, input_price, output_price, created_at) VALUES (?, ?, ?, ?, ?, ?) RETURNING id")
        .bind(provider).bind(upstream_model).bind(label).bind(input_price).bind(output_price).bind(now_iso())
        .fetch_one(pool).await?;
    Ok((r.get::<i64, _>("id"), true))
}

/// 更新模型:改其上游连接(provider 的 kind/base_url,密钥仅在提供时覆盖)+ 上游模型名/备注。
/// 价格/上下文长度/标签为三态:`None`=不改动 / `Some(None)`=清除 / `Some(Some(v))`=设置。
pub async fn update_model(
    pool: &Db,
    id: i64,
    kind: &str,
    base_url: &str,
    api_key: Option<&str>,
    upstream_model: &str,
    label: Option<&str>,
    input_price: Option<Option<f64>>,
    output_price: Option<Option<f64>>,
    context_length: Option<Option<i64>>,
    tags: Option<Option<&str>>,
    description: Option<Option<&str>>,
) -> anyhow::Result<()> {
    let prov: Option<String> = q!("SELECT provider FROM models WHERE id = ?")
        .bind(id).fetch_optional(pool).await?.map(|r| r.get("provider"));
    if let Some(p) = prov {
        q!("UPDATE providers SET kind = ?, base_url = ? WHERE name = ?")
            .bind(kind).bind(base_url).bind(&p).execute(pool).await?;
        if let Some(k) = api_key.filter(|k| !k.is_empty()) {
            q!("UPDATE providers SET api_key = ? WHERE name = ?")
                .bind(enc_field(Some(k))).bind(&p).execute(pool).await?;
        }
    }
    q!("UPDATE models SET upstream_model = ?, label = ? WHERE id = ?")
        .bind(upstream_model).bind(label).bind(id).execute(pool).await?;
    // 价格三态更新：缺失不改动，None 清除，Some 设置
    if let Some(v) = input_price {
        q!("UPDATE models SET input_price = ? WHERE id = ?").bind(v).bind(id).execute(pool).await?;
    }
    if let Some(v) = output_price {
        q!("UPDATE models SET output_price = ? WHERE id = ?").bind(v).bind(id).execute(pool).await?;
    }
    if let Some(v) = context_length {
        q!("UPDATE models SET context_length = ? WHERE id = ?").bind(v).bind(id).execute(pool).await?;
    }
    if let Some(v) = tags {
        let cleaned = v.map(|s| s.trim().trim_end_matches(',')).filter(|s| !s.is_empty());
        q!("UPDATE models SET tags = ? WHERE id = ?").bind(cleaned).bind(id).execute(pool).await?;
    }
    if let Some(v) = description {
        let cleaned = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        q!("UPDATE models SET description = ? WHERE id = ?").bind(cleaned).bind(id).execute(pool).await?;
    }
    Ok(())
}

/// 删除模型 + 它的上游连接 + 引用它的组内路由。返回是否真实删除(模型不存在返回 false)。
pub async fn delete_model_cascade(pool: &Db, id: i64) -> anyhow::Result<bool> {
    let prov: Option<String> = q!("SELECT provider FROM models WHERE id = ?")
        .bind(id).fetch_optional(pool).await?.map(|r| r.get("provider"));
    let Some(ref p) = prov else { return Ok(false); };
    q!("DELETE FROM group_routes WHERE model_id = ?").bind(id).execute(pool).await?;
    q!("DELETE FROM models WHERE id = ?").bind(id).execute(pool).await?;
    // 只有当 provider 下无其他模型时才删除 provider
    let remaining: i64 = q!("SELECT COUNT(*) as cnt FROM models WHERE provider = ?")
        .bind(p).fetch_one(pool).await?.get("cnt");
    if remaining == 0 {
        q!("DELETE FROM providers WHERE name = ?").bind(p).execute(pool).await?;
    }
    Ok(true)
}

pub async fn list_models(pool: &Db) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT m.id, m.upstream_model, m.label, m.input_price, m.output_price, m.context_length, m.tags, m.description, p.name as provider_name, p.kind, p.base_url, p.api_key
         FROM models m LEFT JOIN providers p ON p.name = m.provider ORDER BY p.name, m.id")
        .fetch_all(pool).await?;
    Ok(rows.iter().map(|r| serde_json::json!({
        "id": r.get::<i64,_>("id"),
        "upstream_model": r.get::<String,_>("upstream_model"),
        "label": r.get::<Option<String>,_>("label"),
        "input_price": r.get::<Option<f64>,_>("input_price"),
        "output_price": r.get::<Option<f64>,_>("output_price"),
        "context_length": r.try_get::<Option<i64>,_>("context_length").unwrap_or(None),
        "tags": r.try_get::<Option<String>,_>("tags").unwrap_or(None),
        "description": r.try_get::<Option<String>,_>("description").unwrap_or(None),
        "provider": r.get::<Option<String>,_>("provider_name"),
        "kind": r.get::<Option<String>,_>("kind"),
        "base_url": r.get::<Option<String>,_>("base_url"),
        // 密文列解密后返回(仅管理端可见,与旧行为一致)。
        "api_key": dec_field(r.get::<Option<String>,_>("api_key")),
    })).collect())
}

/// 某供应商下已存在的模型名集合（前端勾选时用于标记「已添加」）。
pub async fn list_model_names_by_provider(pool: &Db, provider_name: &str) -> anyhow::Result<Vec<String>> {
    let rows = q!("SELECT upstream_model FROM models WHERE provider = ?")
        .bind(provider_name).fetch_all(pool).await?;
    Ok(rows.iter().map(|r| r.get::<String, _>("upstream_model")).collect())
}

pub async fn add_group(pool: &Db, name: &str, max_concurrency: i64) -> anyhow::Result<i64> {
    // 新组默认「加权随机」(与列默认值、运行时兜底一致):业界通行的「简单分流 + failover」组合,
    // 行为可预测;需要按上游实际表现挑路时,再在组内路由面板切到「智能自适应」。
    let r = q!("INSERT INTO model_groups (name, max_concurrency, strategy, created_at) VALUES (?, ?, 'weighted_random', ?) RETURNING id")
        .bind(name).bind(max_concurrency).bind(now_iso()).fetch_one(pool).await?;
    Ok(r.get::<i64, _>("id"))
}

/// 删除模型组(事务):连带删除组内路由与时段规则,绑定该组的用户解绑(group_id=0)。
/// 返回受影响(被解绑)的用户数,供管理端提示。
pub async fn delete_group(pool: &Db, id: i64) -> anyhow::Result<u64> {
    let mut tx = pool.begin().await?;
    q!("DELETE FROM time_rules WHERE group_id = ?").bind(id).execute(&mut *tx).await?;
    q!("DELETE FROM group_routes WHERE group_id = ?").bind(id).execute(&mut *tx).await?;
    let unbound = q!("UPDATE users SET group_id = 0 WHERE group_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    q!("DELETE FROM model_groups WHERE id = ?").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(unbound)
}

/// 编辑模型组;max_concurrency=None 时保持原值。返回 Ok(false) 表示组名冲突。
pub async fn rename_group(pool: &Db, id: i64, name: &str, max_concurrency: Option<i64>) -> anyhow::Result<bool> {
    let dup = q!("SELECT id FROM model_groups WHERE name = ? AND id <> ?")
        .bind(name).bind(id).fetch_optional(pool).await?;
    if dup.is_some() {
        return Ok(false);
    }
    q!("UPDATE model_groups SET name = ?, max_concurrency = COALESCE(?, max_concurrency) WHERE id = ?")
        .bind(name).bind(max_concurrency).bind(id).execute(pool).await?;
    Ok(true)
}

pub async fn list_groups(pool: &Db) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!("SELECT id, name, is_active, strategy, max_concurrency FROM model_groups ORDER BY id")
        .fetch_all(pool).await?;
    Ok(rows.iter().map(|r| serde_json::json!({
        "id": r.get::<i64,_>("id"),
        "name": r.get::<String,_>("name"),
        "is_active": r.get::<i64,_>("is_active") != 0,
        "strategy": r.get::<Option<String>,_>("strategy").unwrap_or_else(|| "weighted_random".to_string()),
        "max_concurrency": r.try_get::<i64,_>("max_concurrency").unwrap_or(0),
    })).collect())
}

/// 设激活(默认)组:同时只能有一个。注册新用户默认绑定到它。
pub async fn set_active_group(pool: &Db, id: i64) -> anyhow::Result<()> {
    q!("UPDATE model_groups SET is_active = 0 WHERE is_active <> 0").execute(pool).await?;
    q!("UPDATE model_groups SET is_active = 1 WHERE id = ?").bind(id).execute(pool).await?;
    Ok(())
}

/// 设置某组的负载策略。
pub async fn set_group_strategy(pool: &Db, id: i64, strategy: &str) -> anyhow::Result<()> {
    q!("UPDATE model_groups SET strategy = ? WHERE id = ?")
        .bind(strategy).bind(id).execute(pool).await?;
    Ok(())
}

/// 当前激活(默认)组 id;无则 None。
pub async fn active_group_id(pool: &Db) -> anyhow::Result<Option<i64>> {
    let row = q!("SELECT id FROM model_groups WHERE is_active <> 0 ORDER BY id LIMIT 1")
        .fetch_optional(pool).await?;
    Ok(row.map(|r| r.get::<i64, _>("id")))
}

pub async fn add_route(pool: &Db, group_id: i64, public_name: &str, model_id: i64, priority: i64, weight: i64, multiplier: f64, cache_enabled: bool) -> anyhow::Result<i64> {
    let r = q!(
        "INSERT INTO group_routes (group_id, public_name, model_id, priority, weight, multiplier, cache_enabled, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id")
        .bind(group_id).bind(public_name).bind(model_id).bind(priority).bind(weight).bind(multiplier).bind(cache_enabled as i64).bind(now_iso())
        .fetch_one(pool).await?;
    Ok(r.get::<i64, _>("id"))
}

/// 路由防重:同组内 (对外名, model_id) 是否已有路由(避免同名同模型的冗余分流)。
pub async fn route_exists(pool: &Db, group_id: i64, public_name: &str, model_id: i64) -> anyhow::Result<bool> {
    let row = q!("SELECT 1 AS ok FROM group_routes WHERE group_id = ? AND public_name = ? AND model_id = ? LIMIT 1")
        .bind(group_id).bind(public_name).bind(model_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.is_some())
}

/// 真部分更新:只 SET 传入的字段(动态拼 SET 子句,经 pq 适配占位符,SQLite/Postgres 双后端兼容)。
pub async fn patch_route(pool: &Db, id: i64, public_name: Option<&str>, model_id: Option<i64>, priority: Option<i64>, weight: Option<i64>, multiplier: Option<f64>, cache_enabled: Option<bool>) -> anyhow::Result<()> {
    let mut sets: Vec<&str> = Vec::new();
    if public_name.is_some() { sets.push("public_name = ?"); }
    if model_id.is_some() { sets.push("model_id = ?"); }
    if priority.is_some() { sets.push("priority = ?"); }
    if weight.is_some() { sets.push("weight = ?"); }
    if multiplier.is_some() { sets.push("multiplier = ?"); }
    if cache_enabled.is_some() { sets.push("cache_enabled = ?"); }
    if sets.is_empty() { return Ok(()); } // handler 已挡空更新,storage 层双保险 no-op
    let sql = format!("UPDATE group_routes SET {} WHERE id = ?", sets.join(", "));
    let sql = pq(&sql);
    let mut q = sqlx::query(&sql);
    if let Some(pn) = public_name { q = q.bind(pn.to_string()); }
    if let Some(mid) = model_id { q = q.bind(mid); }
    if let Some(p) = priority { q = q.bind(p); }
    if let Some(w) = weight { q = q.bind(w); }
    if let Some(m) = multiplier { q = q.bind(m); }
    if let Some(c) = cache_enabled { q = q.bind(c as i64); }
    q.bind(id).execute(pool).await?;
    Ok(())
}

/// 只更新提供的字段(批量改权重/倍率用)。
pub async fn update_route_fields(pool: &Db, id: i64, weight: Option<i64>, multiplier: Option<f64>) -> anyhow::Result<()> {
    match (weight, multiplier) {
        (Some(w), Some(m)) => {
            q!("UPDATE group_routes SET weight = ?, multiplier = ? WHERE id = ?")
                .bind(w).bind(m).bind(id).execute(pool).await?;
        }
        (Some(w), None) => {
            q!("UPDATE group_routes SET weight = ? WHERE id = ?")
                .bind(w).bind(id).execute(pool).await?;
        }
        (None, Some(m)) => {
            q!("UPDATE group_routes SET multiplier = ? WHERE id = ?")
                .bind(m).bind(id).execute(pool).await?;
        }
        (None, None) => {}
    }
    Ok(())
}

pub async fn delete_route(pool: &Db, id: i64) -> anyhow::Result<()> {
    q!("DELETE FROM group_routes WHERE id = ?").bind(id).execute(pool).await?;
    Ok(())
}

pub async fn list_routes(pool: &Db, group_id: i64) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT r.id, r.public_name, r.model_id, r.priority, r.weight, r.multiplier, r.cache_enabled, m.provider, m.upstream_model, m.label
         FROM group_routes r JOIN models m ON m.id = r.model_id
         WHERE r.group_id = ? ORDER BY r.priority DESC, r.public_name")
        .bind(group_id).fetch_all(pool).await?;
    Ok(rows.iter().map(|r| serde_json::json!({
        "id": r.get::<i64,_>("id"), "public_name": r.get::<String,_>("public_name"),
        "model_id": r.get::<i64,_>("model_id"),
        "priority": r.try_get::<i64,_>("priority").unwrap_or(0),
        "weight": r.get::<i64,_>("weight"),
        "multiplier": r.try_get::<f64,_>("multiplier").unwrap_or(1.0),
        "cache_enabled": r.try_get::<i64,_>("cache_enabled").unwrap_or(0) != 0,
        "provider": r.get::<String,_>("provider"), "upstream_model": r.get::<String,_>("upstream_model"),
        "label": r.get::<Option<String>,_>("label"),
    })).collect())
}

// ---- 高峰/低谷时段规则 ----
pub struct TimeRuleInput {
    pub group_id: i64,
    pub name: String,
    pub weekdays: String,
    pub start_time: String,
    pub end_time: String,
    pub multiplier: f64,
    pub weight_map: Option<String>,
    pub active: bool,
}

pub async fn list_time_rules(pool: &Db, group_id: i64) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT id, group_id, name, weekdays, start_time, end_time, multiplier, weight_map, active, created_at
         FROM time_rules WHERE group_id = ? ORDER BY id")
        .bind(group_id).fetch_all(pool).await?;
    Ok(rows.iter().map(|r| serde_json::json!({
        "id": r.get::<i64,_>("id"), "group_id": r.get::<i64,_>("group_id"),
        "name": r.get::<String,_>("name"), "weekdays": r.get::<String,_>("weekdays"),
        "start_time": r.get::<String,_>("start_time"), "end_time": r.get::<String,_>("end_time"),
        "multiplier": r.try_get::<f64,_>("multiplier").unwrap_or(1.0),
        "weight_map": r.get::<Option<String>,_>("weight_map"),
        "active": r.try_get::<i64,_>("active").unwrap_or(1) != 0,
        "created_at": r.get::<String,_>("created_at"),
    })).collect())
}

pub async fn add_time_rule(pool: &Db, rule: &TimeRuleInput) -> anyhow::Result<i64> {
    let r = q!(
        "INSERT INTO time_rules (group_id, name, weekdays, start_time, end_time, multiplier, weight_map, active, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id")
        .bind(rule.group_id).bind(&rule.name).bind(&rule.weekdays)
        .bind(&rule.start_time).bind(&rule.end_time).bind(rule.multiplier)
        .bind(&rule.weight_map).bind(rule.active as i64).bind(now_iso())
        .fetch_one(pool).await?;
    Ok(r.get::<i64, _>("id"))
}

pub async fn update_time_rule(pool: &Db, id: i64, rule: &TimeRuleInput) -> anyhow::Result<()> {
    q!("UPDATE time_rules SET name = ?, weekdays = ?, start_time = ?, end_time = ?, multiplier = ?, weight_map = ?, active = ? WHERE id = ?")
        .bind(&rule.name).bind(&rule.weekdays).bind(&rule.start_time).bind(&rule.end_time)
        .bind(rule.multiplier).bind(&rule.weight_map).bind(rule.active as i64).bind(id)
        .execute(pool).await?;
    Ok(())
}

pub async fn delete_time_rule(pool: &Db, id: i64) -> anyhow::Result<()> {
    q!("DELETE FROM time_rules WHERE id = ?").bind(id).execute(pool).await?;
    Ok(())
}

// ---- 模型组导入/导出 ----

/// 按组名查组 id(导入 upsert 依据)。
pub async fn find_group_by_name(pool: &Db, name: &str) -> anyhow::Result<Option<i64>> {
    let row = q!("SELECT id FROM model_groups WHERE name = ?")
        .bind(name).fetch_optional(pool).await?;
    Ok(row.map(|r| r.get::<i64, _>("id")))
}

/// 按 (kind, base_url, upstream_model) 解析模型 id。provider 名是生成短名,跨实例不可移植,导入导出一律按三元组定位。
pub async fn find_model_by_target(pool: &Db, kind: &str, base_url: &str, upstream_model: &str) -> anyhow::Result<Option<i64>> {
    let row = q!(
        "SELECT m.id FROM models m JOIN providers p ON p.name = m.provider
         WHERE p.kind = ? AND p.base_url = ? AND m.upstream_model = ? LIMIT 1")
        .bind(kind).bind(base_url).bind(upstream_model).fetch_optional(pool).await?;
    Ok(row.map(|r| r.get::<i64, _>("id")))
}

/// 导出用:组内路由附 (kind, base_url, upstream_model) 三元组,不含任何 api_key。
pub async fn list_routes_export(pool: &Db, group_id: i64) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT r.public_name, r.priority, r.weight, r.multiplier, m.upstream_model, p.kind, p.base_url
         FROM group_routes r JOIN models m ON m.id = r.model_id JOIN providers p ON p.name = m.provider
         WHERE r.group_id = ? ORDER BY r.priority DESC, r.public_name")
        .bind(group_id).fetch_all(pool).await?;
    Ok(rows.iter().map(|r| serde_json::json!({
        "public_name": r.get::<String,_>("public_name"),
        "kind": r.get::<String,_>("kind"),
        "base_url": r.get::<String,_>("base_url"),
        "upstream_model": r.get::<String,_>("upstream_model"),
        "priority": r.try_get::<i64,_>("priority").unwrap_or(0),
        "weight": r.get::<i64,_>("weight"),
        "multiplier": r.try_get::<f64,_>("multiplier").unwrap_or(1.0),
        "cache_enabled": r.try_get::<i64,_>("cache_enabled").unwrap_or(0) != 0,
    })).collect())
}

/// 导入单组(事务):同名组存在则整组覆盖(删路由/时段规则后重建并更新策略),否则新建。
/// routes 元素为 (public_name, model_id, priority, weight, multiplier, cache_enabled),model_id 由上层按三元组解析;
/// rules 复用 TimeRuleInput,其中 group_id 被忽略(以实际导入组为准)。返回 (组id, 是否覆盖)。
pub async fn import_group(
    pool: &Db,
    name: &str,
    strategy: &str,
    routes: &[(String, i64, i64, i64, f64, bool)],
    rules: &[TimeRuleInput],
) -> anyhow::Result<(i64, bool)> {
    let mut tx = pool.begin().await?;
    let existing = q!("SELECT id FROM model_groups WHERE name = ?")
        .bind(name).fetch_optional(&mut *tx).await?;
    let (id, overwritten) = if let Some(row) = existing {
        let gid: i64 = row.get("id");
        q!("DELETE FROM group_routes WHERE group_id = ?").bind(gid).execute(&mut *tx).await?;
        q!("DELETE FROM time_rules WHERE group_id = ?").bind(gid).execute(&mut *tx).await?;
        q!("UPDATE model_groups SET strategy = ? WHERE id = ?")
            .bind(strategy).bind(gid).execute(&mut *tx).await?;
        (gid, true)
    } else {
        let r = q!("INSERT INTO model_groups (name, strategy, created_at) VALUES (?, ?, ?) RETURNING id")
            .bind(name).bind(strategy).bind(now_iso())
            .fetch_one(&mut *tx).await?;
        (r.get::<i64, _>("id"), false)
    };
    for (public_name, model_id, priority, weight, multiplier, cache_enabled) in routes {
        q!("INSERT INTO group_routes (group_id, public_name, model_id, priority, weight, multiplier, cache_enabled, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id).bind(public_name).bind(model_id).bind(priority).bind(weight).bind(multiplier).bind(*cache_enabled as i64).bind(now_iso())
            .execute(&mut *tx).await?;
    }
    for rule in rules {
        q!("INSERT INTO time_rules (group_id, name, weekdays, start_time, end_time, multiplier, weight_map, active, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id).bind(&rule.name).bind(&rule.weekdays).bind(&rule.start_time).bind(&rule.end_time)
            .bind(rule.multiplier).bind(&rule.weight_map).bind(rule.active as i64).bind(now_iso())
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok((id, overwritten))
}

pub async fn set_user_group(pool: &Db, user_id: Uuid, group_id: Option<i64>) -> anyhow::Result<()> {
    q!("UPDATE users SET group_id = ? WHERE id = ?")
        .bind(group_id).bind(user_id.to_string()).execute(pool).await?;
    Ok(())
}

/// 从 DB 构建完整内存路由图。
pub async fn load_routing(pool: &Db) -> anyhow::Result<Routing> {
    let mut routing = Routing::default();

    for r in q!("SELECT name, kind, base_url, api_key, headers, max_concurrency FROM providers").fetch_all(pool).await? {
        let kind = match r.get::<String, _>("kind").as_str() {
            "anthropic" => ProviderKind::Anthropic,
            _ => ProviderKind::Openai,
        };
        // 自定义请求头:密文解密 → JSON 对象 → 键值对(非法/为空按无处理)。
        let headers = r
            .try_get::<Option<String>, _>("headers")
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
            .and_then(|s| dec_field(Some(s)))
            .and_then(|s| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s).ok())
            .map(|map| {
                map.into_iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
                    .collect::<Vec<(String, String)>>()
            })
            .unwrap_or_default();
        routing.providers.insert(r.get::<String, _>("name"), ProviderConn {
            kind,
            base_url: r.get("base_url"),
            api_key: dec_field(r.get("api_key")),
            concurrency: r.try_get::<Option<i64>, _>("max_concurrency").unwrap_or(None).map(|v| v.max(0) as u32),
            headers,
        });
    }
    for r in q!("SELECT id, provider, upstream_model, label, input_price, output_price, context_length, tags, description FROM models").fetch_all(pool).await? {
        routing.models.insert(r.get::<i64, _>("id"), ModelDef {
            provider: r.get("provider"),
            upstream_model: r.get("upstream_model"),
            label: r.try_get("label").unwrap_or(None),
            input_price: r.try_get("input_price").unwrap_or(None),
            output_price: r.try_get("output_price").unwrap_or(None),
            context_length: r.try_get("context_length").unwrap_or(None),
            tags: r.try_get("tags").unwrap_or(None),
            description: r.try_get("description").unwrap_or(None),
        });
    }
    for r in q!("SELECT id, name, strategy, max_concurrency FROM model_groups").fetch_all(pool).await? {
        let id: i64 = r.get("id");
        routing.group_names.insert(id, r.get("name"));
        routing.group_strategy.insert(id, crate::routing::strategy_from_str(r.try_get("strategy").unwrap_or(None).unwrap_or("weighted_random")));
        routing.group_concurrency.insert(id, r.try_get::<i64, _>("max_concurrency").unwrap_or(0).max(0) as u32);
        routing.groups.entry(id).or_default();
    }
    for r in q!("SELECT group_id, public_name, model_id, priority, weight, multiplier, cache_enabled FROM group_routes").fetch_all(pool).await? {
        let gid: i64 = r.get("group_id");
        routing.groups.entry(gid).or_default()
            .entry(r.get::<String, _>("public_name")).or_default()
            .push(Target {
                model_id: r.get("model_id"),
                priority: r.try_get::<i64, _>("priority").unwrap_or(0).max(0) as u32,
                weight: r.get::<i64, _>("weight") as u32,
                multiplier: r.try_get("multiplier").unwrap_or(1.0),
                cache_enabled: r.try_get::<i64, _>("cache_enabled").unwrap_or(0) != 0,
            });
    }
    // 加载每组的「高峰/低谷」时段规则(倍率 + 权重覆盖)。
    for r in q!("SELECT id, group_id, name, weekdays, start_time, end_time, multiplier, weight_map, active FROM time_rules").fetch_all(pool).await? {
        let gid: i64 = r.get("group_id");
        let wm: std::collections::HashMap<String, std::collections::HashMap<i64, u32>> = r
            .try_get::<Option<String>, _>("weight_map")
            .unwrap_or(None)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        routing.time_rules.entry(gid).or_default().push(crate::routing::TimeRule {
            id: r.get("id"),
            name: r.get("name"),
            weekdays: r.try_get("weekdays").unwrap_or("0-6".to_string()),
            start_time: r.try_get("start_time").unwrap_or("00:00".to_string()),
            end_time: r.try_get("end_time").unwrap_or("23:59".to_string()),
            multiplier: r.try_get("multiplier").unwrap_or(1.0),
            weight_map: wm,
            active: r.try_get::<i64, _>("active").unwrap_or(1) != 0,
        });
    }
    // 用户组 → 有序模型组绑定(两级寻址第一级);过滤掉指向已删除模型组的脏行。
    for r in q!("SELECT user_group_id, group_id FROM user_group_model_groups ORDER BY user_group_id, priority").fetch_all(pool).await? {
        let gid: i64 = r.get("group_id");
        if !routing.groups.contains_key(&gid) {
            continue;
        }
        routing
            .user_group_models
            .entry(r.get::<i64, _>("user_group_id"))
            .or_default()
            .push(gid);
    }
    Ok(routing)
}

/// 把内存中余额与累计消耗回写一条用户记录(同语句原子覆盖)。
pub async fn flush_balance(
    pool: &Db,
    user_id: Uuid,
    balance: i64,
    used_total: i64,
) -> anyhow::Result<()> {
    q!("UPDATE users SET token_balance = ?, token_used_total = ? WHERE id = ?")
        .bind(balance)
        .bind(used_total)
        .bind(user_id.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

/// 一次性回填:历史用量聚合到 users.token_used_total(修复死列)。
/// 以 settings 表 `migration.used_total_backfill` 标记幂等,只执行一次;
/// 仅统计 status=200 的 usage_logs,与"缓存命中不计费"口径一致。
pub async fn backfill_used_total(pool: &Db) -> anyhow::Result<()> {
    const MARKER: &str = "migration.used_total_backfill";
    let done = load_settings(pool, "migration.").await?;
    if done.contains_key(MARKER) {
        return Ok(());
    }
    q!(
        "UPDATE users SET token_used_total = (
            SELECT COALESCE(SUM(charged_tokens), 0) FROM usage_logs
            WHERE usage_logs.user_id = users.id AND usage_logs.status = 200
        )",
    )
    .execute(pool)
    .await?;
    set_setting(pool, MARKER, &now_iso()).await?;
    tracing::info!("token_used_total backfilled from usage_logs");
    Ok(())
}

// ---- 用户 ----

pub struct UserRow {
    pub id: Uuid,
    pub username: Option<String>,
    /// 显示名(中文昵称):展示优先级 display_name > username。
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub status: i64,
    pub token_balance: i64,
    pub token_used_total: i64,
    pub concurrency_limit: Option<i64>,
    pub bill_multiplier: f64,
    pub group_id: Option<i64>,
    pub rpm_limit: Option<i64>,
    pub tpm_limit: Option<i64>,
    pub budget_daily_tokens: Option<i64>,
    pub budget_monthly_tokens: Option<i64>,
    pub user_group_id: Option<i64>,
    /// 0=仍为初始密码(管理员可查看) 1=已修改。
    pub password_changed: bool,
    /// 初始密码明文(库内为 enc_field 密文,查询时解密;password_changed=1 后为 None)。
    pub initial_password: Option<String>,
    pub source: Option<String>,
    pub created_at: String,
}

/// 用户表全字段 SELECT(与 row_to_user 对应)。
const USER_COLS: &str = "id, username, display_name, email, phone, status, token_balance, token_used_total, concurrency_limit, bill_multiplier, group_id, rpm_limit, tpm_limit, budget_daily_tokens, budget_monthly_tokens, user_group_id, password_changed, initial_password, source, created_at";

/// 管理端创建用户(用户名/密码/邮箱/手机号/模型组/用户组)。
/// `initial_password_plain`:有值则加密存入 initial_password 并置 password_changed=0(管理员可查看);
/// 无值(门户自助注册等)则视为已改密(password_changed=1)。
#[allow(clippy::too_many_arguments)]
pub async fn admin_create_user(
    pool: &Db,
    username: &str,
    password_hash: &str,
    email: Option<&str>,
    phone: Option<&str>,
    grant: i64,
    group_id: Option<i64>,
    source: &str,
    user_group_id: Option<i64>,
    initial_password_plain: Option<&str>,
    display_name: Option<&str>,
) -> anyhow::Result<Uuid> {
    let id = Uuid::new_v4();
    let pw_changed: i64 = if initial_password_plain.is_some() { 0 } else { 1 };
    q!(
        "INSERT INTO users (id, username, display_name, password_hash, email, phone, status, token_balance, group_id, source, user_group_id, password_changed, initial_password, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.to_string())
    .bind(username)
    .bind(display_name.map(|s| s.trim()).filter(|s| !s.is_empty()))
    .bind(password_hash)
    .bind(email)
    .bind(phone)
    .bind(grant)
    .bind(group_id)
    .bind(source)
    .bind(user_group_id)
    .bind(pw_changed)
    .bind(enc_field(initial_password_plain))
    .bind(now_iso())
    .execute(pool)
    .await?;
    Ok(id)
}

/// 删除用户(连同其 API Key);返回被删 Key 的哈希(供内存 map 清理)。
pub async fn delete_user(pool: &Db, id: Uuid) -> anyhow::Result<Vec<String>> {
    let rows = q!("SELECT key_hash FROM api_keys WHERE user_id = ?")
        .bind(id.to_string()).fetch_all(pool).await?;
    let hashes: Vec<String> = rows.iter().map(|r| r.get::<String, _>("key_hash")).collect();
    q!("DELETE FROM api_keys WHERE user_id = ?").bind(id.to_string()).execute(pool).await?;
    q!("DELETE FROM users WHERE id = ?").bind(id.to_string()).execute(pool).await?;
    Ok(hashes)
}

/// 更新用户资料字段(提供了才改;密码传哈希)。
pub async fn update_user_fields(
    pool: &Db,
    id: Uuid,
    username: Option<&str>,
    email: Option<&str>,
    phone: Option<&str>,
    password_hash: Option<&str>,
    display_name: Option<&str>,
) -> anyhow::Result<()> {
    let ids = id.to_string();
    if let Some(v) = username {
        q!("UPDATE users SET username = ? WHERE id = ?").bind(v).bind(&ids).execute(pool).await?;
    }
    if let Some(v) = display_name {
        // 空串视为清除显示名(回退登录用户名)。
        let v = v.trim();
        q!("UPDATE users SET display_name = ? WHERE id = ?")
            .bind(if v.is_empty() { None } else { Some(v) })
            .bind(&ids)
            .execute(pool)
            .await?;
    }
    if let Some(v) = email {
        q!("UPDATE users SET email = ? WHERE id = ?").bind(v).bind(&ids).execute(pool).await?;
    }
    if let Some(v) = phone {
        q!("UPDATE users SET phone = ? WHERE id = ?").bind(v).bind(&ids).execute(pool).await?;
    }
    if let Some(v) = password_hash {
        q!("UPDATE users SET password_hash = ? WHERE id = ?").bind(v).bind(&ids).execute(pool).await?;
    }
    Ok(())
}

/// 查用户展示名:显示名(中文昵称)优先,回退登录用户名;用户不存在返回 None。
pub async fn user_display_name(pool: &Db, id: &Uuid) -> Option<String> {
    let row = q!("SELECT COALESCE(NULLIF(display_name,''), username) AS name FROM users WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()?;
    row.try_get::<Option<String>, _>("name").ok().flatten().filter(|s| !s.is_empty())
}

/// 按邮箱查用户 id(忘记密码用)。
pub async fn find_user_by_email(pool: &Db, email: &str) -> anyhow::Result<Option<Uuid>> {    let row = q!("SELECT id FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(pool)
        .await?;
    match row {
        Some(r) => Ok(Some(Uuid::parse_str(r.get::<String, _>("id").as_str())?)),
        None => Ok(None),
    }
}

/// 按外部 provider + 不可变 external_id 查已绑定用户。
pub async fn get_user_identity(pool: &Db, provider: &str, external_id: &str) -> anyhow::Result<Option<Uuid>> {
    let row = q!("SELECT user_id FROM user_identities WHERE provider = ? AND external_id = ?")
        .bind(provider).bind(external_id).fetch_optional(pool).await?;
    match row {
        Some(r) => Ok(Some(Uuid::parse_str(r.get::<String, _>("user_id").as_str())?)),
        None => Ok(None),
    }
}

/// 绑定外部身份;false 表示冲突(该外部身份已绑定他人,或该 Relay 用户已绑定其他同类身份)。
pub async fn bind_user_identity(pool: &Db, provider: &str, external_id: &str, user_id: Uuid, username: Option<&str>, email: Option<&str>) -> anyhow::Result<bool> {
    let r = q!("INSERT INTO user_identities (provider, external_id, user_id, username, email, created_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(provider, external_id) DO NOTHING")
        .bind(provider).bind(external_id).bind(user_id.to_string()).bind(username).bind(email).bind(now_iso())
        .execute(pool).await?;
    Ok(r.rows_affected() == 1)
}

/// 按用户名查 (id, 密码哈希),供门户口令登录。
pub async fn find_user_by_username(pool: &Db, username: &str) -> anyhow::Result<Option<(Uuid, Option<String>)>> {
    let row = q!("SELECT id, password_hash FROM users WHERE username = ?")
        .bind(username)
        .fetch_optional(pool)
        .await?;
    match row {
        Some(r) => Ok(Some((Uuid::parse_str(r.get::<String, _>("id").as_str())?, r.get("password_hash")))),
        None => Ok(None),
    }
}

/// 按 id 查密码哈希(门户自助改密校验旧密码用);无哈希返回 None。
pub async fn get_user_password_hash(pool: &Db, id: Uuid) -> anyhow::Result<Option<String>> {
    let row = q!("SELECT password_hash FROM users WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(pool)
        .await?;
    Ok(row.and_then(|r| r.get::<Option<String>, _>("password_hash")))
}

pub async fn get_user(pool: &Db, id: Uuid) -> anyhow::Result<Option<UserRow>> {
    let sql = format!("SELECT {USER_COLS} FROM users WHERE id = ?");
    let row = q!(&sql)
        .bind(id.to_string())
        .fetch_optional(pool)
        .await?;
    row.map(|r| row_to_user(&r)).transpose()
}

// 旧的全量版保留(避免影响其它潜在调用方);当前列表接口走下方 *_page 分页版。
#[allow(dead_code)]
pub async fn list_users(pool: &Db) -> anyhow::Result<Vec<UserRow>> {
    let sql = format!("SELECT {USER_COLS} FROM users ORDER BY created_at DESC");
    let rows = q!(&sql).fetch_all(pool).await?;
    rows.iter().map(row_to_user).collect()
}

/// 分页版用户列表。q 非空时按 用户名/手机号/用户ID 模糊搜索(LOWER 匹配,SQLite/PG 通用)。
/// 返回(当前页, 总条数)。
pub async fn list_users_page(
    pool: &Db,
    limit: i64,
    offset: i64,
    q: Option<&str>,
) -> anyhow::Result<(Vec<UserRow>, i64)> {
    let kw = q
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", s.to_lowercase()));
    let where_sql = if kw.is_some() {
        " WHERE (LOWER(username) LIKE ? OR phone LIKE ? OR LOWER(id) LIKE ?)"
    } else {
        ""
    };
    let count_sql = format!("SELECT COUNT(*) AS c FROM users{where_sql}");
    let rows_sql = format!(
        "SELECT {USER_COLS}
         FROM users{where_sql} ORDER BY created_at DESC LIMIT ? OFFSET ?"
    );
    let total: i64 = match &kw {
        Some(p) => {
            q!(&count_sql)
                .bind(p)
                .bind(p)
                .bind(p)
                .fetch_one(pool)
                .await?
                .get("c")
        }
        None => q!(&count_sql).fetch_one(pool).await?.get("c"),
    };
    let rows = match &kw {
        Some(p) => {
            q!(&rows_sql)
                .bind(p)
                .bind(p)
                .bind(p)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await?
        }
        None => q!(&rows_sql).bind(limit).bind(offset).fetch_all(pool).await?,
    };
    Ok((rows.iter().map(row_to_user).collect::<anyhow::Result<_>>()?, total))
}

fn row_to_user(r: &sqlx::any::AnyRow) -> anyhow::Result<UserRow> {
    let initial_enc: Option<String> = r.try_get("initial_password").unwrap_or(None);
    let pw_changed: i64 = r.try_get::<Option<i64>, _>("password_changed").unwrap_or(Some(1)).unwrap_or(1);
    Ok(UserRow {
        id: Uuid::parse_str(r.get::<String, _>("id").as_str())?,
        username: r.try_get("username").unwrap_or(None),
        display_name: r.try_get("display_name").unwrap_or(None),
        email: r.try_get("email").unwrap_or(None),
        phone: r.get("phone"),
        status: r.get("status"),
        token_balance: r.get("token_balance"),
        token_used_total: r.get("token_used_total"),
        concurrency_limit: r.get("concurrency_limit"),
        bill_multiplier: r.try_get("bill_multiplier").unwrap_or(1.0),
        group_id: r.try_get::<Option<i64>, _>("group_id").unwrap_or(None),
        rpm_limit: r.try_get::<Option<i64>, _>("rpm_limit").unwrap_or(None),
        tpm_limit: r.try_get::<Option<i64>, _>("tpm_limit").unwrap_or(None),
        budget_daily_tokens: r.try_get::<Option<i64>, _>("budget_daily_tokens").unwrap_or(None),
        budget_monthly_tokens: r.try_get::<Option<i64>, _>("budget_monthly_tokens").unwrap_or(None),
        user_group_id: r.try_get::<Option<i64>, _>("user_group_id").unwrap_or(None),
        password_changed: pw_changed != 0,
        // password_changed=0 且密文存在才解密展示;已改密行 initial_password 已清空。
        initial_password: if pw_changed == 0 {
            dec_field(initial_enc)
        } else {
            None
        },
        source: r.try_get("source").unwrap_or(None),
        created_at: r.get("created_at"),
    })
}

pub async fn update_user(
    pool: &Db,
    id: Uuid,
    concurrency_limit: Option<i64>,
    status: Option<i64>,
    bill_multiplier: Option<f64>,
    rpm_limit: Option<i64>,
    tpm_limit: Option<i64>,
    budget_daily_tokens: Option<i64>,
    budget_monthly_tokens: Option<i64>,
    user_group_id: Option<i64>,
) -> anyhow::Result<()> {
    // 限额类字段:负值哨兵(-1)= 清除该显式限额,回落"继承用户组/全局默认"(bind NULL)。
    if let Some(cl) = concurrency_limit {
        q!("UPDATE users SET concurrency_limit = ? WHERE id = ?")
            .bind((cl >= 0).then_some(cl))
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    if let Some(st) = status {
        q!("UPDATE users SET status = ? WHERE id = ?")
            .bind(st)
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    if let Some(m) = bill_multiplier {
        q!("UPDATE users SET bill_multiplier = ? WHERE id = ?")
            .bind(m)
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    if let Some(rpm) = rpm_limit {
        q!("UPDATE users SET rpm_limit = ? WHERE id = ?")
            .bind((rpm >= 0).then_some(rpm))
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    if let Some(tpm) = tpm_limit {
        q!("UPDATE users SET tpm_limit = ? WHERE id = ?")
            .bind((tpm >= 0).then_some(tpm))
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    if let Some(d) = budget_daily_tokens {
        q!("UPDATE users SET budget_daily_tokens = ? WHERE id = ?")
            .bind((d >= 0).then_some(d))
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    if let Some(m) = budget_monthly_tokens {
        q!("UPDATE users SET budget_monthly_tokens = ? WHERE id = ?")
            .bind((m >= 0).then_some(m))
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    if let Some(ug) = user_group_id {
        q!("UPDATE users SET user_group_id = ? WHERE id = ?")
            .bind(ug)
            .bind(id.to_string())
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn add_tokens(pool: &Db, id: Uuid, delta: i64) -> anyhow::Result<()> {
    q!("UPDATE users SET token_balance = token_balance + ? WHERE id = ?")
        .bind(delta)
        .bind(id.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

/// 用户自主修改/重置密码后调用:标记已改密,清空初始密码(管理员不再可查看)。
pub async fn mark_password_changed(pool: &Db, id: Uuid) -> anyhow::Result<()> {
    q!("UPDATE users SET password_changed = 1, initial_password = NULL WHERE id = ?")
        .bind(id.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

/// 设置用户的用户组(None = 解挂,回落全局默认)。
pub async fn set_user_user_group(pool: &Db, id: Uuid, group_id: Option<i64>) -> anyhow::Result<()> {
    q!("UPDATE users SET user_group_id = ? WHERE id = ?")
        .bind(group_id)
        .bind(id.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

/// 列出某用户组内所有用户 id(组限额变更后同步内存用)。
pub async fn list_user_group_members(pool: &Db, group_id: i64) -> anyhow::Result<Vec<String>> {
    let rows = q!("SELECT id FROM users WHERE user_group_id = ?")
        .bind(group_id)
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().map(|r| r.get::<String, _>("id")).collect())
}

/// 管理员重置密码:写入新哈希,重置为"未改密"状态并存初始密码(可在后台再次查看)。
pub async fn admin_reset_password(
    pool: &Db,
    id: Uuid,
    password_hash: &str,
    initial_plain: &str,
) -> anyhow::Result<()> {
    q!("UPDATE users SET password_hash = ?, password_changed = 0, initial_password = ? WHERE id = ?")
        .bind(password_hash)
        .bind(enc_field(Some(initial_plain)))
        .bind(id.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

// ---- 用户组(限额模板):NULL=继承下层(全局默认),0=显式不限 ----

pub async fn list_user_groups(pool: &Db) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT g.id, g.name, g.max_concurrency, g.rpm_limit, g.tpm_limit, g.budget_daily_tokens, g.budget_monthly_tokens, g.default_plan_id, g.created_at, \
                (SELECT COUNT(*) FROM users u WHERE u.user_group_id = g.id) AS member_count
         FROM user_groups g ORDER BY g.id"
    )
    .fetch_all(pool)
    .await?;
    // 绑定的模型组(按 priority 升序 = 优先级从高到低),一次性查出后按用户组归拢。
    let binds = q!("SELECT user_group_id, group_id FROM user_group_model_groups ORDER BY user_group_id, priority")
        .fetch_all(pool)
        .await?;
    let mut bind_map: std::collections::HashMap<i64, Vec<i64>> = std::collections::HashMap::new();
    for b in binds {
        bind_map
            .entry(b.get::<i64, _>("user_group_id"))
            .or_default()
            .push(b.get::<i64, _>("group_id"));
    }
    // 绑定的套餐集合。
    let pbinds = q!("SELECT group_id, plan_id FROM user_group_plans ORDER BY group_id")
        .fetch_all(pool)
        .await?;
    let mut pbind_map: std::collections::HashMap<i64, Vec<String>> = std::collections::HashMap::new();
    for b in pbinds {
        pbind_map
            .entry(b.get::<i64, _>("group_id"))
            .or_default()
            .push(b.get::<String, _>("plan_id"));
    }
    Ok(rows
        .iter()
        .map(|r| {
            let id = r.get::<i64, _>("id");
            serde_json::json!({
                "id": id,
                "name": r.get::<String, _>("name"),
                "max_concurrency": r.try_get::<Option<i64>, _>("max_concurrency").unwrap_or(None),
                "rpm_limit": r.try_get::<Option<i64>, _>("rpm_limit").unwrap_or(None),
                "tpm_limit": r.try_get::<Option<i64>, _>("tpm_limit").unwrap_or(None),
                "budget_daily_tokens": r.try_get::<Option<i64>, _>("budget_daily_tokens").unwrap_or(None),
                "budget_monthly_tokens": r.try_get::<Option<i64>, _>("budget_monthly_tokens").unwrap_or(None),
                "default_plan_id": r.try_get::<Option<String>, _>("default_plan_id").unwrap_or(None),
                "plan_ids": pbind_map.get(&id).cloned().unwrap_or_default(),
                "member_count": r.try_get::<i64, _>("member_count").unwrap_or(0),
                "model_group_ids": bind_map.get(&id).cloned().unwrap_or_default(),
                "created_at": r.get::<String, _>("created_at"),
            })
        })
        .collect())
}

/// 覆盖式设置用户组绑定的模型组(有序:数组下标即优先级,0=最高)。
pub async fn set_user_group_model_groups(pool: &Db, user_group_id: i64, group_ids: &[i64]) -> anyhow::Result<()> {
    q!("DELETE FROM user_group_model_groups WHERE user_group_id = ?")
        .bind(user_group_id)
        .execute(pool)
        .await?;
    for (i, gid) in group_ids.iter().enumerate() {
        q!("INSERT INTO user_group_model_groups (user_group_id, group_id, priority, created_at) VALUES (?, ?, ?, ?)")
            .bind(user_group_id)
            .bind(gid)
            .bind(i as i64)
            .bind(now_iso())
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn user_group_exists(pool: &Db, id: i64) -> anyhow::Result<bool> {
    let row = q!("SELECT 1 AS ok FROM user_groups WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.is_some())
}

// ---------- 套餐(plans) ----------
pub async fn plan_exists(pool: &Db, id: &str) -> anyhow::Result<bool> {
    let row = q!("SELECT 1 AS ok FROM plans WHERE id = ?").bind(id).fetch_optional(pool).await?;
    Ok(row.is_some())
}

/// 覆盖式设置用户组绑定的套餐集合(可充值的套餐范围)。
pub async fn set_user_group_plans(pool: &Db, user_group_id: i64, plan_ids: &[String]) -> anyhow::Result<()> {
    q!("DELETE FROM user_group_plans WHERE group_id = ?")
        .bind(user_group_id)
        .execute(pool)
        .await?;
    for pid in plan_ids {
        q!("INSERT OR IGNORE INTO user_group_plans (group_id, plan_id) VALUES (?, ?)")
            .bind(user_group_id)
            .bind(pid)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// 某用户组显式绑定的可充值套餐 ID;空集合由调用方按兼容旧行为解释为不限制。
pub async fn list_user_group_plan_ids(pool: &Db, group_id: i64) -> anyhow::Result<Vec<String>> {
    Ok(q!("SELECT plan_id FROM user_group_plans WHERE group_id = ? ORDER BY plan_id")
        .bind(group_id)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|r| r.get::<String, _>("plan_id"))
        .collect())
}

/// 设置用户组默认套餐(注册/入组自动发放);None = 清除。
pub async fn set_group_default_plan(pool: &Db, user_group_id: i64, plan_id: Option<&str>) -> anyhow::Result<()> {
    q!("UPDATE user_groups SET default_plan_id = ? WHERE id = ?")
        .bind(plan_id)
        .bind(user_group_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 套餐列表(含每档已发放人数,便于管理端展示)。
pub async fn list_plans(pool: &Db) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT p.id, p.name, p.token_quota, p.validity_days, p.price_cents, p.description, p.enabled, p.created_at, \
                p.reset_period, p.purchase_limit, p.upgrade_user_group_id, p.downgrade_user_group_id, \
                (SELECT COUNT(*) FROM user_group_plans gp WHERE gp.plan_id = p.id) AS group_count, \
                (SELECT COUNT(*) FROM user_plan_quota q WHERE q.plan_id = p.id) AS issued_count
         FROM plans p ORDER BY p.created_at DESC"
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "id": r.get::<String, _>("id"),
                "name": r.get::<String, _>("name"),
                "token_quota": r.get::<i64, _>("token_quota"),
                "validity_days": r.get::<i64, _>("validity_days"),
                "price_cents": r.get::<i64, _>("price_cents"),
                "description": r.get::<String, _>("description"),
                "enabled": r.get::<i64, _>("enabled") != 0,
                "reset_period": r.try_get::<String, _>("reset_period").unwrap_or_else(|_| "none".into()),
                "purchase_limit": r.try_get::<i64, _>("purchase_limit").unwrap_or(0),
                "upgrade_user_group_id": r.try_get::<Option<i64>, _>("upgrade_user_group_id").ok().flatten(),
                "downgrade_user_group_id": r.try_get::<Option<i64>, _>("downgrade_user_group_id").ok().flatten(),
                "group_count": r.get::<i64, _>("group_count"),
                "issued_count": r.get::<i64, _>("issued_count"),
                "created_at": r.get::<String, _>("created_at"),
            })
        })
        .collect())
}

/// 新建套餐,返回完整行。reset_period ∈ none|daily|weekly|monthly(none=一次性额度)。
#[allow(clippy::too_many_arguments)]
pub async fn create_plan(
    pool: &Db,
    name: &str,
    token_quota: i64,
    validity_days: i64,
    price_cents: i64,
    description: &str,
    reset_period: &str,
    purchase_limit: i64,
    upgrade_user_group_id: Option<i64>,
    downgrade_user_group_id: Option<i64>,
) -> anyhow::Result<serde_json::Value> {
    let id = uuid::Uuid::new_v4().to_string();
    q!("INSERT INTO plans (id, name, token_quota, validity_days, price_cents, description, enabled, reset_period, purchase_limit, upgrade_user_group_id, downgrade_user_group_id, created_at) VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?)")
        .bind(&id)
        .bind(name)
        .bind(token_quota)
        .bind(validity_days)
        .bind(price_cents)
        .bind(description)
        .bind(reset_period)
        .bind(purchase_limit)
        .bind(upgrade_user_group_id)
        .bind(downgrade_user_group_id)
        .bind(now_iso())
        .execute(pool)
        .await?;
    Ok(serde_json::json!({
        "id": id, "name": name, "token_quota": token_quota,
        "validity_days": validity_days, "price_cents": price_cents,
        "description": description, "enabled": true,
        "reset_period": reset_period, "purchase_limit": purchase_limit,
        "upgrade_user_group_id": upgrade_user_group_id,
        "downgrade_user_group_id": downgrade_user_group_id,
    }))
}

/// 更新套餐(全量字段);返回是否存在。
#[allow(clippy::too_many_arguments)]
pub async fn update_plan(
    pool: &Db,
    id: &str,
    name: &str,
    token_quota: i64,
    validity_days: i64,
    price_cents: i64,
    description: &str,
    enabled: bool,
    reset_period: &str,
    purchase_limit: i64,
    upgrade_user_group_id: Option<i64>,
    downgrade_user_group_id: Option<i64>,
) -> anyhow::Result<bool> {
    let r = q!("UPDATE plans SET name = ?, token_quota = ?, validity_days = ?, price_cents = ?, description = ?, enabled = ?, reset_period = ?, purchase_limit = ?, upgrade_user_group_id = ?, downgrade_user_group_id = ? WHERE id = ?")
        .bind(name)
        .bind(token_quota)
        .bind(validity_days)
        .bind(price_cents)
        .bind(description)
        .bind(enabled as i64)
        .bind(reset_period)
        .bind(purchase_limit)
        .bind(upgrade_user_group_id)
        .bind(downgrade_user_group_id)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// 删除套餐并清理组绑定与默认引用;已发放的余量桶保留(存量用户不受影响)。
pub async fn delete_plan(pool: &Db, id: &str) -> anyhow::Result<()> {
    q!("DELETE FROM user_group_plans WHERE plan_id = ?").bind(id).execute(pool).await?;
    q!("UPDATE user_groups SET default_plan_id = NULL WHERE default_plan_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    q!("DELETE FROM plans WHERE id = ?").bind(id).execute(pool).await?;
    Ok(())
}

/// 用户已获取某套餐的次数(含已过期桶;购买上限预检用)。
pub async fn user_plan_purchase_count(pool: &Db, user_id: Uuid, plan_id: &str) -> anyhow::Result<i64> {
    Ok(q!("SELECT COUNT(*) AS n FROM user_plan_quota WHERE user_id = ? AND plan_id = ?")
        .bind(user_id.to_string())
        .bind(plan_id)
        .fetch_one(pool)
        .await?
        .get::<i64, _>("n"))
}

/// 重置周期 → 秒数(monthly 以固定 30 天近似,与 validity_days 的天口径保持一致)。
pub fn reset_period_secs(period: &str) -> i64 {
    match period {
        "daily" => 86400,
        "weekly" => 604800,
        "monthly" => 2592000,
        _ => 0,
    }
}

/// 给用户发放一个套餐余量桶(充值/系统发放)。
/// `enforce_limit`: 是否校验购买上限(true = 门户购买/自助充值路径;管理端手动发放传 false)。
/// 周期重置套餐:桶上记 plan_quota/next_reset_at/period_secs,扣费路径惰性重置(见 state::deduct)。
/// 升级分组:套餐配置了 upgrade_user_group_id 时,发放成功后把用户切到该用户组(返回 upgraded_group_id)。
pub async fn grant_plan_quota(pool: &Db, user_id: Uuid, plan_id: &str, source: &str, enforce_limit: bool) -> anyhow::Result<serde_json::Value> {
    let row = q!("SELECT name, token_quota, validity_days, price_cents, enabled, reset_period, purchase_limit, upgrade_user_group_id FROM plans WHERE id = ?")
        .bind(plan_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("plan not found"))?;
    let enabled: i64 = row.get("enabled");
    if enabled == 0 {
        anyhow::bail!("套餐已停用");
    }
    // 购买上限:同一用户累计获取该套餐的桶数(含已过期)达到上限则拒绝。
    let purchase_limit: i64 = row.try_get("purchase_limit").unwrap_or(0);
    let price_cents: i64 = row.try_get("price_cents").unwrap_or(0);
    // 免费套餐只能领取一次。默认注册发放也占用同一个 claim_key,因此注册时已自动
    // 发过免费套餐的用户不能再从门户重复领取。手动后台发放(recharge)不受此限。
    let free_once = price_cents <= 0 && matches!(source, "free" | "grant");
    let effective_limit = if free_once { 1 } else { purchase_limit };
    if enforce_limit && effective_limit > 0 {
        let count = q!("SELECT COUNT(*) AS n FROM user_plan_quota WHERE user_id = ? AND plan_id = ?")
            .bind(user_id.to_string())
            .bind(plan_id)
            .fetch_one(pool)
            .await?
            .get::<i64, _>("n");
        if count >= effective_limit {
            if free_once {
                anyhow::bail!("该免费套餐每位用户仅可领取一次");
            }
            anyhow::bail!("已达到该套餐的购买上限({effective_limit} 次)");
        }
    }
    let quota: i64 = row.get("token_quota");
    let days: i64 = row.get("validity_days");
    let period: String = row.try_get("reset_period").unwrap_or_else(|_| "none".into());
    let period_secs = reset_period_secs(&period);
    let now = now_secs();
    let bucket_id = uuid::Uuid::new_v4().to_string();
    let expires_at = now + days.max(1) * 86400;
    let next_reset_at = if period_secs > 0 { now + period_secs } else { 0 };
    let claim_key = if free_once { Some("free_once") } else { None };
    let inserted = q!("INSERT INTO user_plan_quota (id, user_id, plan_id, remaining_tokens, expires_at, source, created_at, plan_quota, next_reset_at, period_secs, claim_key) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(&bucket_id)
        .bind(user_id.to_string())
        .bind(plan_id)
        .bind(quota)
        .bind(expires_at)
        .bind(source)
        .bind(now)
        .bind(quota)
        .bind(next_reset_at)
        .bind(period_secs)
        .bind(claim_key)
        .execute(pool)
        .await;
    if let Err(e) = inserted {
        if free_once {
            anyhow::bail!("该免费套餐每位用户仅可领取一次");
        }
        return Err(e.into());
    }
    // 升级分组:配置了目标用户组且与当前不同时切换(DB),内存侧由调用方同步。
    let upgrade_group: Option<i64> = row.try_get("upgrade_user_group_id").ok().flatten();
    let mut upgraded_group: Option<i64> = None;
    if let Some(gid) = upgrade_group {
        if gid > 0 {
            let cur = q!("SELECT COALESCE(user_group_id, 0) AS g FROM users WHERE id = ?")
                .bind(user_id.to_string())
                .fetch_optional(pool)
                .await?
                .map(|r| r.get::<i64, _>("g"))
                .unwrap_or(0);
            if cur != gid {
                q!("UPDATE users SET user_group_id = ? WHERE id = ?")
                    .bind(gid)
                    .bind(user_id.to_string())
                    .execute(pool)
                    .await?;
                upgraded_group = Some(gid);
            }
        }
    }
    Ok(serde_json::json!({
        "id": bucket_id, "user_id": user_id, "plan_id": plan_id,
        "plan_name": row.get::<String, _>("name"),
        "remaining_tokens": quota, "expires_at": expires_at, "source": source,
        "plan_quota": quota, "next_reset_at": next_reset_at, "period_secs": period_secs,
        "free_once": free_once,
        "upgraded_group_id": upgraded_group,
    }))
}

// ======================== 支付订单(渠道无关) ========================

/// 一条支付订单。
///
/// `id` 直接用渠道侧单号(支付宝 `out_trade_no`、一人付 `idempotency_key`),
/// 回调到达时可以免映射直接反查。金额与额度在下单时由套餐快照写入,回调侧只信任库里的值,
/// 不信任回调报文中携带的金额。
#[derive(Debug, Clone)]
pub struct PaymentOrderRow {
    pub id: String,
    pub provider: String,
    pub user_id: String,
    pub plan_id: Option<String>,
    pub tokens: i64,
    pub amount_cents: i64,
    /// pending = 待支付;paid = 已发货;failed = 终态失败。
    pub status: String,
    pub trade_no: Option<String>,
    pub created_at: i64,
    pub paid_at: Option<i64>,
}

/// 下单落库。**必须在返回 pay_url 给前端之前完成**,
/// 否则回调可能先于订单记录到达,导致验签通过却查不到订单、用户付了钱拿不到额度。
pub async fn create_payment_order(pool: &Db, row: &PaymentOrderRow) -> anyhow::Result<()> {
    q!("INSERT INTO payment_orders \
        (id, provider, user_id, plan_id, tokens, amount_cents, status, trade_no, created_at, paid_at) \
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(&row.id)
        .bind(&row.provider)
        .bind(&row.user_id)
        .bind(&row.plan_id)
        .bind(row.tokens)
        .bind(row.amount_cents)
        .bind(&row.status)
        .bind(&row.trade_no)
        .bind(row.created_at)
        .bind(row.paid_at)
        .execute(pool)
        .await?;
    Ok(())
}

/// 按渠道单号查订单。
pub async fn get_payment_order(pool: &Db, id: &str) -> anyhow::Result<Option<PaymentOrderRow>> {
    let row = q!(
        "SELECT id, provider, user_id, plan_id, tokens, amount_cents, status, trade_no, created_at, paid_at \
         FROM payment_orders WHERE id = ?"
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| PaymentOrderRow {
        id: r.get::<String, _>("id"),
        provider: r.get::<String, _>("provider"),
        user_id: r.get::<String, _>("user_id"),
        plan_id: r.try_get::<Option<String>, _>("plan_id").ok().flatten(),
        tokens: r.try_get("tokens").unwrap_or(0),
        amount_cents: r.try_get("amount_cents").unwrap_or(0),
        status: r.get::<String, _>("status"),
        trade_no: r.try_get::<Option<String>, _>("trade_no").ok().flatten(),
        created_at: r.try_get("created_at").unwrap_or(0),
        paid_at: r.try_get::<Option<i64>, _>("paid_at").ok().flatten(),
    }))
}

/// 原子地把 pending 订单置为 paid。
///
/// 返回 `true` 表示**本次调用**完成了状态迁移,调用方才允许发货;`false` 表示订单不存在、
/// 或已不是 pending(重复投递、或已发过货)。
///
/// 这是整套支付链路的**幂等闸门**:渠道回调必然重复投递(支付宝 25 小时内最多 8 次),
/// 没有它,一次付款会被重复发放额度。做法是带 status 条件的 UPDATE + 影响行数判断,
/// 由数据库保证并发下只有一个调用方能拿到 true。
pub async fn mark_payment_order_paid(
    pool: &Db,
    id: &str,
    trade_no: Option<&str>,
) -> anyhow::Result<bool> {
    let now = now_secs();
    let res = q!(
        "UPDATE payment_orders SET status = 'paid', trade_no = ?, paid_at = ? \
         WHERE id = ? AND status = 'pending'"
    )
    .bind(trade_no)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// 列出支付订单(倒序)。`status` 为空则不过滤。
///
/// 存在的意义是可观测性:回调发货失败时订单会被留在 `pending`(等重投)或 `failed`
/// (业务性失败),**这些都是"用户已经付了钱"的状态**。没有列表入口,运维就看不见它们,
/// 只能等用户来投诉。
pub async fn list_payment_orders(
    pool: &Db,
    status: Option<&str>,
    limit: i64,
) -> anyhow::Result<Vec<PaymentOrderRow>> {
    let limit = limit.clamp(1, 500);
    let rows = match status.map(str::trim).filter(|s| !s.is_empty()) {
        Some(st) => {
            q!("SELECT id, provider, user_id, plan_id, tokens, amount_cents, status, trade_no, \
                created_at, paid_at FROM payment_orders WHERE status = ? \
                ORDER BY created_at DESC LIMIT ?")
            .bind(st)
            .bind(limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            q!("SELECT id, provider, user_id, plan_id, tokens, amount_cents, status, trade_no, \
                created_at, paid_at FROM payment_orders ORDER BY created_at DESC LIMIT ?")
            .bind(limit)
            .fetch_all(pool)
            .await?
        }
    };
    Ok(rows
        .iter()
        .map(|r| PaymentOrderRow {
            id: r.get::<String, _>("id"),
            provider: r.get::<String, _>("provider"),
            user_id: r.get::<String, _>("user_id"),
            plan_id: r.try_get::<Option<String>, _>("plan_id").ok().flatten(),
            tokens: r.try_get("tokens").unwrap_or(0),
            amount_cents: r.try_get("amount_cents").unwrap_or(0),
            status: r.get::<String, _>("status"),
            trade_no: r.try_get::<Option<String>, _>("trade_no").ok().flatten(),
            created_at: r.try_get("created_at").unwrap_or(0),
            paid_at: r.try_get::<Option<i64>, _>("paid_at").ok().flatten(),
        })
        .collect())
}

/// 列出某用户的支付订单(倒序),供门户「我的订单」。
///
/// 支付成功但额度没到账时,用户唯一能提供的排查线索就是订单号,所以这个入口不能缺;
/// 也便于用户自己对账(金额、状态、下单时间)。
pub async fn list_payment_orders_by_user(
    pool: &Db,
    user_id: &str,
    limit: i64,
) -> anyhow::Result<Vec<PaymentOrderRow>> {
    let limit = limit.clamp(1, 100);
    let rows = q!(
        "SELECT id, provider, user_id, plan_id, tokens, amount_cents, status, trade_no, created_at, paid_at \
         FROM payment_orders WHERE user_id = ? ORDER BY created_at DESC LIMIT ?"
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| PaymentOrderRow {
            id: r.get::<String, _>("id"),
            provider: r.get::<String, _>("provider"),
            user_id: r.get::<String, _>("user_id"),
            plan_id: r.try_get::<Option<String>, _>("plan_id").ok().flatten(),
            tokens: r.try_get("tokens").unwrap_or(0),
            amount_cents: r.try_get("amount_cents").unwrap_or(0),
            status: r.get::<String, _>("status"),
            trade_no: r.try_get::<Option<String>, _>("trade_no").ok().flatten(),
            created_at: r.try_get("created_at").unwrap_or(0),
            paid_at: r.try_get::<Option<i64>, _>("paid_at").ok().flatten(),
        })
        .collect())
}

/// 取该用户最近一条待支付订单。
///
/// 用于渠道回调**只带用户、不带单号**的情形(一人付的权益事件主体是用户而非订单)。
/// 取最近一条而非任意一条:用户连续下单时,先付的通常是最后一单。
pub async fn latest_pending_payment_order(
    pool: &Db,
    user_id: &str,
) -> anyhow::Result<Option<PaymentOrderRow>> {
    let row = q!(
        "SELECT id, provider, user_id, plan_id, tokens, amount_cents, status, trade_no, created_at, paid_at \
         FROM payment_orders WHERE user_id = ? AND status = 'pending' ORDER BY created_at DESC LIMIT 1"
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    Ok(Some(PaymentOrderRow {
        id: r.get::<String, _>("id"),
        provider: r.get::<String, _>("provider"),
        user_id: r.get::<String, _>("user_id"),
        plan_id: r.try_get::<Option<String>, _>("plan_id").ok().flatten(),
        tokens: r.try_get("tokens").unwrap_or(0),
        amount_cents: r.try_get("amount_cents").unwrap_or(0),
        status: r.get::<String, _>("status"),
        trade_no: r.try_get::<Option<String>, _>("trade_no").ok().flatten(),
        created_at: r.try_get("created_at").unwrap_or(0),
        paid_at: r.try_get::<Option<i64>, _>("paid_at").ok().flatten(),
    }))
}

/// 把订单置为终态失败(如套餐下架、发放失败),避免悬挂的 pending 订单被后续回调误发货。
pub async fn mark_payment_order_failed(pool: &Db, id: &str, trade_no: Option<&str>) -> anyhow::Result<()> {
    q!("UPDATE payment_orders SET status = 'failed', trade_no = ? WHERE id = ? AND status = 'pending'")
        .bind(trade_no)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 发货失败时把订单**退回 pending**,让渠道重投时重新发货。
///
/// 存在的理由:发货前必须先把订单置为 paid(否则并发回调会重复发货),但置位后
/// 若发放失败,订单就卡在"已付款未到账"。退回 pending 能把这种订单重新暴露给
/// 下一次重试,而不是永久丢失。仅用于**可重试的临时故障**;业务性失败
/// (套餐下架、超出购买上限)应走 [`mark_payment_order_failed`],避免无限重投。
pub async fn revert_payment_order_to_pending(pool: &Db, id: &str) -> anyhow::Result<()> {
    q!("UPDATE payment_orders SET status = 'pending', paid_at = NULL, trade_no = NULL WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 套餐到期降级:扫描已过期桶,若套餐配置了降级组、用户当前组 == 该套餐的升级组
/// (即确实由该套餐升上去),且用户不再持有该套餐的任何未过期桶 → 降级到降级组。
/// 返回被降级的 (user_id, 新用户组) 列表,供调用方同步内存态。
pub async fn downgrade_expired_plans(pool: &Db) -> anyhow::Result<Vec<(Uuid, i64)>> {
    let rows = q!(
        "SELECT p.upgrade_user_group_id AS up_gid, p.downgrade_user_group_id AS down_gid, q.user_id
         FROM user_plan_quota q JOIN plans p ON p.id = q.plan_id
         WHERE q.expires_at <= ? AND p.downgrade_user_group_id IS NOT NULL
           AND p.downgrade_user_group_id > 0 AND p.upgrade_user_group_id IS NOT NULL",
    )
    .bind(now_secs())
    .fetch_all(pool)
    .await?;
    let mut out: Vec<(Uuid, i64)> = Vec::new();
    for r in rows {
        let up_gid: i64 = r.get("up_gid");
        let down_gid: i64 = r.get("down_gid");
        let uid_str: String = r.get("user_id");
        let Ok(uid) = Uuid::parse_str(&uid_str) else { continue };
        // 用户当前组必须等于升级组(说明仍被该套餐类型托举),否则不动。
        let cur = q!("SELECT COALESCE(user_group_id, 0) AS g FROM users WHERE id = ?")
            .bind(&uid_str)
            .fetch_optional(pool)
            .await?
            .map(|x| x.get::<i64, _>("g"))
            .unwrap_or(0);
        if cur != up_gid {
            continue;
        }
        // 该用户还持有该套餐(或任何配置了同一升级组)的未过期桶 → 仍在有效期内,不降。
        let active = q!(
            "SELECT COUNT(*) AS n FROM user_plan_quota q JOIN plans p ON p.id = q.plan_id
             WHERE q.user_id = ? AND q.expires_at > ? AND p.upgrade_user_group_id = ?"
        )
        .bind(&uid_str)
        .bind(now_secs())
        .bind(up_gid)
        .fetch_one(pool)
        .await?
        .get::<i64, _>("n");
        if active > 0 {
            continue;
        }
        q!("UPDATE users SET user_group_id = ? WHERE id = ?")
            .bind(down_gid)
            .bind(&uid_str)
            .execute(pool)
            .await?;
        out.push((uid, down_gid));
    }
    Ok(out)
}

/// 用户当前持有的套餐余量桶(含套餐名;过期桶也返回,前端标灰)。
pub async fn list_user_plan_quota(pool: &Db, user_id: Uuid) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT q.id, q.plan_id, p.name AS plan_name, q.remaining_tokens, q.expires_at, q.source, q.created_at
         FROM user_plan_quota q LEFT JOIN plans p ON p.id = q.plan_id
         WHERE q.user_id = ? ORDER BY q.expires_at ASC"
    )
    .bind(user_id.to_string())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "id": r.get::<String, _>("id"),
                "plan_id": r.get::<String, _>("plan_id"),
                "plan_name": r.try_get::<Option<String>, _>("plan_name").ok().flatten().unwrap_or_else(|| "已删除套餐".into()),
                "remaining_tokens": r.get::<i64, _>("remaining_tokens"),
                "expires_at": r.get::<i64, _>("expires_at"),
                "source": r.get::<String, _>("source"),
                "created_at": r.get::<i64, _>("created_at"),
            })
        })
        .collect())
}

/// 把内存中变动的套餐余量桶批量落库(随余额 flush 同批执行)。
pub async fn flush_plan_buckets(pool: &Db, buckets: &[crate::state::PlanBucket]) -> anyhow::Result<()> {
    for b in buckets {
        q!("UPDATE user_plan_quota SET remaining_tokens = ?, next_reset_at = ? WHERE id = ?")
            .bind(b.remaining_tokens)
            .bind(b.next_reset_at)
            .bind(&b.id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// 用户组行(内存限额同步用)。
pub struct UserGroupRow {
    pub id: i64,
    pub name: String,
    pub max_concurrency: Option<i64>,
    pub rpm_limit: Option<i64>,
    pub tpm_limit: Option<i64>,
    pub budget_daily: Option<i64>,
    pub budget_monthly: Option<i64>,
    /// 默认套餐 id(注册/入组自动发放)。
    pub default_plan_id: Option<String>,
}

pub async fn get_user_group(pool: &Db, id: i64) -> anyhow::Result<Option<UserGroupRow>> {
    let row = q!(
        "SELECT id, name, max_concurrency, rpm_limit, tpm_limit, budget_daily_tokens, budget_monthly_tokens, default_plan_id FROM user_groups WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| UserGroupRow {
        id: r.get("id"),
        name: r.get("name"),
        max_concurrency: r.try_get("max_concurrency").unwrap_or(None),
        rpm_limit: r.try_get("rpm_limit").unwrap_or(None),
        tpm_limit: r.try_get("tpm_limit").unwrap_or(None),
        budget_daily: r.try_get("budget_daily_tokens").unwrap_or(None),
        budget_monthly: r.try_get("budget_monthly_tokens").unwrap_or(None),
        default_plan_id: r.try_get("default_plan_id").unwrap_or(None),
    }))
}

pub async fn create_user_group(
    pool: &Db,
    name: &str,
    max_concurrency: Option<i64>,
    rpm_limit: Option<i64>,
    tpm_limit: Option<i64>,
    budget_daily: Option<i64>,
    budget_monthly: Option<i64>,
) -> anyhow::Result<i64> {
    let r = q!(
        "INSERT INTO user_groups (name, max_concurrency, rpm_limit, tpm_limit, budget_daily_tokens, budget_monthly_tokens, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(max_concurrency)
    .bind(rpm_limit)
    .bind(tpm_limit)
    .bind(budget_daily)
    .bind(budget_monthly)
    .bind(now_iso())
    .fetch_one(pool)
    .await?;
    Ok(r.get("id"))
}

#[allow(clippy::too_many_arguments)]
pub async fn update_user_group(
    pool: &Db,
    id: i64,
    name: &str,
    max_concurrency: Option<i64>,
    rpm_limit: Option<i64>,
    tpm_limit: Option<i64>,
    budget_daily: Option<i64>,
    budget_monthly: Option<i64>,
) -> anyhow::Result<()> {
    q!(
        "UPDATE user_groups SET name = ?, max_concurrency = ?, rpm_limit = ?, tpm_limit = ?, budget_daily_tokens = ?, budget_monthly_tokens = ? WHERE id = ?",
    )
    .bind(name)
    .bind(max_concurrency)
    .bind(rpm_limit)
    .bind(tpm_limit)
    .bind(budget_daily)
    .bind(budget_monthly)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 删除用户组;组内用户自动解挂(user_group_id=NULL,回落全局默认),绑定一并清除。
pub async fn delete_user_group(pool: &Db, id: i64) -> anyhow::Result<()> {
    q!("UPDATE users SET user_group_id = NULL WHERE user_group_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    q!("DELETE FROM user_group_model_groups WHERE user_group_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    q!("DELETE FROM user_groups WHERE id = ?").bind(id).execute(pool).await?;
    Ok(())
}

// ---- 管理员专属 API Key(管理面脚本/自动化;明文仅创建时返回一次) ----

pub const ADMIN_KEY_PREFIX: &str = "relay_adm_";
/// 管理密钥数量上限(防滥用)。
pub const ADMIN_KEY_CAP: usize = 10;

pub async fn count_admin_keys(pool: &Db) -> anyhow::Result<i64> {
    let c: i64 = q!("SELECT COUNT(*) AS c FROM admin_keys WHERE revoked = 0")
        .fetch_one(pool)
        .await?
        .get("c");
    Ok(c)
}

/// 创建管理密钥:明文仅在调用方响应中返回一次;库存 sha256。
/// 返回 (id, 明文, 掩码前缀)。
pub async fn create_admin_key(pool: &Db, name: &str) -> anyhow::Result<(i64, String, String)> {
    let plain = gen_admin_key_plain();
    let hash = hash_key(&plain);
    let prefix = plain.chars().take(14).collect::<String>();
    let r = q!(
        "INSERT INTO admin_keys (name, key_hash, key_prefix, created_at) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(&hash)
    .bind(&prefix)
    .bind(now_iso())
    .fetch_one(pool)
    .await?;
    Ok((r.get("id"), plain, prefix))
}

fn gen_admin_key_plain() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{ADMIN_KEY_PREFIX}{hex}")
}

/// 列出管理密钥(不含哈希)。
pub async fn list_admin_keys(pool: &Db) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT id, name, key_prefix, revoked, last_used_at, created_at FROM admin_keys ORDER BY id DESC"
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "id": r.get::<i64, _>("id"),
                "name": r.get::<String, _>("name"),
                "key_prefix": r.get::<String, _>("key_prefix"),
                "revoked": r.get::<i64, _>("revoked") != 0,
                "last_used_at": r.try_get::<Option<String>, _>("last_used_at").unwrap_or(None),
                "created_at": r.get::<String, _>("created_at"),
            })
        })
        .collect())
}

/// 按哈希校验管理密钥,命中返回 (id, name)。
pub async fn find_admin_key(pool: &Db, key_hash: &str) -> anyhow::Result<Option<(i64, String)>> {
    let row = q!("SELECT id, name FROM admin_keys WHERE key_hash = ? AND revoked = 0")
        .bind(key_hash)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| (r.get("id"), r.get("name"))))
}

pub async fn touch_admin_key(pool: &Db, id: i64) {
    let _ = q!("UPDATE admin_keys SET last_used_at = ? WHERE id = ?")
        .bind(now_iso())
        .bind(id)
        .execute(pool)
        .await;
}

pub async fn revoke_admin_key(pool: &Db, id: i64) -> anyhow::Result<()> {
    q!("UPDATE admin_keys SET revoked = 1 WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---- 奖励任务(后台可配置)----

/// 审核 / 申领校验所需的任务字段。
pub struct RewardTaskRow {
    pub id: i64,
    pub evidence_type: String,
    pub variable: bool,
    pub reward_tokens: i64,
    pub enabled: bool,
}

fn task_row_json(r: &sqlx::any::AnyRow) -> serde_json::Value {
    serde_json::json!({
        "id": r.get::<i64,_>("id"),
        "title": r.get::<String,_>("title"),
        "description": r.get::<Option<String>,_>("description"),
        "evidence_type": r.get::<String,_>("evidence_type"),
        "variable": r.get::<i64,_>("variable") != 0,
        "reward_tokens": r.get::<i64,_>("reward_tokens"),
        "reward_min": r.get::<i64,_>("reward_min"),
        "reward_max": r.get::<i64,_>("reward_max"),
        "link_url": r.get::<Option<String>,_>("link_url"),
        "enabled": r.get::<i64,_>("enabled") != 0,
        "sort": r.get::<i64,_>("sort"),
    })
}

/// 列出奖励任务;`enabled_only` 时仅取启用的(门户用)。
pub async fn list_reward_tasks(pool: &Db, enabled_only: bool) -> anyhow::Result<Vec<serde_json::Value>> {
    let sql = if enabled_only {
        "SELECT id, title, description, evidence_type, variable, reward_tokens, reward_min, reward_max, link_url, enabled, sort
         FROM reward_tasks WHERE enabled <> 0 ORDER BY sort, id"
    } else {
        "SELECT id, title, description, evidence_type, variable, reward_tokens, reward_min, reward_max, link_url, enabled, sort
         FROM reward_tasks ORDER BY sort, id"
    };
    let rows = q!(sql).fetch_all(pool).await?;
    Ok(rows.iter().map(task_row_json).collect())
}

pub async fn get_reward_task(pool: &Db, id: i64) -> anyhow::Result<Option<RewardTaskRow>> {
    let row = q!(
        "SELECT id, evidence_type, variable, reward_tokens, enabled FROM reward_tasks WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| RewardTaskRow {
        id: r.get("id"),
        evidence_type: r.get("evidence_type"),
        variable: r.get::<i64, _>("variable") != 0,
        reward_tokens: r.get("reward_tokens"),
        enabled: r.get::<i64, _>("enabled") != 0,
    }))
}

#[allow(clippy::too_many_arguments)]
pub async fn create_reward_task(
    pool: &Db,
    title: &str,
    description: Option<&str>,
    evidence_type: &str,
    variable: bool,
    reward_tokens: i64,
    reward_min: i64,
    reward_max: i64,
    link_url: Option<&str>,
    enabled: bool,
    sort: i64,
) -> anyhow::Result<i64> {
    let r = q!(
        "INSERT INTO reward_tasks (title, description, evidence_type, variable, reward_tokens, reward_min, reward_max, link_url, enabled, sort, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(title)
    .bind(description)
    .bind(evidence_type)
    .bind(variable as i64)
    .bind(reward_tokens)
    .bind(reward_min)
    .bind(reward_max)
    .bind(link_url)
    .bind(enabled as i64)
    .bind(sort)
    .bind(now_iso())
    .fetch_one(pool)
    .await?;
    Ok(r.get::<i64, _>("id"))
}

#[allow(clippy::too_many_arguments)]
pub async fn update_reward_task(
    pool: &Db,
    id: i64,
    title: &str,
    description: Option<&str>,
    evidence_type: &str,
    variable: bool,
    reward_tokens: i64,
    reward_min: i64,
    reward_max: i64,
    link_url: Option<&str>,
    enabled: bool,
    sort: i64,
) -> anyhow::Result<()> {
    q!(
        "UPDATE reward_tasks SET title = ?, description = ?, evidence_type = ?, variable = ?, reward_tokens = ?, reward_min = ?, reward_max = ?, link_url = ?, enabled = ?, sort = ? WHERE id = ?",
    )
    .bind(title)
    .bind(description)
    .bind(evidence_type)
    .bind(variable as i64)
    .bind(reward_tokens)
    .bind(reward_min)
    .bind(reward_max)
    .bind(link_url)
    .bind(enabled as i64)
    .bind(sort)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_reward_task(pool: &Db, id: i64) -> anyhow::Result<()> {
    q!("DELETE FROM reward_tasks WHERE id = ?").bind(id).execute(pool).await?;
    Ok(())
}

/// 首次启动播种 default 组体系(幂等,已有任何组时不做改动):
/// - 模型组空 → 建「default」并激活;已有组但无激活组 → 激活第一个(落地 P1-4);
/// - 用户组空 → 建「default」(五项限额全 NULL=继承全局)。
pub async fn seed_default_groups_if_empty(pool: &Db) -> anyhow::Result<()> {
    // 模型组
    let c: i64 = q!("SELECT COUNT(*) AS c FROM model_groups").fetch_one(pool).await?.get("c");
    if c == 0 {
        q!("INSERT INTO model_groups (name, is_active, created_at) VALUES ('default', 1, ?)")
            .bind(now_iso())
            .execute(pool)
            .await?;
        tracing::info!("seeded default model group");
    } else {
        let active: i64 = q!("SELECT COUNT(*) AS c FROM model_groups WHERE is_active = 1")
            .fetch_one(pool)
            .await?
            .get("c");
        if active == 0 {
            q!("UPDATE model_groups SET is_active = 1 WHERE id = (SELECT MIN(id) FROM model_groups)")
                .execute(pool)
                .await?;
            tracing::info!("no active model group, activated the first one");
        }
    }
    // 用户组
    let c: i64 = q!("SELECT COUNT(*) AS c FROM user_groups").fetch_one(pool).await?.get("c");
    if c == 0 {
        create_user_group(pool, "default", None, None, None, None, None).await?;
        tracing::info!("seeded default user group");
    }
    Ok(())
}

/// default 用户组 id(不存在 = None)。注册/管理员建号默认挂组用。
pub async fn default_user_group_id(pool: &Db) -> anyhow::Result<Option<i64>> {
    let row = q!("SELECT id FROM user_groups WHERE name = 'default'")
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.get("id")))
}

/// 首次启动:若无任务,播种 3 个默认任务(star / issue / 提建议)。
/// 仅作为开箱即用的示例,之后由管理员在后台增删改。
pub async fn seed_reward_tasks_if_empty(pool: &Db) -> anyhow::Result<()> {
    let c: i64 = q!("SELECT COUNT(*) AS c FROM reward_tasks").fetch_one(pool).await?.get("c");
    if c > 0 {
        return Ok(());
    }
    let repo = "https://github.com/stoneaigc/Relay";
    create_reward_task(
        pool,
        "给 Relay 点 Star",
        Some("为项目点亮 GitHub Star,上传 star 后的截图即可申领。"),
        "screenshot",
        false,
        5_000_000,
        0,
        0,
        Some(repo),
        true,
        1,
    )
    .await?;
    create_reward_task(
        pool,
        "使用 Relay 并提交 Issue",
        Some("在 GitHub 提交一个有效 issue,填写 issue 链接即可申领。"),
        "link",
        false,
        10_000_000,
        0,
        0,
        Some(repo),
        true,
        2,
    )
    .await?;
    create_reward_task(
        pool,
        "给 Relay 提建议",
        Some("用纯文本写下你的产品建议,额度由管理员评定后入账。"),
        "text",
        true,
        0,
        1_000_000,
        10_000_000,
        Some(repo),
        true,
        3,
    )
    .await?;
    Ok(())
}

// ---- 奖励申领(关联任务,后台人工审核)----

/// 审核所需的最小字段(含所属任务的额度规则)。
pub struct RewardClaimRow {
    pub user_id: Uuid,
    pub reward_tokens: i64,
    pub status: i64,
    pub variable: bool,
    pub reward_min: i64,
    pub reward_max: i64,
}

/// 是否已有未被驳回(待审 0 或已通过 1)的同任务申领,避免重复提交/重复领取。
pub async fn has_open_reward_claim(pool: &Db, user_id: Uuid, task_id: i64) -> anyhow::Result<bool> {
    let c: i64 = q!(
        "SELECT COUNT(*) AS c FROM reward_claims WHERE user_id = ? AND task_id = ? AND status IN (0, 1)",
    )
    .bind(user_id.to_string())
    .bind(task_id)
    .fetch_one(pool)
    .await?
    .get("c");
    Ok(c > 0)
}

/// 创建一条待审申领(kind 为兼容旧列写空串)。
pub async fn create_reward_claim(
    pool: &Db,
    user_id: Uuid,
    task_id: i64,
    evidence: Option<&str>,
    reward_tokens: i64,
) -> anyhow::Result<Uuid> {
    let id = Uuid::new_v4();
    q!(
        "INSERT INTO reward_claims (id, user_id, task_id, kind, evidence, reward_tokens, status, created_at)
         VALUES (?, ?, ?, '', ?, ?, 0, ?)",
    )
    .bind(id.to_string())
    .bind(user_id.to_string())
    .bind(task_id)
    .bind(evidence)
    .bind(reward_tokens)
    .bind(now_iso())
    .execute(pool)
    .await?;
    Ok(id)
}

/// 某用户的申领记录(门户「我的奖励」),带任务标题。
pub async fn list_user_reward_claims(pool: &Db, user_id: Uuid) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = q!(
        "SELECT c.id, c.task_id, COALESCE(t.title, NULLIF(c.kind, '')) AS title, c.evidence, c.reward_tokens, c.status, c.review_note, c.created_at, c.reviewed_at
         FROM reward_claims c LEFT JOIN reward_tasks t ON t.id = c.task_id
         WHERE c.user_id = ? ORDER BY c.created_at DESC",
    )
    .bind(user_id.to_string())
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(|r| serde_json::json!({
        "id": r.get::<String,_>("id"),
        "task_id": r.get::<Option<i64>,_>("task_id"),
        "title": r.get::<Option<String>,_>("title"),
        "evidence": r.get::<Option<String>,_>("evidence"),
        "reward_tokens": r.get::<i64,_>("reward_tokens"),
        "status": r.get::<i64,_>("status"),
        "review_note": r.get::<Option<String>,_>("review_note"),
        "created_at": r.get::<String,_>("created_at"),
        "reviewed_at": r.get::<Option<String>,_>("reviewed_at"),
    })).collect())
}

/// 管理端列出申领(可按状态过滤),带用户标识与任务信息。
/// 列出奖励申领(全量版,保留);分页请用 list_reward_claims_page。
#[allow(dead_code)]
pub async fn list_reward_claims(pool: &Db, status: Option<i64>) -> anyhow::Result<Vec<serde_json::Value>> {
    let base = "SELECT c.id, c.user_id, c.task_id, COALESCE(t.title, NULLIF(c.kind, '')) AS title, t.evidence_type, t.variable, t.reward_min, t.reward_max,
                    c.evidence, c.reward_tokens, c.status, c.review_note, c.created_at, c.reviewed_at,
                    COALESCE(u.username, u.email, u.phone) AS name
             FROM reward_claims c
             LEFT JOIN users u ON u.id = c.user_id
             LEFT JOIN reward_tasks t ON t.id = c.task_id";
    let rows = if let Some(st) = status {
        q!(&format!("{base} WHERE c.status = ? ORDER BY c.created_at DESC"))
            .bind(st)
            .fetch_all(pool)
            .await?
    } else {
        q!(&format!("{base} ORDER BY c.created_at DESC")).fetch_all(pool).await?
    };
    Ok(rows.iter().map(|r| serde_json::json!({
        "id": r.get::<String,_>("id"),
        "user_id": r.get::<String,_>("user_id"),
        "name": r.get::<Option<String>,_>("name"),
        "task_id": r.get::<Option<i64>,_>("task_id"),
        "title": r.get::<Option<String>,_>("title"),
        "evidence_type": r.get::<Option<String>,_>("evidence_type"),
        "variable": r.get::<Option<i64>,_>("variable").map(|v| v != 0).unwrap_or(false),
        "reward_min": r.get::<Option<i64>,_>("reward_min").unwrap_or(0),
        "reward_max": r.get::<Option<i64>,_>("reward_max").unwrap_or(0),
        "evidence": r.get::<Option<String>,_>("evidence"),
        "reward_tokens": r.get::<i64,_>("reward_tokens"),
        "status": r.get::<i64,_>("status"),
        "review_note": r.get::<Option<String>,_>("review_note"),
        "created_at": r.get::<String,_>("created_at"),
        "reviewed_at": r.get::<Option<String>,_>("reviewed_at"),
    })).collect())
}

/// 分页版奖励申领列表(保留 status 过滤)。返回(当前页, 总条数)。
pub async fn list_reward_claims_page(
    pool: &Db,
    status: Option<i64>,
    limit: i64,
    offset: i64,
) -> anyhow::Result<(Vec<serde_json::Value>, i64)> {
    let base = "SELECT c.id, c.user_id, c.task_id, COALESCE(t.title, NULLIF(c.kind, '')) AS title, t.evidence_type, t.variable, t.reward_min, t.reward_max,
                    c.evidence, c.reward_tokens, c.status, c.review_note, c.created_at, c.reviewed_at,
                    COALESCE(u.username, u.email, u.phone) AS name
             FROM reward_claims c
             LEFT JOIN users u ON u.id = c.user_id
             LEFT JOIN reward_tasks t ON t.id = c.task_id";
    let total: i64 = if let Some(st) = status {
        q!("SELECT COUNT(*) AS c FROM reward_claims c WHERE c.status = ?")
            .bind(st)
            .fetch_one(pool)
            .await?
            .get("c")
    } else {
        q!("SELECT COUNT(*) AS c FROM reward_claims c").fetch_one(pool).await?.get("c")
    };
    let rows = if let Some(st) = status {
        q!(&format!("{base} WHERE c.status = ? ORDER BY c.created_at DESC LIMIT ? OFFSET ?"))
            .bind(st)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await?
    } else {
        q!(&format!("{base} ORDER BY c.created_at DESC LIMIT ? OFFSET ?"))
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await?
    };
    Ok((
        rows.iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.get::<String,_>("id"),
                    "user_id": r.get::<String,_>("user_id"),
                    "name": r.get::<Option<String>,_>("name"),
                    "task_id": r.get::<Option<i64>,_>("task_id"),
                    "title": r.get::<Option<String>,_>("title"),
                    "evidence_type": r.get::<Option<String>,_>("evidence_type"),
                    "variable": r.get::<Option<i64>,_>("variable").map(|v| v != 0).unwrap_or(false),
                    "reward_min": r.get::<Option<i64>,_>("reward_min").unwrap_or(0),
                    "reward_max": r.get::<Option<i64>,_>("reward_max").unwrap_or(0),
                    "evidence": r.get::<Option<String>,_>("evidence"),
                    "reward_tokens": r.get::<i64,_>("reward_tokens"),
                    "status": r.get::<i64,_>("status"),
                    "review_note": r.get::<Option<String>,_>("review_note"),
                    "created_at": r.get::<String,_>("created_at"),
                    "reviewed_at": r.get::<Option<String>,_>("reviewed_at"),
                })
            })
            .collect(),
        total,
    ))
}

/// 取申领的审核字段(含所属任务的额度规则)。
pub async fn get_reward_claim(pool: &Db, id: Uuid) -> anyhow::Result<Option<RewardClaimRow>> {
    let row = q!(
        "SELECT c.user_id, c.reward_tokens, c.status,
                COALESCE(t.variable, 0) AS variable, COALESCE(t.reward_min, 0) AS reward_min, COALESCE(t.reward_max, 0) AS reward_max
         FROM reward_claims c LEFT JOIN reward_tasks t ON t.id = c.task_id WHERE c.id = ?",
    )
    .bind(id.to_string())
    .fetch_optional(pool)
    .await?;
    match row {
        Some(r) => Ok(Some(RewardClaimRow {
            user_id: Uuid::parse_str(r.get::<String, _>("user_id").as_str())?,
            reward_tokens: r.get("reward_tokens"),
            status: r.get("status"),
            variable: r.get::<i64, _>("variable") != 0,
            reward_min: r.get("reward_min"),
            reward_max: r.get("reward_max"),
        })),
        None => Ok(None),
    }
}

/// 审核:仅当前为待审(status=0)时改写,返回受影响行数(1=本次确实完成审核)。
/// 用 `WHERE status = 0` 保证并发/重复点击下奖励不会被入账两次。
/// `reward_tokens` 为 Some 时一并改写入账额度(提建议由管理员评定)。
pub async fn review_reward_claim(
    pool: &Db,
    id: Uuid,
    status: i64,
    note: Option<&str>,
    reward_tokens: Option<i64>,
) -> anyhow::Result<u64> {
    let r = if let Some(amt) = reward_tokens {
        q!(
            "UPDATE reward_claims SET status = ?, review_note = ?, reviewed_at = ?, reward_tokens = ? WHERE id = ? AND status = 0",
        )
        .bind(status)
        .bind(note)
        .bind(now_iso())
        .bind(amt)
        .bind(id.to_string())
        .execute(pool)
        .await?
    } else {
        q!(
            "UPDATE reward_claims SET status = ?, review_note = ?, reviewed_at = ? WHERE id = ? AND status = 0",
        )
        .bind(status)
        .bind(note)
        .bind(now_iso())
        .bind(id.to_string())
        .execute(pool)
        .await?
    };
    Ok(r.rows_affected())
}

// ---- API Key ----

pub struct KeyRow {
    pub id: Uuid,
    pub interface_kind: String,
    pub key_prefix: String,
    /// 完整 Key 明文(AES-256-GCM 静态加密存储;解密后仅返回给 Key 属主,门户端随时复制)。
    pub key_plain: Option<String>,
    pub revoked: i64,
    /// 0=启用 1=待管理员审批(审批开关开启时创建的新 Key)。
    pub status: i64,
    /// 模型白名单(逗号分隔;None=不限=用户组内全部)。
    pub allowed_models: Option<Vec<String>>,
    pub created_at: String,
}

/// 创建一把 Key,写库;返回 (明文, 哈希, KeyRow)。
/// 明文以字段级加密(AES-256-GCM,jwt_secret 派生)存入 key_plain:支持门户端随时复制,
/// 同时保证拖库不等于 Key 泄露;库内认证仍走 key_hash。
/// `status`:0=直接启用;1=待管理员审批(审批开关开启时)。
pub async fn create_key(
    pool: &Db,
    user_id: Uuid,
    interface_kind: &str,
    status: i64,
) -> anyhow::Result<(String, String, KeyRow)> {
    let (plaintext, hash, prefix) = generate_key();
    let id = Uuid::new_v4();
    let created = now_iso();
    let enc_plain = enc_field(Some(&plaintext));
    q!(
        "INSERT INTO api_keys (id, user_id, interface_kind, key_hash, key_prefix, key_plain, status, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.to_string())
    .bind(user_id.to_string())
    .bind(interface_kind)
    .bind(&hash)
    .bind(&prefix)
    .bind(enc_plain)
    .bind(status)
    .bind(&created)
    .execute(pool)
    .await?;
    let row = KeyRow {
        id,
        interface_kind: interface_kind.to_string(),
        key_prefix: prefix,
        key_plain: Some(plaintext.clone()),
        revoked: 0,
        status,
        allowed_models: None,
        created_at: created,
    };
    Ok((plaintext, hash, row))
}

/// 吊销某用户某接口下所有有效 Key,返回被吊销的哈希(供内存 map 删除)。
pub async fn revoke_active_keys(
    pool: &Db,
    user_id: Uuid,
    interface_kind: &str,
) -> anyhow::Result<Vec<String>> {
    let rows = q!(
        "SELECT key_hash FROM api_keys WHERE user_id = ? AND interface_kind = ? AND revoked = 0",
    )
    .bind(user_id.to_string())
    .bind(interface_kind)
    .fetch_all(pool)
    .await?;
    let hashes: Vec<String> = rows.iter().map(|r| r.get::<String, _>("key_hash")).collect();
    q!("UPDATE api_keys SET revoked = 1 WHERE user_id = ? AND interface_kind = ?")
        .bind(user_id.to_string())
        .bind(interface_kind)
        .execute(pool)
        .await?;
    Ok(hashes)
}

pub async fn list_keys(pool: &Db, user_id: Uuid) -> anyhow::Result<Vec<KeyRow>> {
    let rows = q!(
        "SELECT id, interface_kind, key_prefix, key_plain, revoked, status, allowed_models, created_at
         FROM api_keys WHERE user_id = ? ORDER BY created_at DESC",
    )
    .bind(user_id.to_string())
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            let allowed_raw: Option<String> = r.try_get("allowed_models").unwrap_or(None);
            Ok(KeyRow {
                id: Uuid::parse_str(r.get::<String, _>("id").as_str())?,
                interface_kind: r.get("interface_kind"),
                key_prefix: r.get("key_prefix"),
                // 密文解密后仅返回给 Key 属主;解密失败(换过 jwt_secret)为 None,前端以「刷新 Key」兜底。
                key_plain: dec_field(r.try_get::<Option<String>, _>("key_plain").unwrap_or(None)),
                revoked: r.get("revoked"),
                status: r.try_get("status").unwrap_or(0),
                allowed_models: allowed_raw.map(|s| {
                    s.split(',').map(str::trim).filter(|m| !m.is_empty()).map(str::to_string).collect()
                }),
                created_at: r.get("created_at"),
            })
        })
        .collect()
}

// ---- API Key 管理端(分级密钥管控:范围配置/审批/吊销) ----

/// Key 列表(管理端,含属主用户名;明文/哈希不回显,仅返回脱敏形态)。
/// `status` 过滤:None=全部,Some(0)=启用,Some(1)=待审批,Some(2)=已吊销;
/// `kw` 模糊匹配属主用户名/手机号(空串=不过滤,'%' || '' || '%' 恒真,统一占位路径)。
pub async fn list_all_keys_page(
    pool: &Db,
    status: Option<i64>,
    kw: Option<&str>,
    page_size: i64,
    offset: i64,
) -> anyhow::Result<(Vec<serde_json::Value>, i64)> {
    let kw = kw.unwrap_or("");
    let status_clause = match status {
        Some(2) => " AND k.revoked = 1".to_string(),
        Some(s) => format!(" AND k.revoked = 0 AND k.status = {s}"),
        None => String::new(),
    };
    let where_clause = format!(
        " WHERE (u.username LIKE '%' || ? || '%' OR u.phone LIKE '%' || ? || '%'){status_clause}"
    );
    let total: i64 = q!(&format!(
        "SELECT COUNT(*) AS c FROM api_keys k LEFT JOIN users u ON u.id = k.user_id{where_clause}"
    ))
    .bind(kw)
    .bind(kw)
    .fetch_one(pool)
    .await?
    .get("c");
    let order_limit = format!("{where_clause} ORDER BY k.created_at DESC LIMIT {page_size} OFFSET {offset}");
    let rows = q!(&format!(
        "SELECT k.id, k.user_id, u.username, u.phone, k.interface_kind, k.key_prefix, k.key_plain, k.revoked, k.status, k.allowed_models, k.created_at
         FROM api_keys k LEFT JOIN users u ON u.id = k.user_id{order_limit}"
    ))
    .bind(kw)
    .bind(kw)
    .fetch_all(pool)
    .await?;
    Ok((
        rows.iter()
            .map(|r| {
                let allowed_raw: Option<String> = r.try_get("allowed_models").unwrap_or(None);
                let allowed: Vec<String> = allowed_raw
                    .map(|s| s.split(',').map(str::trim).filter(|m| !m.is_empty()).map(str::to_string).collect())
                    .unwrap_or_default();
                // 脱敏形态:优先由密文解出明文计算(前缀+后缀);解密失败退回存量 key_prefix。
                let stored_prefix: String = r.get("key_prefix");
                let masked = dec_field(r.try_get::<Option<String>, _>("key_plain").unwrap_or(None))
                    .map(|p| mask_key(&p))
                    .unwrap_or_else(|| stored_prefix.clone());
                serde_json::json!({
                    "id": r.get::<String, _>("id"),
                    "user_id": r.get::<String, _>("user_id"),
                    "username": r.try_get::<Option<String>, _>("username").unwrap_or(None),
                    "phone": r.try_get::<Option<String>, _>("phone").unwrap_or(None),
                    "interface_kind": r.get::<String, _>("interface_kind"),
                    "key_prefix": stored_prefix,
                    "key_masked": masked,
                    "revoked": r.get::<i64, _>("revoked") != 0,
                    "status": r.try_get::<i64, _>("status").unwrap_or(0),
                    "allowed_models": allowed,
                    "created_at": r.get::<String, _>("created_at"),
                })
            })
            .collect(),
        total,
    ))
}

/// 硬删除一把 Key(吊销=删除语义):先取 key_hash 供内存清理,再删行。
pub async fn delete_key_by_id(pool: &Db, id: &str) -> anyhow::Result<Option<String>> {
    let row = q!("SELECT key_hash FROM api_keys WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    let Some(row) = row else { return Ok(None) };
    let hash: String = row.get("key_hash");
    q!("DELETE FROM api_keys WHERE id = ?").bind(id).execute(pool).await?;
    Ok(Some(hash))
}

/// 按哈希取单把 Key(审批通过后回填内存用)。
pub async fn get_key_by_hash_for_memory(pool: &Db, key_hash: &str) -> anyhow::Result<Option<(Uuid, Uuid, Option<Vec<String>>)>> {
    let row = q!("SELECT id, user_id, allowed_models FROM api_keys WHERE key_hash = ? AND revoked = 0 AND status = 0")
        .bind(key_hash)
        .fetch_optional(pool)
        .await?;
    match row {
        None => Ok(None),
        Some(r) => {
            let allowed_raw: Option<String> = r.try_get("allowed_models").unwrap_or(None);
            let allowed = allowed_raw.and_then(|s| {
                let v: Vec<String> = s.split(',').map(str::trim).filter(|m| !m.is_empty()).map(str::to_string).collect();
                if v.is_empty() { None } else { Some(v) }
            });
            Ok(Some((
                Uuid::parse_str(r.get::<String, _>("id").as_str())?,
                Uuid::parse_str(r.get::<String, _>("user_id").as_str())?,
                allowed,
            )))
        }
    }
}

/// 设置 Key 的模型范围;None=不限。返回 (是否存在, key_hash, status)(供内存同步)。
pub async fn set_key_scope(pool: &Db, id: &str, allowed: Option<&[String]>) -> anyhow::Result<Option<(String, i64)>> {
    let val = allowed.map(|v| v.join(","));
    let r = q!("UPDATE api_keys SET allowed_models = ? WHERE id = ? RETURNING key_hash, status")
        .bind(val)
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(r.map(|row| (row.get::<String, _>("key_hash"), row.get::<i64, _>("status"))))
}

/// 设置 Key 审批状态(0=启用 1=待审批)。返回 (是否存在, key_hash)(供内存同步)。
pub async fn set_key_status(pool: &Db, id: &str, status: i64) -> anyhow::Result<Option<String>> {
    let r = q!("UPDATE api_keys SET status = ? WHERE id = ? RETURNING key_hash")
        .bind(status)
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(r.map(|row| row.get::<String, _>("key_hash")))
}

/// 管理员吊销单把 Key;返回 key_hash(供内存删除)。已吊销返回 None。
pub async fn revoke_key_by_id(pool: &Db, id: &str) -> anyhow::Result<Option<String>> {
    let r = q!("UPDATE api_keys SET revoked = 1 WHERE id = ? AND revoked = 0 RETURNING key_hash")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(r.map(|row| row.get::<String, _>("key_hash")))
}

// ---- 用量查询 ----

/// 用量日志(全量版,保留);分页请用 usage_rows_page。
#[allow(dead_code)]
pub async fn usage_rows(
    pool: &Db,
    user_id: Option<Uuid>,
    limit: i64,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let rows = if let Some(uid) = user_id {
        q!(
            "SELECT u.user_id, u.model, u.provider, u.input_tokens, u.output_tokens, u.charged_tokens, u.cost_usd, u.status, u.created_at, rl.final_kind AS kind
             FROM usage_logs u LEFT JOIN request_logs rl ON rl.request_id = u.request_id
             WHERE u.user_id = ? ORDER BY u.id DESC LIMIT ?",
        )
        .bind(uid.to_string())
        .bind(limit)
        .fetch_all(pool)
        .await?
    } else {
        q!(
            "SELECT u.user_id, u.model, u.provider, u.input_tokens, u.output_tokens, u.charged_tokens, u.cost_usd, u.status, u.created_at, rl.final_kind AS kind
             FROM usage_logs u LEFT JOIN request_logs rl ON rl.request_id = u.request_id
             ORDER BY u.id DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(pool)
        .await?
    };
    Ok(rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "user_id": r.get::<String, _>("user_id"),
                "model": r.get::<Option<String>, _>("model"),
                "provider": r.get::<Option<String>, _>("provider"),
                "input_tokens": r.get::<Option<i64>, _>("input_tokens"),
                "output_tokens": r.get::<Option<i64>, _>("output_tokens"),
                "charged_tokens": r.get::<Option<i64>, _>("charged_tokens"),
                "cost_usd": r.try_get::<Option<f64>, _>("cost_usd").ok().flatten(),
                "status": r.get::<Option<i64>, _>("status"),
                "created_at": r.get::<String, _>("created_at"),
                "kind": r.try_get::<Option<String>, _>("kind").ok().flatten(),
            })
        })
        .collect())
}

/// 分页版用量日志。返回(当前页, 总条数)。kind=请求终结方式("cache"精确命中/"semantic"语义命中/其余直连)。
/// 用量明细分页(全局或单用户),支持多维度筛选:
/// `model` 精确匹配模型名;`status_ok` Some(true)=仅成功(2xx/3xx),Some(false)=仅失败;
/// `start_ts`/`end_ts` Unix 秒区间(含边界);均 Optional,组合生效。
pub async fn usage_rows_page(
    pool: &Db,
    user_id: Option<Uuid>,
    page_size: i64,
    offset: i64,
    model: Option<&str>,
    status_ok: Option<bool>,
    start_ts: Option<i64>,
    end_ts: Option<i64>,
) -> anyhow::Result<(Vec<serde_json::Value>, i64)> {
    // 统一占位路径:created_at 存储约定为 "@unix秒" 字符串,区间比较走剥离 @ 后的数值。
    let mut having_user = String::new();
    if user_id.is_some() {
        having_user = " AND u.user_id = ?".to_string();
    }
    let mut where_clause = format!(" WHERE 1=1{having_user}");
    if model.is_some() {
        where_clause.push_str(" AND u.model = ?");
    }
    if status_ok.is_some() {
        where_clause.push_str(if status_ok == Some(true) {
            " AND (u.status >= 200 AND u.status < 400)"
        } else {
            " AND (u.status IS NULL OR u.status < 200 OR u.status >= 400)"
        });
    }
    if start_ts.is_some() {
        where_clause.push_str(" AND CAST(REPLACE(u.created_at, '@', '') AS BIGINT) >= ?");
    }
    if end_ts.is_some() {
        where_clause.push_str(" AND CAST(REPLACE(u.created_at, '@', '') AS BIGINT) <= ?");
    }
    let total_sql = format!("SELECT COUNT(*) AS c FROM usage_logs u{where_clause}");
    let rows_sql = format!(
        "SELECT u.user_id, u.model, u.provider, u.input_tokens, u.output_tokens, u.charged_tokens, u.cost_usd, u.bill_multiplier, u.status, u.created_at, rl.final_kind AS kind, rl.latency_ms AS latency_ms
         FROM usage_logs u LEFT JOIN request_logs rl ON rl.request_id = u.request_id
         {where_clause} ORDER BY u.id DESC LIMIT {page_size} OFFSET {offset}",
    );
    // 按固定顺序绑定:user → model → start → end(独立 fn 避免闭包生命周期纠缠)。
    fn bind_all<'q>(
        query: sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments<'q>>,
        user_id: Option<Uuid>,
        model: Option<&str>,
        start_ts: Option<i64>,
        end_ts: Option<i64>,
    ) -> sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments<'q>> {
        let mut query = query;
        if let Some(uid) = user_id {
            query = query.bind(uid.to_string());
        }
        if let Some(m) = model {
            query = query.bind(m.to_string());
        }
        if let Some(s) = start_ts {
            query = query.bind(s);
        }
        if let Some(e) = end_ts {
            query = query.bind(e);
        }
        query
    }
    let total: i64 = bind_all(q!(&total_sql), user_id, model, start_ts, end_ts)
        .fetch_one(pool)
        .await?
        .get("c");
    let rows = bind_all(q!(&rows_sql), user_id, model, start_ts, end_ts).fetch_all(pool).await?;
    Ok((
        rows.iter()
            .map(|r| {
                serde_json::json!({
                    "user_id": r.get::<String, _>("user_id"),
                    "model": r.get::<Option<String>, _>("model"),
                    "provider": r.get::<Option<String>, _>("provider"),
                    "input_tokens": r.get::<Option<i64>, _>("input_tokens"),
                    "output_tokens": r.get::<Option<i64>, _>("output_tokens"),
                    "charged_tokens": r.get::<Option<i64>, _>("charged_tokens"),
                    "cost_usd": r.try_get::<Option<f64>, _>("cost_usd").ok().flatten(),
                    "bill_multiplier": r.try_get::<Option<f64>, _>("bill_multiplier").ok().flatten(),
                    "status": r.get::<Option<i64>, _>("status"),
                    "created_at": r.get::<String, _>("created_at"),
                    "kind": r.try_get::<Option<String>, _>("kind").ok().flatten(),
                    "latency_ms": r.try_get::<Option<i64>, _>("latency_ms").ok().flatten(),
                })
            })
            .collect(),
        total,
    ))
}

/// 用量筛选汇总(与 `usage_rows_page` 同一筛选口径):请求数、输入/输出/计费 tokens、费用合计。
pub async fn usage_summary(
    pool: &Db,
    user_id: Option<Uuid>,
    model: Option<&str>,
    status_ok: Option<bool>,
    start_ts: Option<i64>,
    end_ts: Option<i64>,
) -> anyhow::Result<serde_json::Value> {
    let mut having_user = String::new();
    if user_id.is_some() {
        having_user = " AND u.user_id = ?".to_string();
    }
    let mut where_clause = format!(" WHERE 1=1{having_user}");
    if model.is_some() {
        where_clause.push_str(" AND u.model = ?");
    }
    if status_ok.is_some() {
        where_clause.push_str(if status_ok == Some(true) {
            " AND (u.status >= 200 AND u.status < 400)"
        } else {
            " AND (u.status IS NULL OR u.status < 200 OR u.status >= 400)"
        });
    }
    if start_ts.is_some() {
        where_clause.push_str(" AND CAST(REPLACE(u.created_at, '@', '') AS BIGINT) >= ?");
    }
    if end_ts.is_some() {
        where_clause.push_str(" AND CAST(REPLACE(u.created_at, '@', '') AS BIGINT) <= ?");
    }
    let sql = format!(
        "SELECT COUNT(*) AS c,
                CAST(COALESCE(SUM(u.input_tokens),0) AS BIGINT) AS it,
                CAST(COALESCE(SUM(u.output_tokens),0) AS BIGINT) AS ot,
                CAST(COALESCE(SUM(u.charged_tokens),0) AS BIGINT) AS ct,
                COALESCE(SUM(u.cost_usd),0.0) AS cost
         FROM usage_logs u{where_clause}"
    );
    fn bind_all<'q>(
        query: sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments<'q>>,
        user_id: Option<Uuid>,
        model: Option<&'q str>,
        start_ts: Option<i64>,
        end_ts: Option<i64>,
    ) -> sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments<'q>> {
        let mut query = query;
        if let Some(uid) = user_id {
            query = query.bind(uid.to_string());
        }
        if let Some(m) = model {
            query = query.bind(m.to_string());
        }
        if let Some(s) = start_ts {
            query = query.bind(s);
        }
        if let Some(e) = end_ts {
            query = query.bind(e);
        }
        query
    }
    let r = bind_all(q!(&sql), user_id, model, start_ts, end_ts).fetch_one(pool).await?;
    Ok(serde_json::json!({
        "requests": r.get::<i64, _>("c"),
        "input_tokens": r.get::<i64, _>("it"),
        "output_tokens": r.get::<i64, _>("ot"),
        "charged_tokens": r.get::<i64, _>("ct"),
        "cost_usd": r.try_get::<Option<f64>, _>("cost").ok().flatten().unwrap_or(0.0),
    }))
}

// ---- 统计聚合 ----

/// 某用户累计已用 token(SUM charged)。
pub async fn user_used(pool: &Db, user_id: Uuid) -> anyhow::Result<i64> {
    let r = q!("SELECT CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS used FROM usage_logs WHERE user_id = ?")
        .bind(user_id.to_string()).fetch_one(pool).await?;
    Ok(r.get("used"))
}

/// 管理端概览统计(累计)。
pub async fn overview(pool: &Db, tz_offset_hours: i64) -> anyhow::Result<serde_json::Value> {
    let total_users: i64 = q!("SELECT COUNT(*) AS c FROM users").fetch_one(pool).await?.get("c");
    let active: i64 = q!("SELECT COUNT(*) AS c FROM users WHERE status = 0").fetch_one(pool).await?.get("c");
    let total_balance: i64 = q!("SELECT CAST(COALESCE(SUM(token_balance),0) AS BIGINT) AS s FROM users").fetch_one(pool).await?.get("s");
    let agg = q!("SELECT CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS used, COUNT(*) AS reqs FROM usage_logs").fetch_one(pool).await?;
    let total_used: i64 = agg.get("used");
    let total_requests: i64 = agg.get("reqs");

    // 输入 / 输出 / 费用累计(全站)
    let agg2 = q!(
        "SELECT CAST(COALESCE(SUM(input_tokens),0) AS BIGINT) AS it,
                CAST(COALESCE(SUM(output_tokens),0) AS BIGINT) AS ot,
                COALESCE(SUM(cost_usd),0.0) AS cost
         FROM usage_logs"
    )
    .fetch_one(pool)
    .await?;

    // 今日运营数据(按本地日切):调用 / 计费 tokens / 输入 / 输出 / 费用
    let today = q!(
        "SELECT CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS tok, COUNT(*) AS c,
                CAST(COALESCE(SUM(input_tokens),0) AS BIGINT) AS it,
                CAST(COALESCE(SUM(output_tokens),0) AS BIGINT) AS ot,
                COALESCE(SUM(cost_usd),0.0) AS cost
         FROM usage_logs WHERE ts >= ?"
    )
    .bind(today_start(tz_offset_hours))
    .fetch_one(pool)
    .await?;

    let top = q!(
        "SELECT l.user_id AS uid, COALESCE(NULLIF(u.display_name,''), u.username, u.phone) AS name,
                CAST(COALESCE(SUM(l.charged_tokens),0) AS BIGINT) AS used, COUNT(*) AS calls
         FROM usage_logs l LEFT JOIN users u ON u.id = l.user_id
         GROUP BY l.user_id, u.display_name, u.username, u.phone ORDER BY used DESC LIMIT 20")
        .fetch_all(pool).await?;
    let top_users: Vec<serde_json::Value> = top.iter().map(|r| serde_json::json!({
        "user_id": r.get::<String,_>("uid"),
        "name": r.get::<Option<String>,_>("name"),
        "used": r.get::<i64,_>("used"),
        "calls": r.get::<i64,_>("calls"),
    })).collect();

    let bm = q!(
        "SELECT model, CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS used, COUNT(*) AS calls
         FROM usage_logs GROUP BY model ORDER BY used DESC LIMIT 50")
        .fetch_all(pool).await?;
    let by_model: Vec<serde_json::Value> = bm.iter().map(|r| serde_json::json!({
        "model": r.get::<Option<String>,_>("model"),
        "used": r.get::<i64,_>("used"),
        "calls": r.get::<i64,_>("calls"),
    })).collect();

    Ok(serde_json::json!({
        "total_users": total_users,
        "active_users": active,
        "total_balance": total_balance,
        "total_used": total_used,
        "total_requests": total_requests,
        "total_input_tokens": agg2.get::<i64, _>("it"),
        "total_output_tokens": agg2.get::<i64, _>("ot"),
        "total_cost_usd": agg2.get::<f64, _>("cost"),
        "today": {
            "tokens": today.get::<i64, _>("tok"),
            "calls": today.get::<i64, _>("c"),
            "input_tokens": today.get::<i64, _>("it"),
            "output_tokens": today.get::<i64, _>("ot"),
            "cost_usd": today.get::<f64, _>("cost"),
        },
        "top_users": top_users,
        "by_model": by_model,
    }))
}

/// 用量三维聚合:按供应商 / 用户 / 密钥分组(费用降序,各取前 10),供用量页横向条形图。
pub async fn usage_breakdown(pool: &Db) -> anyhow::Result<serde_json::Value> {
    let providers = q!(
        "SELECT COALESCE(provider, '(未知)') AS label,
                COUNT(*) AS calls,
                CAST(COALESCE(SUM(input_tokens),0) AS BIGINT) AS input_tokens,
                CAST(COALESCE(SUM(output_tokens),0) AS BIGINT) AS output_tokens,
                CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS charged_tokens,
                COALESCE(SUM(cost_usd),0.0) AS cost_usd
         FROM usage_logs
         GROUP BY COALESCE(provider, '(未知)')
         ORDER BY cost_usd DESC
         LIMIT 10"
    )
    .fetch_all(pool)
    .await?;
    let users = q!(
        "SELECT COALESCE(NULLIF(u.display_name,''), u.username, u.phone, l.user_id) AS label,
                COUNT(*) AS calls,
                CAST(COALESCE(SUM(l.input_tokens),0) AS BIGINT) AS input_tokens,
                CAST(COALESCE(SUM(l.output_tokens),0) AS BIGINT) AS output_tokens,
                CAST(COALESCE(SUM(l.charged_tokens),0) AS BIGINT) AS charged_tokens,
                COALESCE(SUM(l.cost_usd),0.0) AS cost_usd
         FROM usage_logs l LEFT JOIN users u ON u.id = l.user_id
         GROUP BY l.user_id, u.display_name, u.username, u.phone
         ORDER BY cost_usd DESC
         LIMIT 10"
    )
    .fetch_all(pool)
    .await?;
    let keys = q!(
        "SELECT COALESCE(k.key_prefix, '(未知密钥)') AS label,
                COUNT(*) AS calls,
                CAST(COALESCE(SUM(l.input_tokens),0) AS BIGINT) AS input_tokens,
                CAST(COALESCE(SUM(l.output_tokens),0) AS BIGINT) AS output_tokens,
                CAST(COALESCE(SUM(l.charged_tokens),0) AS BIGINT) AS charged_tokens,
                COALESCE(SUM(l.cost_usd),0.0) AS cost_usd
         FROM usage_logs l LEFT JOIN api_keys k ON k.id = l.key_id
         GROUP BY l.key_id, k.key_prefix
         ORDER BY cost_usd DESC
         LIMIT 10"
    )
    .fetch_all(pool)
    .await?;
    let models = q!(
        "SELECT COALESCE(model, '(未知)') AS label,
                COUNT(*) AS calls,
                CAST(COALESCE(SUM(input_tokens),0) AS BIGINT) AS input_tokens,
                CAST(COALESCE(SUM(output_tokens),0) AS BIGINT) AS output_tokens,
                CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS charged_tokens,
                COALESCE(SUM(cost_usd),0.0) AS cost_usd
         FROM usage_logs
         GROUP BY COALESCE(model, '(未知)')
         ORDER BY cost_usd DESC
         LIMIT 10"
    )
    .fetch_all(pool)
    .await?;
    let map = |rows: &[sqlx::any::AnyRow]| -> Vec<serde_json::Value> {
        rows.iter()
            .map(|r| {
                serde_json::json!({
                    "label": r.get::<String, _>("label"),
                    "calls": r.get::<i64, _>("calls"),
                    "input_tokens": r.get::<i64, _>("input_tokens"),
                    "output_tokens": r.get::<i64, _>("output_tokens"),
                    "charged_tokens": r.get::<i64, _>("charged_tokens"),
                    "cost_usd": r.try_get::<f64, _>("cost_usd").unwrap_or(0.0),
                })
            })
            .collect()
    };
    Ok(serde_json::json!({
        "providers": map(&providers),
        "users": map(&users),
        "keys": map(&keys),
        "models": map(&models),
    }))
}

/// 单事务批量写入 usage_logs:把 N 次逐条落库合并为一次提交,高并发遥测下消费吞吐不再受逐条写入限制。
/// 单条 SQL 失败仅记日志跳过,不影响整批(与逐条写入语义一致)。
pub async fn insert_usage_batch(
    pool: &Db,
    evs: &[crate::state::UsageEvent],
) -> anyhow::Result<()> {
    if evs.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for ev in evs {
        let result = q!(
            "INSERT INTO usage_logs
             (user_id, key_id, model, provider, upstream_model, input_tokens, output_tokens, charged_tokens, cost_usd, bill_multiplier, status, ts, created_at, request_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(ev.user_id.to_string())
        .bind(ev.key_id.map(|k| k.to_string()))
        .bind(&ev.model)
        .bind(&ev.provider)
        .bind(&ev.upstream_model)
        .bind(ev.input_tokens as i64)
        .bind(ev.output_tokens as i64)
        .bind(ev.charged_tokens)
        .bind(ev.cost_usd)
        .bind(ev.bill_multiplier)
        .bind(ev.status as i64)
        .bind(now_secs())
        .bind(now_iso())
        .bind(ev.request_id.as_deref())
        .execute(&mut *tx)
        .await;
        if let Err(e) = result {
            tracing::error!("insert usage batch item failed: {e}");
        }
    }
    tx.commit().await?;
    Ok(())
}

/// 各用户消耗汇总:user_id -> sum(charged)。since 为 None 取全部,Some(ts) 取该时间之后。
pub async fn usage_by_user(pool: &Db, since: Option<i64>) -> anyhow::Result<std::collections::HashMap<String, i64>> {
    let rows = if let Some(ts) = since {
        q!("SELECT user_id, CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS s FROM usage_logs WHERE ts >= ? GROUP BY user_id")
            .bind(ts).fetch_all(pool).await?
    } else {
        q!("SELECT user_id, CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS s FROM usage_logs GROUP BY user_id")
            .fetch_all(pool).await?
    };
    Ok(rows.iter().map(|r| (r.get::<String, _>("user_id"), r.get::<i64, _>("s"))).collect())
}

/// 本地「今日 00:00」对应的 unix 秒(按时区偏移小时)。
pub fn today_start(tz_offset_hours: i64) -> i64 {
    let offset = tz_offset_hours * 3600;
    let now = now_secs();
    now - ((now + offset).rem_euclid(86400))
}

/// 本地「本月 1 日 00:00」对应的 unix 秒(按时区偏移小时)。
pub fn month_start(tz_offset_hours: i64) -> i64 {
    let offset = tz_offset_hours * 3600;
    let now = now_secs();
    let days = (now + offset).div_euclid(86400);
    let (y, m, _) = civil_from_days(days);
    days_from_civil(y, m, 1) * 86400 - offset
}

/// 公历日期 ⇄ 自 1970-01-01 起的天数(Howard Hinnant 算法,无需 chrono)。
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mi = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mi + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 全站消耗趋势(按 日 / 周 / 月 聚合,含 0 值补齐)。
/// `granularity`: "day" | "week" | "month";`periods` 为返回的桶数量。
/// 返回 [{ts: 桶起始本地0点的unix秒, tokens, calls}],按时间升序。
pub async fn global_series(
    pool: &Db,
    granularity: &str,
    periods: i64,
    tz_offset_hours: i64,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let offset = tz_offset_hours * 3600;
    let today0 = today_start(tz_offset_hours);
    let today_idx = (today0 + offset) / 86400; // 本地「今天」距 1970-01-01 的天数
    let periods = periods.max(1);

    // 各桶的「起始日索引」(升序);最后一个桶即当前(可能未满)的周期。
    let mut starts: Vec<i64> = Vec::new();
    match granularity {
        "week" => {
            // 周一为一周起点:周一的日索引 ≡ 4 (mod 7)。
            let end = today_idx - (today_idx - 4).rem_euclid(7);
            let mut d = end - (periods - 1) * 7;
            while d <= end {
                starts.push(d);
                d += 7;
            }
        }
        "month" => {
            let (ey, em, _) = civil_from_days(today_idx);
            let end_ym = ey * 12 + (em as i64 - 1);
            let mut k = end_ym - (periods - 1);
            while k <= end_ym {
                let y = k.div_euclid(12);
                let m = (k.rem_euclid(12) + 1) as u32;
                starts.push(days_from_civil(y, m, 1));
                k += 1;
            }
        }
        _ => {
            let mut d = today_idx - (periods - 1);
            while d <= today_idx {
                starts.push(d);
                d += 1;
            }
        }
    }

    // 一次性取范围内每日聚合,再按桶累加。
    let range_start = starts[0] * 86400 - offset;
    let rows = q!(
        "SELECT ((ts + ?) / 86400) AS d, CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS tok, COUNT(*) AS c,
                CAST(COALESCE(SUM(input_tokens),0) AS BIGINT) AS it,
                CAST(COALESCE(SUM(output_tokens),0) AS BIGINT) AS ot,
                COALESCE(SUM(cost_usd),0.0) AS cost
         FROM usage_logs WHERE ts >= ? GROUP BY d",
    )
    .bind(offset)
    .bind(range_start)
    .fetch_all(pool)
    .await?;

    // (计费 tokens, 调用数, 输入, 输出, 费用)
    let mut daily: std::collections::HashMap<i64, (i64, i64, i64, i64, f64)> = std::collections::HashMap::new();
    for r in rows {
        daily.insert(
            r.get::<i64, _>("d"),
            (
                r.get::<i64, _>("tok"),
                r.get::<i64, _>("c"),
                r.get::<i64, _>("it"),
                r.get::<i64, _>("ot"),
                r.get::<f64, _>("cost"),
            ),
        );
    }

    let mut out = Vec::with_capacity(starts.len());
    for (i, &lo) in starts.iter().enumerate() {
        let hi = if i + 1 < starts.len() { starts[i + 1] - 1 } else { today_idx };
        let (mut tok, mut calls, mut it, mut ot, mut cost) = (0i64, 0i64, 0i64, 0i64, 0f64);
        let mut d = lo;
        while d <= hi {
            if let Some(&(t, c, di, do_, co)) = daily.get(&d) {
                tok += t;
                calls += c;
                it += di;
                ot += do_;
                cost += co;
            }
            d += 1;
        }
        out.push(serde_json::json!({
            "ts": lo * 86400 - offset,
            "tokens": tok,
            "calls": calls,
            "input_tokens": it,
            "output_tokens": ot,
            "cost_usd": cost,
        }));
    }
    Ok(out)
}

/// 某用户最近 `days` 天的每日消耗序列(含 0 值,按本地日切分)。
/// 返回 [{ts: 当天本地0点的unix秒, tokens, calls}]。
pub async fn user_daily_series(
    pool: &Db,
    user_id: Uuid,
    days: i64,
    tz_offset_hours: i64,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let offset = tz_offset_hours * 3600;
    let today0 = today_start(tz_offset_hours);
    let start = today0 - (days - 1).max(0) * 86400;

    let rows = q!(
        "SELECT ((ts + ?) / 86400) AS d, CAST(COALESCE(SUM(charged_tokens),0) AS BIGINT) AS tok, \
                CAST(COALESCE(SUM(input_tokens),0) AS BIGINT) AS inp, CAST(COALESCE(SUM(output_tokens),0) AS BIGINT) AS outp, \
                COALESCE(SUM(cost_usd),0.0) AS cost, COUNT(*) AS c
         FROM usage_logs WHERE user_id = ? AND ts >= ? GROUP BY d",
    )
    .bind(offset)
    .bind(user_id.to_string())
    .bind(start)
    .fetch_all(pool)
    .await?;

    let mut map: std::collections::HashMap<i64, (i64, i64, i64, f64, i64)> = std::collections::HashMap::new();
    for r in rows {
        map.insert(
            r.get::<i64, _>("d"),
            (
                r.get::<i64, _>("tok"),
                r.get::<i64, _>("inp"),
                r.get::<i64, _>("outp"),
                r.get::<f64, _>("cost"),
                r.get::<i64, _>("c"),
            ),
        );
    }

    let start_d = (start + offset) / 86400;
    let today_d = (today0 + offset) / 86400;
    let mut out = Vec::new();
    let mut d = start_d;
    while d <= today_d {
        let (tok, inp, outp, cost, c) = map.get(&d).copied().unwrap_or((0, 0, 0, 0.0, 0));
        out.push(serde_json::json!({
            "ts": d * 86400 - offset,
            "tokens": tok,
            "input_tokens": inp,
            "output_tokens": outp,
            "cost_usd": (cost * 10000.0).round() / 10000.0,
            "calls": c,
        }));
        d += 1;
    }
    Ok(out)
}

// ---- 系统配置(settings KV 表)----

/// 读取某命名空间下所有配置(prefix 如 "email.",匹配 key 前缀)。返回 key(去前缀) -> value。
pub async fn load_settings(pool: &Db, prefix: &str) -> anyhow::Result<std::collections::HashMap<String, String>> {
    let like = format!("{prefix}%");
    let rows = q!("SELECT key, value FROM settings WHERE key LIKE ?")
        .bind(&like)
        .fetch_all(pool)
        .await?;
    let mut out = std::collections::HashMap::new();
    for r in rows {
        let k: String = r.get("key");
        let v: String = r.get("value");
        // 存完整 key(含前缀),由调用方按需裁剪。
        out.insert(k, v);
    }
    Ok(out)
}

/// upsert 单个配置项。
pub async fn set_setting(pool: &Db, key: &str, value: &str) -> anyhow::Result<()> {
    q!(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(now_iso())
    .execute(pool)
    .await?;
    Ok(())
}

/// 批量 upsert(逐条;SQLite/Postgres 均支持上述 ON CONFLICT 语法)。
pub async fn set_settings(pool: &Db, items: &[(String, String)]) -> anyhow::Result<()> {
    for (k, v) in items {
        set_setting(pool, k, v).await?;
    }
    Ok(())
}

// ---- 语义缓存 L2 向量(cache_vectors 表)----

/// upsert 一条缓存向量;顺带按龄清理陈旧行(TTL 的 2 倍,给 L2 命中后回查 L1 留缓冲)。
pub async fn save_cache_vector(
    pool: &Db,
    cache_key: &str,
    model: &str,
    provider: &str,
    embedding_b64: &str,
    now: u64,
    ttl_secs: u64,
) -> anyhow::Result<()> {
    q!(
        "INSERT INTO cache_vectors (cache_key, model, provider, embedding, created_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(cache_key) DO UPDATE SET
           model = excluded.model, provider = excluded.provider,
           embedding = excluded.embedding, created_at = excluded.created_at",
    )
    .bind(cache_key)
    .bind(model)
    .bind(provider)
    .bind(embedding_b64)
    .bind(now as i64)
    .execute(pool)
    .await?;
    let stale_before = now.saturating_sub(ttl_secs.saturating_mul(2)) as i64;
    let _ = q!("DELETE FROM cache_vectors WHERE created_at < ?")
        .bind(stale_before)
        .execute(pool)
        .await;
    Ok(())
}

/// 拉取同 model+provider 范围内的全部向量(暴力余弦扫描用)。
/// 返回 (cache_key, 向量);脏数据(base64 非法)直接跳过。
pub async fn load_scope_vectors(
    pool: &Db,
    model: &str,
    provider: &str,
) -> anyhow::Result<Vec<(String, Vec<f32>)>> {
    let rows = q!(
        "SELECT cache_key, embedding FROM cache_vectors
         WHERE model = ? AND provider = ?
         ORDER BY created_at DESC LIMIT ?"
    )
    .bind(model)
    .bind(provider)
    .bind(crate::embedding::SCAN_LIMIT)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let key: String = r.get("cache_key");
        let emb: String = r.get("embedding");
        if let Some(v) = crate::embedding::decode_vec_b64(&emb) {
            out.push((key, v));
        }
    }
    Ok(out)
}

/// 清空全部缓存向量(随「清空语义缓存」联动)。
pub async fn clear_cache_vectors(pool: &Db) -> anyhow::Result<()> {
    q!("DELETE FROM cache_vectors").execute(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 创建内存 SQLite 数据库并初始化 schema，供测试使用。
    async fn test_db() -> Db {
        sqlx::any::install_default_drivers();
        let _ = BACKEND.set(Backend::Sqlite);
        let pool = AnyPoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:?mode=rwc")
            .await
            .expect("failed to connect in-memory sqlite");
        init_schema(&pool).await.expect("init_schema failed");
        pool
    }

    // ---- find_or_create_provider ----

    // ---- 支付订单(幂等发货闸门) ----

    fn order_row(id: &str, user_id: &str, plan_id: Option<&str>, cents: i64, created_at: i64) -> PaymentOrderRow {
        PaymentOrderRow {
            id: id.to_string(),
            provider: "alipay".to_string(),
            user_id: user_id.to_string(),
            plan_id: plan_id.map(|s| s.to_string()),
            tokens: 1_000_000,
            amount_cents: cents,
            status: "pending".to_string(),
            trade_no: None,
            created_at,
            paid_at: None,
        }
    }

    #[tokio::test]
    async fn payment_order_roundtrip_and_idempotent_credit_gate() {
        let db = test_db().await;
        create_payment_order(&db, &order_row("RLY-1", "u-1", Some("plan-basic"), 1990, 1000))
            .await
            .unwrap();

        let got = get_payment_order(&db, "RLY-1").await.unwrap().expect("订单应已落库");
        assert_eq!(got.user_id, "u-1");
        assert_eq!(got.plan_id.as_deref(), Some("plan-basic"));
        assert_eq!(got.amount_cents, 1990);
        assert_eq!(got.status, "pending");

        // 第一次置位成功 = 允许发货。
        assert!(mark_payment_order_paid(&db, "RLY-1", Some("trade-9")).await.unwrap());
        // 渠道重投:第二次拿不到闸门,必须拒绝重复发货。
        assert!(!mark_payment_order_paid(&db, "RLY-1", Some("trade-9")).await.unwrap());

        let paid = get_payment_order(&db, "RLY-1").await.unwrap().unwrap();
        assert_eq!(paid.status, "paid");
        assert_eq!(paid.trade_no.as_deref(), Some("trade-9"));
        assert!(paid.paid_at.is_some());
        // 已发货的订单不再出现在待支付里。
        assert!(latest_pending_payment_order(&db, "u-1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn latest_pending_payment_order_prefers_newest() {
        let db = test_db().await;
        create_payment_order(&db, &order_row("RLY-old", "u-1", None, 100, 1000))
            .await
            .unwrap();
        create_payment_order(&db, &order_row("RLY-new", "u-1", None, 200, 2000))
            .await
            .unwrap();
        let got = latest_pending_payment_order(&db, "u-1").await.unwrap().unwrap();
        assert_eq!(got.id, "RLY-new", "应取最近的一条待支付订单");
        // 按用户隔离:不能串到别的用户头上。
        assert!(latest_pending_payment_order(&db, "u-2").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn reverted_order_can_be_credited_again_after_transient_failure() {
        let db = test_db().await;
        create_payment_order(&db, &order_row("RLY-2", "u-1", None, 100, 1000))
            .await
            .unwrap();

        // 抢到闸门后发货失败(临时故障)-> 退回 pending。
        assert!(mark_payment_order_paid(&db, "RLY-2", None).await.unwrap());
        revert_payment_order_to_pending(&db, "RLY-2").await.unwrap();

        let back = get_payment_order(&db, "RLY-2").await.unwrap().unwrap();
        assert_eq!(back.status, "pending");
        assert!(back.paid_at.is_none(), "退回后不应残留发货时间");

        // 渠道重投时应当能再次拿到闸门,否则用户付了钱永远拿不到额度。
        assert!(mark_payment_order_paid(&db, "RLY-2", None).await.unwrap());
    }

    #[tokio::test]
    async fn failed_order_stops_retrying_and_blocks_credit() {
        let db = test_db().await;
        create_payment_order(&db, &order_row("RLY-3", "u-1", None, 100, 1000))
            .await
            .unwrap();
        // 业务性失败(如套餐下架):置终态,避免渠道无意义地重投。
        mark_payment_order_failed(&db, "RLY-3", None).await.unwrap();
        assert!(!mark_payment_order_paid(&db, "RLY-3", None).await.unwrap());
        assert_eq!(
            get_payment_order(&db, "RLY-3").await.unwrap().unwrap().status,
            "failed"
        );
    }

    #[tokio::test]
    async fn list_payment_orders_filters_by_status_and_orders_newest_first() {
        let db = test_db().await;
        create_payment_order(&db, &order_row("RLY-a", "u-1", None, 100, 1000))
            .await
            .unwrap();
        create_payment_order(&db, &order_row("RLY-b", "u-2", None, 200, 2000))
            .await
            .unwrap();
        create_payment_order(&db, &order_row("RLY-c", "u-1", None, 300, 3000))
            .await
            .unwrap();
        mark_payment_order_paid(&db, "RLY-b", None).await.unwrap();

        let all = list_payment_orders(&db, None, 50).await.unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].id, "RLY-c", "应按创建时间倒序");

        let pending = list_payment_orders(&db, Some("pending"), 50).await.unwrap();
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().all(|o| o.status == "pending"));

        // 对账最关心的就是这两类:都已付款但没拿到额度。
        let paid = list_payment_orders(&db, Some("paid"), 50).await.unwrap();
        assert_eq!(paid.len(), 1);
        assert_eq!(paid[0].id, "RLY-b");
        assert!(list_payment_orders(&db, Some("failed"), 50).await.unwrap().is_empty());

        assert_eq!(list_payment_orders(&db, None, 2).await.unwrap().len(), 2, "limit 应生效");
        // 空状态串等价于不过滤,避免前端传空值查不到东西。
        assert_eq!(list_payment_orders(&db, Some("  "), 50).await.unwrap().len(), 3);
    }

    // ---- 模型组导入/导出 ----

    #[tokio::test]
    async fn group_import_export_roundtrip() {
        let db = test_db().await;
        let (prov, _) = find_or_create_provider(&db, "openai", "https://api.test.com", Some("sk-x")).await.unwrap();
        let mid = add_model(&db, &prov, "gpt-4o", None, None, None).await.unwrap();
        let gid = add_group(&db, "grp", 0).await.unwrap();
        add_route(&db, gid, "my-gpt", mid, 0, 80, 1.5, false).await.unwrap();
        add_time_rule(&db, &TimeRuleInput {
            group_id: gid, name: "peak".into(), weekdays: "1-5".into(),
            start_time: "09:00".into(), end_time: "18:00".into(),
            multiplier: 1.2, weight_map: None, active: true,
        }).await.unwrap();

        // 导出:路由附三元组,按三元组解析命中/未命中
        let ex = list_routes_export(&db, gid).await.unwrap();
        assert_eq!(ex.len(), 1);
        assert_eq!(ex[0]["kind"].as_str(), Some("openai"));
        assert_eq!(ex[0]["base_url"].as_str(), Some("https://api.test.com"));
        assert_eq!(ex[0]["upstream_model"].as_str(), Some("gpt-4o"));
        assert_eq!(ex[0]["multiplier"].as_f64(), Some(1.5));
        assert_eq!(find_model_by_target(&db, "openai", "https://api.test.com", "gpt-4o").await.unwrap(), Some(mid));
        assert_eq!(find_model_by_target(&db, "openai", "https://other.com", "gpt-4o").await.unwrap(), None);

        // 同名导入 → 覆盖:路由与时段规则整体重建,策略更新
        assert_eq!(find_group_by_name(&db, "grp").await.unwrap(), Some(gid));
        let rules = vec![TimeRuleInput {
            group_id: 0, name: "off".into(), weekdays: "0-6".into(),
            start_time: "00:00".into(), end_time: "23:59".into(),
            multiplier: 0.8, weight_map: None, active: true,
        }];
        let (gid2, overwritten) = import_group(
            &db, "grp", "weighted_random",
            &[("my-gpt".into(), mid, 7, 60, 1.0, false)], &rules,
        ).await.unwrap();
        assert!(overwritten);
        assert_eq!(gid2, gid);
        let routes = list_routes(&db, gid).await.unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0]["priority"].as_i64(), Some(7));
        assert_eq!(routes[0]["weight"].as_i64(), Some(60));
        let trs = list_time_rules(&db, gid).await.unwrap();
        assert_eq!(trs.len(), 1);
        assert_eq!(trs[0]["name"].as_str(), Some("off"));

        // 新建分支:不同组名 → create
        let (gid3, over3) = import_group(&db, "grp2", "weighted_random", &[], &[]).await.unwrap();
        assert!(!over3);
        assert_ne!(gid3, gid);
    }

    // ---- 路由防重 ----

    #[tokio::test]
    async fn route_exists_detects_same_group_name_and_model() {
        let db = test_db().await;
        let (prov, _) = find_or_create_provider(&db, "openai", "https://api.test.com", Some("sk-x")).await.unwrap();
        let m1 = add_model(&db, &prov, "gpt-a", None, None, None).await.unwrap();
        let m2 = add_model(&db, &prov, "gpt-b", None, None, None).await.unwrap();
        let g1 = add_group(&db, "grp1", 0).await.unwrap();
        let g2 = add_group(&db, "grp2", 0).await.unwrap();
        add_route(&db, g1, "chat", m1, 0, 100, 1.0, false).await.unwrap();

        assert!(route_exists(&db, g1, "chat", m1).await.unwrap(), "同组同名同模型 = 重复");
        assert!(!route_exists(&db, g1, "chat", m2).await.unwrap(), "同组同名但不同模型 = 允许(同名加权分流)");
        assert!(!route_exists(&db, g2, "chat", m1).await.unwrap(), "不同组 = 允许");
        assert!(!route_exists(&db, g1, "other", m1).await.unwrap(), "不同对外名 = 允许");
    }

    // ---- patch_route(真部分更新) ----

    #[tokio::test]
    async fn patch_route_partial_update_only_touches_given_fields() {
        let db = test_db().await;
        let (prov, _) = find_or_create_provider(&db, "openai", "https://api.test.com", Some("sk-x")).await.unwrap();
        let m1 = add_model(&db, &prov, "gpt-a", None, None, None).await.unwrap();
        let m2 = add_model(&db, &prov, "gpt-b", None, None, None).await.unwrap();
        let gid = add_group(&db, "grp", 0).await.unwrap();
        let rid = add_route(&db, gid, "pub-a", m1, 0, 80, 1.5, false).await.unwrap();

        // 只改 weight:其余字段不动
        patch_route(&db, rid, None, None, None, Some(30), None, None).await.unwrap();
        let routes = list_routes(&db, gid).await.unwrap();
        assert_eq!(routes[0]["public_name"].as_str(), Some("pub-a"));
        assert_eq!(routes[0]["model_id"].as_i64(), Some(m1));
        assert_eq!(routes[0]["weight"].as_i64(), Some(30));
        assert_eq!(routes[0]["multiplier"].as_f64(), Some(1.5));
        assert_eq!(routes[0]["cache_enabled"].as_bool(), Some(false));

        // 改 public_name + model_id,weight/multiplier 保持
        patch_route(&db, rid, Some("pub-b"), Some(m2), None, None, None, None).await.unwrap();
        let routes = list_routes(&db, gid).await.unwrap();
        assert_eq!(routes[0]["public_name"].as_str(), Some("pub-b"));
        assert_eq!(routes[0]["model_id"].as_i64(), Some(m2));
        assert_eq!(routes[0]["weight"].as_i64(), Some(30));
        assert_eq!(routes[0]["multiplier"].as_f64(), Some(1.5));
        assert_eq!(routes[0]["cache_enabled"].as_bool(), Some(false));

        // 全字段(前端全量提交兼容路径):含优先级与语义缓存开关
        patch_route(&db, rid, Some("pub-c"), Some(m1), Some(9), Some(10), Some(2.0), Some(true)).await.unwrap();
        let routes = list_routes(&db, gid).await.unwrap();
        assert_eq!(routes[0]["public_name"].as_str(), Some("pub-c"));
        assert_eq!(routes[0]["model_id"].as_i64(), Some(m1));
        assert_eq!(routes[0]["priority"].as_i64(), Some(9));
        assert_eq!(routes[0]["weight"].as_i64(), Some(10));
        assert_eq!(routes[0]["multiplier"].as_f64(), Some(2.0));
        assert_eq!(routes[0]["cache_enabled"].as_bool(), Some(true));

        // 空更新:handler 已挡,storage 层 no-op 不报错也不改值(含 cache_enabled)
        patch_route(&db, rid, None, None, None, None, None, None).await.unwrap();
        let routes = list_routes(&db, gid).await.unwrap();
        assert_eq!(routes[0]["weight"].as_i64(), Some(10));
        assert_eq!(routes[0]["multiplier"].as_f64(), Some(2.0));
        assert_eq!(routes[0]["cache_enabled"].as_bool(), Some(true));
    }

    // ---- cache_vectors(L2 向量)----

    #[tokio::test]
    async fn cache_vectors_save_scope_clear() {
        let db = test_db().await;
        let v1 = vec![1.0f32, 0.0, 0.0];
        let v2 = vec![0.0f32, 1.0, 0.0];
        save_cache_vector(&db, "k1", "m", "prov", &crate::embedding::encode_vec_b64(&v1), 1000, 3600)
            .await
            .unwrap();
        save_cache_vector(&db, "k2", "m", "prov", &crate::embedding::encode_vec_b64(&v2), 1001, 3600)
            .await
            .unwrap();
        // 按 model+provider 隔离
        assert!(load_scope_vectors(&db, "m", "other").await.unwrap().is_empty());
        let rows = load_scope_vectors(&db, "m", "prov").await.unwrap();
        assert_eq!(rows.len(), 2);
        // 暴力余弦:v1 与 k1 完全匹配
        let best = rows
            .iter()
            .map(|(k, v)| (k.as_str(), crate::embedding::cosine(&v1, v)))
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
            .unwrap();
        assert_eq!(best.0, "k1");
        assert!((best.1 - 1.0).abs() < 1e-6);
        // upsert 覆盖同 key
        save_cache_vector(&db, "k1", "m", "prov", &crate::embedding::encode_vec_b64(&v2), 1002, 3600)
            .await
            .unwrap();
        let rows = load_scope_vectors(&db, "m", "prov").await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().find(|(k, _)| k == "k1").unwrap().1, v2);
        // 按龄清理:2×TTL 之外的行被清掉(1000/1002 < 9000-7200)
        save_cache_vector(&db, "k3", "m", "prov", &crate::embedding::encode_vec_b64(&v1), 9000, 3600)
            .await
            .unwrap();
        let rows = load_scope_vectors(&db, "m", "prov").await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "k3");
        // 清空
        clear_cache_vectors(&db).await.unwrap();
        assert!(load_scope_vectors(&db, "m", "prov").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn concurrency_config_roundtrip_and_null_zero_semantics() {
        let db = test_db().await;
        // 新库重复执行 schema 初始化保持幂等。
        init_schema(&db).await.unwrap();

        let gid = add_group(&db, "limited", 2).await.unwrap();
        assert_eq!(list_groups(&db).await.unwrap()[0]["max_concurrency"], 2);
        assert_eq!(load_routing(&db).await.unwrap().group_concurrency.get(&gid), Some(&2));
        assert!(rename_group(&db, gid, "limited-renamed", None).await.unwrap());
        assert_eq!(list_groups(&db).await.unwrap()[0]["max_concurrency"], 2);
        assert!(rename_group(&db, gid, "limited-renamed", Some(0)).await.unwrap());
        assert_eq!(list_groups(&db).await.unwrap()[0]["max_concurrency"], 0);

        let (provider, created) = find_or_create_provider_named(
            &db, "openai", "https://api.concurrency.test/v1", Some("sk-c1"),
            None, None, Some(0),
        ).await.unwrap();
        assert!(created);
        let (providers, _) = list_providers(&db, None, None, None).await.unwrap();
        assert_eq!(providers[0]["max_concurrency"], 0);
        assert_eq!(load_routing(&db).await.unwrap().providers[&provider].concurrency, Some(0));

        update_provider(
            &db, &provider, "https://api.concurrency.test/v1", None, None, None,
            Some(Some(7)),
        ).await.unwrap();
        assert_eq!(load_routing(&db).await.unwrap().providers[&provider].concurrency, Some(7));
        update_provider(
            &db, &provider, "https://api.concurrency.test/v1", None, None, None,
            Some(None),
        ).await.unwrap();
        let (providers, _) = list_providers(&db, None, None, None).await.unwrap();
        assert!(providers[0]["max_concurrency"].is_null());
        assert_eq!(load_routing(&db).await.unwrap().providers[&provider].concurrency, None);
    }

    #[tokio::test]
    async fn find_or_create_provider_creates_new() {
        let db = test_db().await;
        let (name, created) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        assert!(created);
        assert!(name.starts_with("prov-"));
    }

    #[tokio::test]
    async fn find_or_create_provider_reuses_same_credentials() {
        let db = test_db().await;
        let (n1, c1) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        let (n2, c2) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        assert!(c1);
        assert!(!c2);
        assert_eq!(n1, n2);
    }

    #[tokio::test]
    async fn find_or_create_provider_different_key_creates_new() {
        let db = test_db().await;
        let (n1, _) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        let (n2, created) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-bbb"))
            .await.unwrap();
        assert!(created);
        assert_ne!(n1, n2);
    }

    #[tokio::test]
    async fn find_or_create_provider_both_empty_key() {
        let db = test_db().await;
        let (n1, _) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", None)
            .await.unwrap();
        let (n2, created) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", None)
            .await.unwrap();
        assert!(!created);
        assert_eq!(n1, n2);
    }

    // ---- find_or_create_provider_named / display_name ----

    #[tokio::test]
    async fn named_provider_persists_display_name_on_create() {
        let db = test_db().await;
        let (name, created) = find_or_create_provider_named(&db, "openai", "https://api.named.test/v1", Some("sk-n1"), Some("  生产网关  "), None, None)
            .await.unwrap();
        assert!(created);
        let (rows, _) = list_providers(&db, None, None, None).await.unwrap();
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row["display_name"], "生产网关");
    }

    #[tokio::test]
    async fn named_provider_persists_headers_on_create() {
        let db = test_db().await;
        let (name, created) = find_or_create_provider_named(&db, "openai", "https://api.hdr.test/v1", Some("sk-h1"), None, Some(r#"{"x-opencode-session":"sess-1"}"#), None)
            .await.unwrap();
        assert!(created);
        // headers 走 load_routing 读取路径:解密 + 解析为键值对。
        let routing = load_routing(&db).await.unwrap();
        let conn = routing.providers.get(&name).unwrap();
        assert_eq!(conn.headers, vec![("x-opencode-session".to_string(), "sess-1".to_string())]);
    }

    #[tokio::test]
    async fn named_provider_reuse_keeps_original_name() {
        let db = test_db().await;
        let (n1, _) = find_or_create_provider_named(&db, "openai", "https://api.reuse.test/v1", Some("sk-r1"), Some("第一个名字"), None, None)
            .await.unwrap();
        // 同 base_url+key 再次添加并带新名字:复用已有 provider,不覆盖其显示名。
        let (n2, created) = find_or_create_provider_named(&db, "openai", "https://api.reuse.test/v1", Some("sk-r1"), Some("第二个名字"), None, None)
            .await.unwrap();
        assert!(!created);
        assert_eq!(n1, n2);
        let (rows, _) = list_providers(&db, None, None, None).await.unwrap();
        let row = rows.iter().find(|r| r["name"] == n1).unwrap();
        assert_eq!(row["display_name"], "第一个名字");
    }

    #[tokio::test]
    async fn named_provider_reuse_fills_blank_display_name() {
        let db = test_db().await;
        // 先建一个没有显示名的 provider。
        let (n1, _) = find_or_create_provider(&db, "openai", "https://api.fillblank.test/v1", Some("sk-f1"))
            .await.unwrap();
        // 复用时带名字:原显示名为空 → 补写。
        let (n2, created) = find_or_create_provider_named(&db, "openai", "https://api.fillblank.test/v1", Some("sk-f1"), Some("补写的名字"), None, None)
            .await.unwrap();
        assert!(!created);
        assert_eq!(n1, n2);
        let (rows, _) = list_providers(&db, None, None, None).await.unwrap();
        let row = rows.iter().find(|r| r["name"] == n1).unwrap();
        assert_eq!(row["display_name"], "补写的名字");
    }

    #[tokio::test]
    async fn named_provider_blank_name_falls_back_to_null() {
        let db = test_db().await;
        let (name, created) = find_or_create_provider_named(&db, "openai", "https://api.blank.test/v1", Some("sk-b1"), Some("   "), None, None)
            .await.unwrap();
        assert!(created);
        let (rows, _) = list_providers(&db, None, None, None).await.unwrap();
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert!(row["display_name"].is_null());
    }

    #[tokio::test]
    async fn update_provider_can_set_display_name() {
        let db = test_db().await;
        let (name, _) = find_or_create_provider(&db, "openai", "https://api.upd.test/v1", Some("sk-u1"))
            .await.unwrap();
        update_provider(&db, &name, "https://api.upd.test/v1", None, Some("改名后的上游"), None, None).await.unwrap();
        let (rows, _) = list_providers(&db, None, None, None).await.unwrap();
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row["display_name"], "改名后的上游");
        // 空白名不覆盖已有显示名。
        update_provider(&db, &name, "https://api.upd.test/v1", None, Some("  "), None, None).await.unwrap();
        let (rows, _) = list_providers(&db, None, None, None).await.unwrap();
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row["display_name"], "改名后的上游");
    }

    // ---- find_provider_by_credentials ----

    #[tokio::test]
    async fn find_provider_by_credentials_match() {
        let db = test_db().await;
        let (name, _) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        let found = find_provider_by_credentials(&db, "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        assert_eq!(found.as_deref(), Some(name.as_str()));
    }

    #[tokio::test]
    async fn find_provider_by_credentials_no_match_different_key() {
        let db = test_db().await;
        let _ = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        let found = find_provider_by_credentials(&db, "https://api.test.com/v1", Some("sk-bbb"))
            .await.unwrap();
        assert!(found.is_none());
    }

    #[tokio::test]
    async fn find_provider_by_credentials_no_match_different_url() {
        let db = test_db().await;
        let _ = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-aaa"))
            .await.unwrap();
        let found = find_provider_by_credentials(&db, "https://other.com/v1", Some("sk-aaa"))
            .await.unwrap();
        assert!(found.is_none());
    }

    // ---- add_model_returning 幂等性 ----

    #[tokio::test]
    async fn add_model_returning_dedup() {
        let db = test_db().await;
        let (provider, _) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-x"))
            .await.unwrap();
        let (_, is_new1) = add_model_returning(&db, &provider, "gpt-4o", None, None, None).await.unwrap();
        let (_, is_new2) = add_model_returning(&db, &provider, "gpt-4o", None, None, None).await.unwrap();
        assert!(is_new1);
        assert!(!is_new2);
        // 第三个不同模型
        let (_, is_new3) = add_model_returning(&db, &provider, "gpt-4o-mini", None, None, None).await.unwrap();
        assert!(is_new3);
    }

    // ---- 模型价格 CRUD ----

    #[tokio::test]
    async fn model_price_roundtrip() {
        let db = test_db().await;
        let (provider, _) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-x"))
            .await.unwrap();
        let id = add_model(&db, &provider, "gpt-4o", None, Some(2.5), Some(10.0)).await.unwrap();
        let models = list_models_by_provider(&db, &provider).await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["input_price"], 2.5);
        assert_eq!(models[0]["output_price"], 10.0);

        // 三态更新:输入价改为 3.0,输出价清除定价
        update_model(&db, id, "openai", "https://api.test.com/v1", None, "gpt-4o", None, Some(Some(3.0)), Some(None), None, None, None)
            .await.unwrap();
        let models = list_models_by_provider(&db, &provider).await.unwrap();
        assert_eq!(models[0]["input_price"], 3.0);
        assert_eq!(models[0]["output_price"], serde_json::Value::Null);
    }

    // ---- 用户周期预算 ----

    #[tokio::test]
    async fn user_budget_roundtrip() {
        let db = test_db().await;
        let id = admin_create_user(&db, "budgeter", "x", None, None, 100, None, "admin", None, None, None)
            .await
            .unwrap();

        // 设置日/月预算并回读
        update_user(&db, id, None, None, None, None, None, Some(5000), Some(70000), None).await.unwrap();
        let (rows, _) = list_users_page(&db, 10, 0, None).await.unwrap();
        let u = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(u.budget_daily_tokens, Some(5000));
        assert_eq!(u.budget_monthly_tokens, Some(70000));

        // None 不改动既有预算
        update_user(&db, id, None, None, None, None, None, None, None, None).await.unwrap();
        let (rows, _) = list_users_page(&db, 10, 0, None).await.unwrap();
        let u = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(u.budget_daily_tokens, Some(5000));
        assert_eq!(u.budget_monthly_tokens, Some(70000));

        // Some(0) 表示「不限」
        update_user(&db, id, None, None, None, None, None, Some(0), Some(0), None).await.unwrap();
        let (rows, _) = list_users_page(&db, 10, 0, None).await.unwrap();
        let u = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(u.budget_daily_tokens, Some(0));
        assert_eq!(u.budget_monthly_tokens, Some(0));
    }

    // ---- list_users_page 搜索 ----

    #[tokio::test]
    async fn list_users_page_search() {
        let db = test_db().await;
        let id = admin_create_user(&db, "searcher", "x", None, Some("13900001111"), 0, None, "admin", None, None, None)
            .await
            .unwrap();

        // 按用户名搜(大小写不敏感)
        let (rows, total) = list_users_page(&db, 10, 0, Some("Sear")).await.unwrap();
        assert_eq!(total, 1);
        assert_eq!(rows[0].id, id);

        // 按手机号搜
        let (rows, total) = list_users_page(&db, 10, 0, Some("1390000")).await.unwrap();
        assert_eq!(total, 1);
        assert_eq!(rows[0].phone.as_deref(), Some("13900001111"));

        // 按用户 ID 搜
        let id_kw = id.to_string();
        let (_, total) = list_users_page(&db, 10, 0, Some(&id_kw)).await.unwrap();
        assert_eq!(total, 1);

        // 无命中
        let (_, total) = list_users_page(&db, 10, 0, Some("nomatch")).await.unwrap();
        assert_eq!(total, 0);

        // 空/空白 q 等价于全量列表
        let (_, total) = list_users_page(&db, 10, 0, Some("  ")).await.unwrap();
        assert_eq!(total, 1);
    }

    // ---- list_providers 分页 ----

    #[tokio::test]
    async fn list_providers_empty() {
        let db = test_db().await;
        let (data, total) = list_providers(&db, None, None, None).await.unwrap();
        assert_eq!(total, 0);
        assert!(data.is_empty());
    }

    #[tokio::test]
    async fn list_providers_returns_all_within_page() {
        let db = test_db().await;
        // 创建 5 个 provider
        for i in 0..5 {
            let _ = find_or_create_provider(&db, "openai", &format!("https://api{i}.test.com/v1"), Some(&format!("sk-{i}")))
                .await.unwrap();
        }
        let (data, total) = list_providers(&db, None, None, None).await.unwrap();
        assert_eq!(total, 5);
        assert_eq!(data.len(), 5);
    }

    #[tokio::test]
    async fn list_providers_pagination_page1() {
        let db = test_db().await;
        for i in 0..12 {
            let _ = find_or_create_provider(&db, "openai", &format!("https://api{i}.test.com/v1"), Some(&format!("sk-{i}")))
                .await.unwrap();
        }
        let (data, total) = list_providers(&db, Some(1), Some(5), None).await.unwrap();
        assert_eq!(total, 12);
        assert_eq!(data.len(), 5);
    }

    #[tokio::test]
    async fn list_providers_pagination_page2() {
        let db = test_db().await;
        for i in 0..12 {
            let _ = find_or_create_provider(&db, "openai", &format!("https://api{i}.test.com/v1"), Some(&format!("sk-{i}")))
                .await.unwrap();
        }
        let (data, total) = list_providers(&db, Some(2), Some(5), None).await.unwrap();
        assert_eq!(total, 12);
        assert_eq!(data.len(), 5);
    }

    #[tokio::test]
    async fn list_providers_pagination_last_page_partial() {
        let db = test_db().await;
        for i in 0..12 {
            let _ = find_or_create_provider(&db, "openai", &format!("https://api{i}.test.com/v1"), Some(&format!("sk-{i}")))
                .await.unwrap();
        }
        let (data, total) = list_providers(&db, Some(3), Some(5), None).await.unwrap();
        assert_eq!(total, 12);
        assert_eq!(data.len(), 2); // 12 = 5+5+2
    }

    #[tokio::test]
    async fn list_providers_pagination_beyond_last_page() {
        let db = test_db().await;
        for i in 0..3 {
            let _ = find_or_create_provider(&db, "openai", &format!("https://api{i}.test.com/v1"), Some(&format!("sk-{i}")))
                .await.unwrap();
        }
        let (data, total) = list_providers(&db, Some(10), Some(20), None).await.unwrap();
        assert_eq!(total, 3);
        assert!(data.is_empty());
    }

    #[tokio::test]
    async fn list_providers_model_count() {
        let db = test_db().await;
        let (p, _) = find_or_create_provider(&db, "openai", "https://api.test.com/v1", Some("sk-x"))
            .await.unwrap();
        let _ = add_model(&db, &p, "model-a", None, None, None).await.unwrap();
        let _ = add_model(&db, &p, "model-b", None, None, None).await.unwrap();
        let _ = add_model(&db, &p, "model-c", None, None, None).await.unwrap();
        let (data, _) = list_providers(&db, None, None, None).await.unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0]["model_count"], 3);
    }

    #[tokio::test]
    async fn list_providers_page_size_clamped() {
        let db = test_db().await;
        for i in 0..3 {
            let _ = find_or_create_provider(&db, "openai", &format!("https://api{i}.test.com/v1"), Some(&format!("sk-{i}")))
                .await.unwrap();
        }
        // page_size=0 应被 clamp 到 1
        let (data, total) = list_providers(&db, Some(1), Some(0), None).await.unwrap();
        assert_eq!(total, 3);
        assert_eq!(data.len(), 1);
    }

    #[tokio::test]
    async fn list_providers_search_filters_across_pages() {
        let db = test_db().await;
        let _ = find_or_create_provider(&db, "openai", "https://api.alpha.test/v1", Some("sk-a"))
            .await.unwrap();
        for i in 0..10 {
            let _ = find_or_create_provider(&db, "openai", &format!("https://api{i}.beta.test/v1"), Some(&format!("sk-b{i}")))
                .await.unwrap();
        }
        // 关键字命中第 2 页的数据:服务端搜索应能跨页返回,而非只过滤当前页。
        let (data, total) = list_providers(&db, Some(1), Some(5), Some("alpha")).await.unwrap();
        assert_eq!(total, 1);
        assert_eq!(data.len(), 1);
        assert_eq!(data[0]["base_url"], "https://api.alpha.test/v1");
        // 空/空白关键字等价于全量。
        let (_, total) = list_providers(&db, None, None, Some("  ")).await.unwrap();
        assert_eq!(total, 11);
    }

    #[tokio::test]
    async fn free_plan_claim_is_one_time_even_when_purchase_limit_is_zero() {
        let db = test_db().await;
        let uid = admin_create_user(&db, "free_claim", "x", None, None, 0, None, "admin", None, None, None)
            .await.unwrap();
        let plan = create_plan(&db, "体验套餐", 100_000, 30, 0, "", "none", 0, None, None)
            .await.unwrap();
        let pid = plan["id"].as_str().unwrap();

        // 注册默认发放同样占用一次性领取名额。
        grant_plan_quota(&db, uid, pid, "grant", false).await.unwrap();
        let second = grant_plan_quota(&db, uid, pid, "free", true).await;
        assert!(second.unwrap_err().to_string().contains("仅可领取一次"));
        assert_eq!(user_plan_purchase_count(&db, uid, pid).await.unwrap(), 1);

        // 管理员手动发放(recharge)是授权操作,不占免费领取名额。
        grant_plan_quota(&db, uid, pid, "recharge", false).await.unwrap();
        assert_eq!(user_plan_purchase_count(&db, uid, pid).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn concurrent_free_claims_create_only_one_bucket() {
        let db = test_db().await;
        let uid = admin_create_user(&db, "free_race", "x", None, None, 0, None, "admin", None, None, None)
            .await.unwrap();
        let plan = create_plan(&db, "并发体验", 50_000, 30, 0, "", "none", 0, None, None)
            .await.unwrap();
        let pid = plan["id"].as_str().unwrap().to_string();
        let a = { let db = db.clone(); let pid = pid.clone(); tokio::spawn(async move { grant_plan_quota(&db, uid, &pid, "free", true).await }) };
        let b = { let db = db.clone(); let pid = pid.clone(); tokio::spawn(async move { grant_plan_quota(&db, uid, &pid, "free", true).await }) };
        let (ra, rb) = tokio::join!(a, b);
        let ok = [ra.unwrap().is_ok(), rb.unwrap().is_ok()].into_iter().filter(|x| *x).count();
        assert_eq!(ok, 1, "并发领取只能成功一次");
        assert_eq!(user_plan_purchase_count(&db, uid, &pid).await.unwrap(), 1);
    }
}

#[cfg(test)]
mod tmp_probe_tests {
    use super::*;
    #[tokio::test]
    async fn probe_ensure_column() {
        sqlx::any::install_default_drivers();
        let _ = BACKEND.set(Backend::Sqlite);
        let pool = AnyPoolOptions::new().max_connections(1).connect("sqlite::memory:?mode=rwc").await.unwrap();
        init_schema(&pool).await.unwrap();
        let r = ensure_sqlite_column_dbg(&pool, "users", "display_name", "TEXT").await;
        println!("PROBE result: {r:?}");
        let cols: Vec<String> = sqlx::query("PRAGMA table_info(users)").fetch_all(&pool).await.unwrap()
            .iter().filter_map(|r| r.try_get::<String,_>("name").ok()).collect();
        println!("PROBE cols has display_name: {}", cols.iter().any(|c| c == "display_name"));
    }

    async fn ensure_sqlite_column_dbg(pool: &Db, table: &str, column: &str, decl: &str) -> Result<(), String> {
        let pr = sqlx::query(&format!("PRAGMA table_info({table})")).fetch_all(pool).await;
        match pr {
            Ok(rows) => {
                let cols: Vec<String> = rows.iter().filter_map(|r| r.try_get::<String, _>("name").ok()).collect();
                println!("PROBE existing cols: {cols:?}");
                if !cols.iter().any(|c| c == column) {
                    match sqlx::query(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}")).execute(pool).await {
                        Ok(_) => Ok(()),
                        Err(e) => Err(format!("alter err: {e}")),
                    }
                } else { Ok(()) }
            }
            Err(e) => Err(format!("pragma err: {e}")),
        }
    }
}
