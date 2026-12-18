use std::time::{SystemTime, UNIX_EPOCH};

use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;

/// 会话令牌声明。`kind` 区分门户面 / 管理面,二者不可混用。
#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,  // portal: user_id;admin: username
    pub kind: String, // "portal" | "admin"
    /// 身份角色。普通门户用户恒为 "user";只有管理员经后台签发门户令牌时为 "admin"。
    /// 该字段由服务端签名,用于门户展示「返回管理端」,不会放宽 kind 权限边界。
    #[serde(default)]
    pub role: String,
    pub exp: usize,
}

fn now() -> usize {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as usize
}

pub fn issue(secret: &str, sub: &str, kind: &str, ttl_secs: u64) -> Result<String, ApiError> {
    let role = if kind == "admin" { "admin" } else { "user" };
    issue_with_role(secret, sub, kind, role, ttl_secs)
}

fn issue_with_role(
    secret: &str,
    sub: &str,
    kind: &str,
    role: &str,
    ttl_secs: u64,
) -> Result<String, ApiError> {
    let claims = Claims {
        sub: sub.to_string(),
        kind: kind.to_string(),
        role: role.to_string(),
        exp: now() + ttl_secs as usize,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| ApiError::Internal(format!("jwt encode: {e}")))
}

/// 管理员经管理台切换到门户时签发:仍是 portal 令牌,只额外携带可切回管理端的角色。
pub fn issue_portal_for_admin(secret: &str, sub: &str, ttl_secs: u64) -> Result<String, ApiError> {
    issue_with_role(secret, sub, "portal", "admin", ttl_secs)
}

pub fn verify(secret: &str, token: &str, expected_kind: &str) -> Result<Claims, ApiError> {
    let data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &Validation::default(),
    )
    .map_err(|_| ApiError::Unauthorized)?;
    if data.claims.kind != expected_kind {
        return Err(ApiError::Unauthorized);
    }
    Ok(data.claims)
}

/// 从 `Authorization: Bearer <jwt>` 取并校验。
pub fn from_headers(
    secret: &str,
    headers: &axum::http::HeaderMap,
    expected_kind: &str,
) -> Result<Claims, ApiError> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
        .ok_or(ApiError::Unauthorized)?;
    verify(secret, token.trim(), expected_kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_portal_role_does_not_cross_token_kind_boundary() {
        let token = issue_portal_for_admin("test-secret", "admin", 60).unwrap();
        let claims = verify("test-secret", &token, "portal").unwrap();
        assert_eq!(claims.role, "admin");
        assert!(verify("test-secret", &token, "admin").is_err());
    }

    #[test]
    fn regular_portal_login_keeps_user_role() {
        let token = issue("test-secret", "user-id", "portal", 60).unwrap();
        let claims = verify("test-secret", &token, "portal").unwrap();
        assert_eq!(claims.role, "user");
    }
}
