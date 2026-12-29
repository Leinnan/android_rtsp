//! Login checks: HTTP/RTSP Digest (RFC 2617, MD5, `qop=auth`) and the
//! WS-Security `UsernameToken` many ONVIF clients use.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use md5::{Digest as _, Md5};
use sha1::Sha1;

/// How long a nonce is accepted for separate HTTP requests.
const NONCE_LIFETIME: Duration = Duration::from_secs(300);
/// How far a `UsernameToken`'s creation time may be from this clock.
const TOKEN_WINDOW_SECS: i64 = 300;

/// What a login check decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The username and password are right.
    Granted,
    /// No usable credentials came with the request.
    Missing,
    /// Right credentials for a nonce that has expired.
    Stale,
    /// Wrong username or password.
    Wrong,
}

/// The camera's one login.
pub struct Login {
    username: String,
    password: String,
    /// Signs nonces, so they need no storage.
    secret: [u8; 16],
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Login(<redacted>)")
    }
}

const REALM: &str = "camera";

impl Login {
    pub fn new(username: String, password: String) -> Self {
        Self {
            username,
            password,
            secret: rand::random(),
        }
    }

    /// A `WWW-Authenticate` value with a fresh nonce.
    pub fn challenge(&self, stale: bool) -> String {
        let nonce = self.nonce_for(now_secs());
        let stale = if stale { ", stale=true" } else { "" };
        format!(r#"Digest realm="{REALM}", nonce="{nonce}", algorithm=MD5, qop="auth"{stale}"#)
    }

    fn nonce_for(&self, secs: u64) -> String {
        let mut hash = Sha1::new();
        hash.update(self.secret);
        hash.update(secs.to_be_bytes());
        hash.update(self.secret);
        let digest = hash.finalize();
        let hex = encode_hex::<40>(&digest);
        let hex = std::str::from_utf8(&hex).unwrap_or_default();
        format!("{secs:x}-{hex}")
    }

    /// Checks an `Authorization` header. `any_age` accepts this server's
    /// older nonces, for a connection that has already logged in.
    pub fn check_digest(
        &self,
        method: &str,
        request_uri: &str,
        header: Option<&str>,
        any_age: bool,
    ) -> Verdict {
        let Some(fields) = header.and_then(digest_fields) else {
            return Verdict::Missing;
        };
        let field = |name: &str| fields.get(name).map_or("", String::as_str);
        let realm = field("realm");
        if !realm.is_empty() && realm != REALM {
            return Verdict::Wrong;
        }
        let algorithm = field("algorithm");
        if !algorithm.is_empty() && !algorithm.eq_ignore_ascii_case("MD5") {
            return Verdict::Wrong;
        }
        let uri = field("uri");
        if !request_uri.is_empty() && !uri_matches(uri, request_uri) {
            return Verdict::Wrong;
        }
        let nonce = field("nonce");
        let Some(created) = nonce
            .split_once('-')
            .and_then(|(secs, _)| u64::from_str_radix(secs, 16).ok())
            .filter(|secs| equal(&self.nonce_for(*secs), nonce))
        else {
            // A nonce of an earlier run: let the client retry with a new one.
            return Verdict::Stale;
        };
        let ha1 = md5_hex(&[self.username.as_str(), ":", REALM, ":", &self.password]);
        let ha2 = md5_hex(&[method, ":", uri]);
        let expected = match field("qop") {
            "" => md5_hex(&[
                std::str::from_utf8(&ha1).unwrap_or_default(),
                ":",
                nonce,
                ":",
                std::str::from_utf8(&ha2).unwrap_or_default(),
            ]),
            "auth" => md5_hex(&[
                std::str::from_utf8(&ha1).unwrap_or_default(),
                ":",
                nonce,
                ":",
                field("nc"),
                ":",
                field("cnonce"),
                ":auth:",
                std::str::from_utf8(&ha2).unwrap_or_default(),
            ]),
            _ => return Verdict::Wrong,
        };
        let expected = std::str::from_utf8(&expected).unwrap_or_default();
        let user_matches = equal(field("username"), &self.username);
        if !equal(expected, &field("response").to_ascii_lowercase()) || !user_matches {
            return Verdict::Wrong;
        }
        if !any_age && now_secs().saturating_sub(created) > NONCE_LIFETIME.as_secs() {
            return Verdict::Stale;
        }
        Verdict::Granted
    }

    /// Checks a WS-Security `UsernameToken` with a password digest.
    /// Nonce replay within [`TOKEN_WINDOW_SECS`] is not tracked.
    pub fn check_token(&self, token: &UsernameToken) -> Verdict {
        use time::format_description::well_known::Rfc3339;
        let Ok(nonce) = BASE64.decode(token.nonce.trim()) else {
            return Verdict::Wrong;
        };
        let created = token.created.trim();
        let mut hash = Sha1::new();
        hash.update(&nonce);
        hash.update(created.as_bytes());
        hash.update(self.password.as_bytes());
        let expected = BASE64.encode(hash.finalize());
        let user_matches = equal(token.username.trim(), &self.username);
        if !equal(&expected, token.digest.trim()) || !user_matches {
            return Verdict::Wrong;
        }
        let Ok(created) = time::OffsetDateTime::parse(created, &Rfc3339) else {
            return Verdict::Wrong;
        };
        let now = i64::try_from(now_secs()).unwrap_or(i64::MAX);
        if (created.unix_timestamp() - now).abs() > TOKEN_WINDOW_SECS {
            return Verdict::Wrong;
        }
        Verdict::Granted
    }
}

/// The fields of a WS-Security `UsernameToken`, as sent.
#[derive(Default, Clone)]
pub struct UsernameToken {
    pub username: String,
    pub digest: String,
    pub nonce: String,
    pub created: String,
}

/// Splits `Digest key="value", key=value` into its fields.
fn digest_fields(header: &str) -> Option<HashMap<String, String>> {
    let (scheme, mut rest) = header.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("digest") {
        return None;
    }
    let mut fields = HashMap::new();
    loop {
        rest = rest.trim_start_matches([' ', ',', '\t']);
        let Some((key, after)) = rest.split_once('=') else {
            return Some(fields);
        };
        let value;
        if let Some(quoted) = after.trim_start().strip_prefix('"') {
            let mut text = String::new();
            let mut chars = quoted.char_indices();
            let end = loop {
                match chars.next()? {
                    (_, '\\') => text.push(chars.next()?.1),
                    (index, '"') => break index + 1,
                    (_, other) => text.push(other),
                }
            };
            value = text;
            rest = &quoted[end..];
        } else {
            let end = after.find(',').unwrap_or(after.len());
            value = after[..end].trim().to_string();
            rest = &after[end..];
        }
        fields.insert(key.trim().to_ascii_lowercase(), value);
    }
}

/// Compares without stopping at the first difference.
fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn encode_hex<const N: usize>(bytes: &[u8]) -> [u8; N] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; N];
    for (index, &byte) in bytes.iter().enumerate() {
        out[index * 2] = HEX[usize::from(byte >> 4)];
        out[index * 2 + 1] = HEX[usize::from(byte & 0x0F)];
    }
    out
}

