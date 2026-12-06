//! The gate in front of everything. A long random secret lives in a file
//! only its owner can read. One visit to `/login?key=SECRET` trades it for a
//! cookie; every other request without that cookie gets a bare 404, so the
//! site looks like nothing is there.

use std::{
    fs,
    io::Write,
    path::Path,
    sync::{Arc, RwLock},
};

use anyhow::{Context, Result, bail};
use axum::http::{HeaderMap, Method, header};
use rand::RngCore;
use sha2::{Digest, Sha256};

pub const COOKIE: &str = "yaplite";
/// The name this cookie had before the rename. Browsers that logged in under
/// it stay logged in: it is accepted, and swapped for the new name on their
/// next request. The value (and the hash behind it) did not change.
pub const LEGACY_COOKIE: &str = "yaptext";
/// A cookie lasts this long, in seconds: 90 days.
const COOKIE_AGE: u64 = 90 * 24 * 3600;
/// The shortest secret that is accepted: 32 characters.
const MIN_SECRET: usize = 32;

#[derive(Clone)]
pub struct Auth {
    inner: Arc<RwLock<Inner>>,
}

struct Inner {
    secret: String,
    /// What the cookie holds: a hash of the secret, so the cookie never shows it.
    cookie: String,
    /// Origins besides the request's own host that may open the socket and post.
    origins: Vec<String>,
}

/// What the cookie holds for a secret. The text is kept from before the
/// rename so old cookies stay valid.
fn cookie_of(secret: &str) -> String {
    hex(&Sha256::digest(
        format!("yaptext cookie v1\0{secret}").as_bytes(),
    ))
}

impl Auth {
    pub fn new(secret: &str, origins: Vec<String>) -> Result<Self> {
        let secret = secret.trim();
        if secret.len() < MIN_SECRET {
            bail!("the secret is shorter than {MIN_SECRET} characters");
        }
        Ok(Self {
            inner: Arc::new(RwLock::new(Inner {
                secret: secret.to_owned(),
                cookie: cookie_of(secret),
                origins,
            })),
        })
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The secret, for the login link shown to someone already logged in.
    pub fn secret(&self) -> String {
        self.read().secret.clone()
    }

    /// Swaps the secret: every cookie made from the old one stops working,
    /// and so does the old login link.
    pub fn rotate(&self, secret: &str) -> Result<()> {
        if secret.len() < MIN_SECRET {
            bail!("the secret is shorter than {MIN_SECRET} characters");
        }
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        inner.secret = secret.to_owned();
        inner.cookie = cookie_of(secret);
        Ok(())
    }

    /// Lets one more origin use the socket and post (a tunnel's address), or
    /// takes it back.
    pub fn allow_origin(&self, origin: &str, allow: bool) {
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        inner.origins.retain(|o| o != origin);
        if allow {
            inner.origins.push(origin.to_owned());
        }
    }

    /// The `key` of a login, compared in constant time.
    pub fn key_ok(&self, given: &str) -> bool {
        same(self.read().secret.as_bytes(), given.as_bytes())
    }

    /// The request carries the cookie a login set.
    pub fn cookie_ok(&self, headers: &HeaderMap) -> bool {
        let inner = self.read();
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .any(|(name, value)| {
                (name == COOKIE || name == LEGACY_COOKIE)
                    && same(inner.cookie.as_bytes(), value.as_bytes())
            })
    }

    /// The request is logged in only under the old cookie name, so the
    /// response should set the new one.
    pub fn legacy_cookie_only(&self, headers: &HeaderMap) -> bool {
        let inner = self.read();
        let valid = |wanted: &str| {
            headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .flat_map(|value| value.split(';'))
                .filter_map(|pair| pair.trim().split_once('='))
                .any(|(name, value)| {
                    name == wanted && same(inner.cookie.as_bytes(), value.as_bytes())
                })
        };
        valid(LEGACY_COOKIE) && !valid(COOKIE)
    }

    /// The `Set-Cookie` of a login. It is Lax, not Strict: a login link opened
    /// from another site (a chat app) is a cross-site navigation, and a
    /// Strict cookie is not sent on the page it leads to. Lax still keeps the
    /// cookie off cross-site fetches, forms and sockets, and the origin check
    /// covers what changes anything. `secure` is for requests that came in
    /// over HTTPS, which the tunnel says with `X-Forwarded-Proto`.
    pub fn set_cookie(&self, secure: bool) -> String {
        let secure = if secure { "; Secure" } else { "" };
        format!(
            "{COOKIE}={}; Path=/; Max-Age={COOKIE_AGE}; HttpOnly; SameSite=Lax{secure}",
            self.read().cookie
        )
    }

    /// Whether a request may come from where it says it does. The socket and
    /// every request that changes something must name an `Origin`, and it
    /// must be this site's own host (or one listed in `YAPLITE_ORIGINS`).
    /// Plain page and data reads need no `Origin`: a browser sends none for
    /// a same-site navigation.
    pub fn origin_ok(&self, method: &Method, headers: &HeaderMap) -> bool {
        let upgrade = headers.contains_key(header::UPGRADE);
        let reads = method == Method::GET || method == Method::HEAD;
        let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
            return reads && !upgrade;
        };
        if self.read().origins.iter().any(|allowed| allowed == origin) {
            return true;
        }
        let Some(authority) = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
        else {
            return false;
        };
        let host = headers
            .get("x-forwarded-host")
            .or_else(|| headers.get(header::HOST))
            .and_then(|v| v.to_str().ok());
        host == Some(authority)
    }
}

