//! GitHub OAuth App 快捷登录的最小客户端。
//! 只负责授权 URL、授权码换令牌、读取 GitHub 稳定身份和已验证邮箱。

use serde::Deserialize;
use url::Url;

use crate::config::GithubOAuthConfig;

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubUser {
    id: u64,
    login: String,
}

#[derive(Debug, Deserialize)]
struct GitHubEmail {
    email: String,
    primary: bool,
    verified: bool,
}

pub fn authorize_url(cfg: &GithubOAuthConfig, state: &str) -> anyhow::Result<String> {
    let mut url = Url::parse("https://github.com/login/oauth/authorize")?;
    url.query_pairs_mut()
        .append_pair("client_id", cfg.client_id.trim())
        .append_pair("redirect_uri", cfg.redirect_uri.trim())
        .append_pair("scope", "read:user user:email")
        .append_pair("state", state);
    Ok(url.to_string())
}

/// 用一次性授权码在服务端换取 access token。
pub async fn exchange_code(http: &reqwest::Client, cfg: &GithubOAuthConfig, code: &str) -> anyhow::Result<String> {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", cfg.client_id.trim())
        .append_pair("client_secret", cfg.client_secret.trim())
        .append_pair("code", code)
        .append_pair("redirect_uri", cfg.redirect_uri.trim())
        .finish();
    let r = http.post("https://github.com/login/oauth/access_token")
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form)
        .send().await?;
    let status = r.status();
    let body: TokenResponse = r.json().await?;
    if let Some(tok) = body.access_token.filter(|s| !s.is_empty()) {
        return Ok(tok);
    }
    let detail = body.error_description.or(body.error).unwrap_or_else(|| "GitHub 未返回 access token".into());
    anyhow::bail!("GitHub 授权失败({status}): {detail}")
}

/// 返回 GitHub 不可变数字 ID 与 login;后续绑定必须使用数字 ID,不能使用可改用户名。
pub async fn fetch_user(http: &reqwest::Client, token: &str) -> anyhow::Result<(u64, String)> {
    let r = http.get("https://api.github.com/user")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(reqwest::header::USER_AGENT, "Relay-OAuth")
        .bearer_auth(token)
        .send().await?;
    if !r.status().is_success() { anyhow::bail!("读取 GitHub 用户失败: HTTP {}", r.status()); }
    let u: GitHubUser = r.json().await?;
    Ok((u.id, u.login))
}

/// 只接受 GitHub 标记为 verified 的邮箱;优先 primary。
pub async fn fetch_verified_email(http: &reqwest::Client, token: &str) -> anyhow::Result<String> {
    let r = http.get("https://api.github.com/user/emails")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(reqwest::header::USER_AGENT, "Relay-OAuth")
        .bearer_auth(token)
        .send().await?;
    if !r.status().is_success() { anyhow::bail!("读取 GitHub 邮箱失败: HTTP {}", r.status()); }
    let rows: Vec<GitHubEmail> = r.json().await?;
    rows.iter().find(|e| e.primary && e.verified)
        .or_else(|| rows.iter().find(|e| e.verified))
        .map(|e| e.email.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .ok_or_else(|| anyhow::anyhow!("GitHub 账户没有已验证邮箱,请先在 GitHub 验证邮箱"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorize_url_contains_required_oauth_fields() {
        let cfg = GithubOAuthConfig {
            enabled: true, client_id: "cid".into(), client_secret: "secret".into(),
            redirect_uri: "https://relay.example/portal/api/auth/github/callback".into(),
        };
        let u = authorize_url(&cfg, "state-123").unwrap();
        assert!(u.starts_with("https://github.com/login/oauth/authorize?"));
        assert!(u.contains("client_id=cid"));
        assert!(u.contains("state=state-123"));
        assert!(u.contains("scope=read%3Auser+user%3Aemail"));
        assert!(!u.contains("secret"));
    }

    #[test]
    fn oauth_ready_requires_enabled_and_all_fields() {
        let mut cfg = GithubOAuthConfig { enabled: true, client_id: "a".into(), client_secret: "b".into(), redirect_uri: "https://x/cb".into() };
        assert!(cfg.ready());
        cfg.client_secret.clear();
        assert!(!cfg.ready());
        cfg.client_secret = "b".into(); cfg.enabled = false;
        assert!(!cfg.ready());
    }
}