fn md5_hex(parts: &[&str]) -> [u8; 32] {
    let mut hash = Md5::new();
    for part in parts {
        hash.update(part.as_bytes());
    }
    encode_hex(&hash.finalize())
}

fn uri_matches(auth_uri: &str, request_uri: &str) -> bool {
    auth_uri == request_uri
        || (!auth_uri.is_empty() && path_and_query(auth_uri) == path_and_query(request_uri))
}

fn path_and_query(uri: &str) -> &str {
    match uri.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |idx| &rest[idx..]),
        None => uri,
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> Login {
        Login::new("admin".into(), "pa\"ss, wörd".into())
    }

    fn answer(challenge: &str, user: &str, password: &str) -> String {
        let mut prompt = digest_auth::parse(challenge).unwrap();
        let context = digest_auth::AuthContext::new_with_method(
            user,
            password,
            "rtsp://h/live",
            Option::<&[u8]>::None,
            digest_auth::HttpMethod::from("DESCRIBE"),
        );
        prompt.respond(&context).unwrap().to_string()
    }

    #[test]
    fn accepts_the_right_login_only() {
        let login = login();
        let uri = "rtsp://h/live";
        let check = |header: &str| login.check_digest("DESCRIBE", uri, Some(header), false);
        let challenge = login.challenge(false);
        let good = answer(&challenge, "admin", "pa\"ss, wörd");
        assert_eq!(check(&good), Verdict::Granted);
        assert_eq!(
            login.check_digest("PLAY", uri, Some(&good), false),
            Verdict::Wrong
        );
        assert_eq!(
            login.check_digest("DESCRIBE", "rtsp://h/other", Some(&good), false),
            Verdict::Wrong
        );
        assert_eq!(check(&answer(&challenge, "admin", "no")), Verdict::Wrong);
        assert_eq!(
            check(&answer(&challenge, "root", "pa\"ss, wörd")),
            Verdict::Wrong
        );
        assert_eq!(
            login.check_digest("DESCRIBE", uri, None, false),
            Verdict::Missing
        );
        assert_eq!(check("Basic YTpi"), Verdict::Missing);
        assert_eq!(check("Digest username=\"admin"), Verdict::Missing);
        let other_run = self::login().challenge(false);
        assert_eq!(
            check(&answer(&other_run, "admin", "pa\"ss, wörd")),
            Verdict::Stale
        );
    }

    #[test]
    fn old_nonces_are_stale_unless_the_connection_logged_in() {
        let login = login();
        let nonce = login.nonce_for(now_secs() - 1000);
        let challenge =
            format!(r#"Digest realm="camera", nonce="{nonce}", algorithm=MD5, qop="auth""#);
        let header = answer(&challenge, "admin", "pa\"ss, wörd");
        assert_eq!(
            login.check_digest("DESCRIBE", "rtsp://h/live", Some(&header), false),
            Verdict::Stale
        );
        assert_eq!(
            login.check_digest("DESCRIBE", "rtsp://h/live", Some(&header), true),
            Verdict::Granted
        );
    }

    #[test]
    fn username_tokens_need_the_password_and_a_current_time() {
        use time::format_description::well_known::Rfc3339;
        let token = |password: &str, at: time::OffsetDateTime| {
            let created = at.format(&Rfc3339).unwrap();
            let mut hash = Sha1::new();
            hash.update(b"nonce");
            hash.update(&created);
            hash.update(password);
            UsernameToken {
                username: "admin".into(),
                digest: BASE64.encode(hash.finalize()),
                nonce: BASE64.encode(b"nonce"),
                created,
            }
        };
        let login = login();
        let now = time::OffsetDateTime::now_utc();
        let password = "pa\"ss, wörd";
        assert_eq!(login.check_token(&token(password, now)), Verdict::Granted);
        assert_eq!(login.check_token(&token("no", now)), Verdict::Wrong);
        let old = now - time::Duration::hours(1);
        assert_eq!(login.check_token(&token(password, old)), Verdict::Wrong);
    }
}