/// Constant-time equality, for secrets.
fn same(a: &[u8], b: &[u8]) -> bool {
    let mut difference = a.len() ^ b.len();
    for (x, y) in a.iter().zip(b.iter().cycle()) {
        difference |= usize::from(x ^ y);
    }
    difference == 0 && !b.is_empty()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// A new random secret: 64 hex characters.
pub fn new_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex(&bytes)
}

/// Replaces the secret file's content with a new secret, as private as the
/// first (written beside it and moved over it), and returns it.
pub fn replace(path: &Path) -> Result<String> {
    let secret = new_secret();
    let part = path.with_extension("new");
    let _ = fs::remove_file(&part);
    let mut file = crate::perm::create_private(&part)
        .with_context(|| format!("cannot create {}", part.display()))?;
    file.write_all(secret.as_bytes())?;
    drop(file);
    fs::rename(&part, path)?;
    Ok(secret)
}

/// Reads the secret, making it the first time. The file must be readable by
/// its owner alone.
pub fn load_or_create(path: &Path) -> Result<String> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            crate::perm::private_dir(parent);
        }
        let mut file = crate::perm::create_private(path)
            .with_context(|| format!("cannot create {}", path.display()))?;
        file.write_all(new_secret().as_bytes())?;
    }
    if let Some(mode) = crate::perm::open_mode(path)? {
        bail!(
            "the secret file {} is readable by others (mode {:o}); run chmod 600 on it",
            path.display(),
            mode
        );
    }
    Ok(fs::read_to_string(path)?.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

    fn auth() -> Auth {
        Auth::new(SECRET, vec!["https://chat.example.com".into()]).unwrap()
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn short_secrets_are_refused() {
        assert!(Auth::new("short", vec![]).is_err());
    }

    #[test]
    fn the_old_cookie_name_still_logs_in() {
        let auth = auth();
        let value = auth
            .set_cookie(false)
            .split(';')
            .next()
            .and_then(|pair| pair.split_once('='))
            .map(|(_, value)| value.to_owned())
            .unwrap();
        let old = headers(&[("cookie", &format!("{LEGACY_COOKIE}={value}"))]);
        let new = headers(&[("cookie", &format!("{COOKIE}={value}"))]);
        assert!(auth.cookie_ok(&old) && auth.cookie_ok(&new));
        assert!(auth.legacy_cookie_only(&old));
        assert!(!auth.legacy_cookie_only(&new));
        let both = headers(&[(
            "cookie",
            &format!("{LEGACY_COOKIE}={value}; {COOKIE}={value}"),
        )]);
        assert!(!auth.legacy_cookie_only(&both));
        // A wrong value under the old name is no better than under the new.
        assert!(!auth.cookie_ok(&headers(&[("cookie", &format!("{LEGACY_COOKIE}=nope"))])));
        assert!(!auth.legacy_cookie_only(&headers(&[("cookie", "yaptext=nope")])));
    }

    #[test]
    fn a_new_secret_ends_every_old_cookie_and_link() {
        let auth = auth();
        let old = auth.set_cookie(false).split(';').next().unwrap().to_owned();
        let fresh = new_secret();
        auth.rotate(&fresh).unwrap();
        assert!(!auth.cookie_ok(&headers(&[("cookie", &old)])));
        assert!(!auth.key_ok(SECRET) && auth.key_ok(&fresh) && auth.secret() == fresh);
        let new = auth.set_cookie(false).split(';').next().unwrap().to_owned();
        assert!(auth.cookie_ok(&headers(&[("cookie", &new)])));
        assert!(auth.rotate("short").is_err());
        // A copy shares it: the app's state and the setup page see one secret.
        let copy = auth.clone();
        assert!(copy.key_ok(&fresh));
        // Origins can be added and taken back while it runs.
        auth.allow_origin("https://a.trycloudflare.com", true);
        let from = headers(&[("host", "x:1"), ("origin", "https://a.trycloudflare.com")]);
        assert!(copy.origin_ok(&Method::POST, &from));
        auth.allow_origin("https://a.trycloudflare.com", false);
        assert!(!copy.origin_ok(&Method::POST, &from));
    }

    #[test]
    fn compares_keys_exactly() {
        let auth = auth();
        assert!(auth.key_ok(SECRET));
        assert!(!auth.key_ok(""));
        assert!(!auth.key_ok(&SECRET[..SECRET.len() - 1]));
        assert!(!auth.key_ok(&format!("{SECRET}0")));
        assert!(!auth.key_ok("0123456789abcdef0123456789abcdef0123456789abcdeX"));
    }

    #[test]
    fn the_cookie_is_not_the_secret() {
        let auth = auth();
        let cookie = auth.set_cookie(false);
        assert!(!cookie.contains(SECRET));
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
        assert!(!cookie.contains("Secure"));
        assert!(auth.set_cookie(true).contains("; Secure"));
    }

    #[test]
    fn accepts_only_its_own_cookie() {
        let auth = auth();
        let value = auth.set_cookie(false);
        let own = value.split(';').next().unwrap().to_owned();
        assert!(auth.cookie_ok(&headers(&[("cookie", &own)])));
        assert!(auth.cookie_ok(&headers(&[("cookie", &format!("a=b; {own}; c=d"))])));
        assert!(!auth.cookie_ok(&headers(&[("cookie", "yaplite=nope")])));
        assert!(!auth.cookie_ok(&headers(&[("cookie", &format!("yaplite={SECRET}"))])));
        assert!(!auth.cookie_ok(&headers(&[("cookie", "yaplite=")])));
        assert!(!auth.cookie_ok(&HeaderMap::new()));
    }

    #[test]
    fn origins_must_match_the_host() {
        let auth = auth();
        let ws = |origin: Option<&str>, host: &str| {
            let mut pairs = vec![("host", host), ("upgrade", "websocket")];
            if let Some(origin) = origin {
                pairs.push(("origin", origin));
            }
            auth.origin_ok(&Method::GET, &headers(&pairs))
        };
        assert!(ws(Some("http://127.0.0.1:8095"), "127.0.0.1:8095"));
        assert!(ws(Some("https://chat.example.com"), "127.0.0.1:8095"));
        assert!(!ws(Some("https://evil.example"), "127.0.0.1:8095"));
        assert!(!ws(
            Some("https://127.0.0.1:8095.evil.example"),
            "127.0.0.1:8095"
        ));
        assert!(!ws(Some("null"), "127.0.0.1:8095"));
        assert!(!ws(None, "127.0.0.1:8095"), "the socket needs an Origin");
    }

    #[test]
    fn posts_need_an_origin_but_reads_do_not() {
        let auth = auth();
        let bare = headers(&[("host", "127.0.0.1:8095")]);
        assert!(auth.origin_ok(&Method::GET, &bare));
        assert!(!auth.origin_ok(&Method::POST, &bare));
        let same = headers(&[("host", "a:1"), ("origin", "http://a:1")]);
        assert!(auth.origin_ok(&Method::POST, &same));
        let other = headers(&[("host", "a:1"), ("origin", "http://b:1")]);
        assert!(!auth.origin_ok(&Method::POST, &other));
        assert!(!auth.origin_ok(&Method::GET, &other));
    }

    #[test]
    fn makes_a_private_secret_once() {
        let dir = std::env::temp_dir().join(format!("yaplite-auth-{}", std::process::id()));
        let path = dir.join("secret");
        let first = load_or_create(&path).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(load_or_create(&path).unwrap(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(load_or_create(&path).is_err());
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
