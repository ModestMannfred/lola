//! Who is asking: an anonymous phone id, and whether that phone is unlocked as admin.
//!
//! No accounts. Every browser gets a random id in a cookie (`lola_client`) the first time it
//! talks to lola; queue entries remember the id of the phone that added them. The ids are
//! never sent back in any response, so one phone can't pose as another.
//!
//! The admin enters a PIN once (Setup tab) and gets a random token in a second cookie
//! (`lola_admin`). Tokens survive restarts (state file). The PIN is generated at the first
//! start and kept in the state directory. Requests from the Pi itself (localhost) are admin.
//!
//! This guards against party sabotage, not against someone sniffing the Wi-Fi: the page is
//! plain HTTP on the local network.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use axum::extract::{ConnectInfo, FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

const CLIENT_COOKIE: &str = "lola_client";
const ADMIN_COOKIE: &str = "lola_admin";
const MAX_FAILURES: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

pub struct Auth {
    pin_file: PathBuf,
    tokens_file: PathBuf,
    pin: Mutex<String>,
    tokens: Mutex<HashSet<String>>,
    failures: Mutex<Vec<Instant>>,
    localhost_is_admin: bool,
}

impl Auth {
    pub fn load(state_dir: &Path, localhost_is_admin: bool) -> Result<Arc<Auth>> {
        std::fs::create_dir_all(state_dir)?;
        let pin_file = state_dir.join("admin-pin");
        let tokens_file = state_dir.join("admin-tokens");
        let pin = match std::fs::read_to_string(&pin_file) {
            Ok(p) if valid_pin(p.trim()) => p.trim().to_string(),
            _ => {
                let n = u32::from_le_bytes(random_bytes::<4>()?) % 1_000_000;
                let pin = format!("{n:06}");
                write_private(&pin_file, &pin)?;
                tracing::info!("new admin PIN written to {}", pin_file.display());
                pin
            }
        };
        let tokens = std::fs::read_to_string(&tokens_file)
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|t| t.len() == 32)
            .map(String::from)
            .collect();
        Ok(Arc::new(Auth {
            pin_file,
            tokens_file,
            pin: Mutex::new(pin),
            tokens: Mutex::new(tokens),
            failures: Mutex::default(),
            localhost_is_admin,
        }))
    }

    /// Checks the PIN; on success returns a new admin token. Refuses after too many failures.
    pub fn login(&self, pin: &str) -> Result<String, LoginError> {
        {
            let mut f = self.failures.lock().unwrap();
            f.retain(|t| t.elapsed() < FAILURE_WINDOW);
            if f.len() >= MAX_FAILURES {
                return Err(LoginError::TooMany);
            }
            if pin.trim() != *self.pin.lock().unwrap() {
                f.push(Instant::now());
                tracing::warn!("wrong admin PIN");
                return Err(LoginError::Wrong);
            }
        }
        let token = hex(&random_bytes::<16>().map_err(|_| LoginError::Internal)?);
        let mut tokens = self.tokens.lock().unwrap();
        tokens.insert(token.clone());
        self.save_tokens(&tokens);
        tracing::info!("admin unlocked a phone");
        Ok(token)
    }

    pub fn logout(&self, token: &str) {
        let mut tokens = self.tokens.lock().unwrap();
        if tokens.remove(token) {
            self.save_tokens(&tokens);
        }
    }

    /// Sets a new PIN. Phones that are already unlocked stay unlocked.
    pub fn set_pin(&self, pin: &str) -> Result<()> {
        if !valid_pin(pin) {
            bail!("the PIN must have 4 to 8 digits");
        }
        write_private(&self.pin_file, pin)?;
        *self.pin.lock().unwrap() = pin.to_string();
        tracing::info!("admin PIN changed");
        Ok(())
    }

    fn is_admin_token(&self, token: &str) -> bool {
        self.tokens.lock().unwrap().contains(token)
    }

    fn save_tokens(&self, tokens: &HashSet<String>) {
        let text: String = tokens.iter().map(|t| format!("{t}\n")).collect();
        if let Err(e) = write_private(&self.tokens_file, &text) {
            tracing::warn!("saving admin tokens: {e}");
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum LoginError {
    Wrong,
    TooMany,
    Internal,
}

/// The phone making a request.
#[derive(Debug, Clone)]
pub struct Who {
    pub client: String,
    pub admin: bool,
    /// The admin cookie's token, if any (for logout).
    pub token: Option<String>,
}

impl Who {
    #[allow(clippy::result_large_err)] // the Err is the HTTP response itself
    pub fn require_admin(&self) -> Result<(), Response> {
        if self.admin { Ok(()) } else { Err(forbidden("only the admin can do that")) }
    }
}

pub fn forbidden(msg: &str) -> Response {
    (StatusCode::FORBIDDEN, msg.to_string()).into_response()
}

/// A fresh client id for this request (set by [`client_cookie`] when the browser had none).
#[derive(Clone)]
struct NewClient(String);

/// Middleware: gives every browser a `lola_client` cookie on its first request.
pub async fn client_cookie(mut req: Request, next: Next) -> Response {
    let has = cookie(req.headers(), CLIENT_COOKIE).is_some_and(|c| valid_id(&c));
    let new = if has { None } else { random_bytes::<16>().ok().map(|b| hex(&b)) };
    if let Some(id) = &new {
        req.extensions_mut().insert(NewClient(id.clone()));
    }
    let mut res = next.run(req).await;
    if let Some(id) = new {
        let c = format!("{CLIENT_COOKIE}={id}; Path=/; Max-Age=31536000; SameSite=Lax; HttpOnly");
        if let Ok(v) = HeaderValue::from_str(&c) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res
}

impl FromRequestParts<crate::web::AppState> for Who {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, st: &crate::web::AppState) -> Result<Self, Self::Rejection> {
        let client = parts
            .extensions
            .get::<NewClient>()
            .map(|n| n.0.clone())
            .or_else(|| cookie(&parts.headers, CLIENT_COOKIE).filter(|c| valid_id(c)))
            .unwrap_or_default();
        let token = cookie(&parts.headers, ADMIN_COOKIE);
        let local = st.auth.localhost_is_admin
            && parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .is_some_and(|ci| ci.0.ip().is_loopback());
        let admin = local || token.as_deref().is_some_and(|t| st.auth.is_admin_token(t));
        Ok(Who { client, admin, token })
    }
}

/// Cookie header for a successful login.
pub fn admin_cookie(token: &str) -> String {
    format!("{ADMIN_COOKIE}={token}; Path=/; Max-Age=31536000; SameSite=Lax; HttpOnly")
}

pub fn clear_admin_cookie() -> String {
    format!("{ADMIN_COOKIE}=; Path=/; Max-Age=0; SameSite=Lax; HttpOnly")
}

fn cookie(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

fn valid_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_pin(p: &str) -> bool {
    (4..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())
}

fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    use std::io::Read;
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_login_lockout_and_change() {
        let dir = tempfile::tempdir().unwrap();
        let a = Auth::load(dir.path(), false).unwrap();
        let pin = std::fs::read_to_string(dir.path().join("admin-pin")).unwrap();
        assert!(valid_pin(&pin));

        let token = a.login(&pin).unwrap();
        assert!(a.is_admin_token(&token));
        // Tokens survive a restart.
        let b = Auth::load(dir.path(), false).unwrap();
        assert!(b.is_admin_token(&token));
        b.logout(&token);
        assert!(!b.is_admin_token(&token));

        // Wrong PINs: refused, then locked out for a while even with the right one.
        for _ in 0..MAX_FAILURES {
            assert_eq!(b.login("0000000"), Err(LoginError::Wrong));
        }
        assert_eq!(b.login(&pin), Err(LoginError::TooMany));

        assert!(b.set_pin("12").is_err());
        assert!(b.set_pin("12ab").is_err());
        b.set_pin("4711").unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("admin-pin")).unwrap(), "4711");
    }

    #[test]
    fn cookies() {
        let mut h = axum::http::HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; lola_client=abc; lola_admin=xyz"));
        assert_eq!(cookie(&h, "lola_client").as_deref(), Some("abc"));
        assert_eq!(cookie(&h, "lola_admin").as_deref(), Some("xyz"));
        assert_eq!(cookie(&h, "nope"), None);
        assert!(valid_id(&"a".repeat(32)) && !valid_id("abc"));
    }
}
