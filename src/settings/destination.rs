//! Only a loopback port reaches the native HTTP client. External URLs have a
//! deliberately small grammar, independent of the transport's URL parser.
use crate::{Error, Result, error::require};
use serde_json::Value;

/// Validated loopback or external HTTPS provider destination.
#[derive(Clone)]
pub enum Destination {
    /// Numeric IPv4 loopback port (`http://127.0.0.1:PORT/v1`).
    Local(u16),
    /// External HTTPS base URL ending in `/v1` with optional launch key variable name.
    Https {
        /// Base URL without trailing slash.
        base: String,
        /// Explicit or default (443) TCP port.
        port: u16,
        /// Launch environment variable holding the bearer token, never the token itself.
        key_env: Option<String>,
    },
}

fn port(s: &str) -> Result<u16> {
    require!(
        config,
        s.bytes().all(|b| b.is_ascii_digit()),
        "expected numeric port"
    );
    s.parse()
        .ok()
        .filter(|n| *n != 0)
        .ok_or_else(|| Error::config("invalid port"))
}

impl Destination {
    pub(super) fn parse(value: &Value, worker: bool) -> Result<Self> {
        let url = value["url"]
            .as_str()
            .ok_or_else(|| Error::config("provider URL required"))?
            .trim_end_matches('/');
        require!(
            config,
            value["protocol"].is_null() || value["protocol"] == "openai",
            "only OpenAI Chat Completions is supported"
        );
        for key in ["api_key", "key", "token", "key_ref", "password", "headers"] {
            require!(
                config,
                value[key].is_null(),
                "use key_env for HTTPS authentication"
            );
        }
        if let Some(s) = url.strip_prefix("http://127.0.0.1:") {
            require!(config, value["key_env"].is_null(), "key_env requires HTTPS");
            return Ok(Self::Local(port(
                s.strip_suffix("/v1")
                    .ok_or_else(|| Error::config("expected /v1"))?,
            )?));
        }
        require!(config, !worker, "worker requires numeric HTTP loopback");
        let rest = url
            .strip_prefix("https://")
            .ok_or_else(|| Error::config("expected http://127.0.0.1:PORT/v1 or HTTPS"))?;
        require!(config, url.len() <= 512, "URL too long");
        let (authority, path) = rest
            .split_once('/')
            .ok_or_else(|| Error::config("include a base path ending in /v1"))?;
        let (host, port) = match authority.split_once(':') {
            Some((host, n)) => (host, port(n)?),
            None => (authority, 443),
        };
        require!(
            config,
            host.len() <= 253
                && host.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                }),
            "invalid HTTPS host"
        );
        require!(
            config,
            path.split('/').next_back() == Some("v1")
                && path.split('/').all(|s| !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))),
            "invalid path · expected /v1 or e.g. /api/v1"
        );
        let key_env = if value["key_env"].is_null() {
            None
        } else {
            let name = value["key_env"]
                .as_str()
                .ok_or_else(|| Error::config("expected an environment variable name"))?;
            require!(
                config,
                name.len() <= 128
                    && name
                        .as_bytes()
                        .first()
                        .is_some_and(|b| b.is_ascii_uppercase() || *b == b'_')
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'),
                "expected uppercase KEY_ENV name, never a credential"
            );
            Some(name.to_owned())
        };
        Ok(Self::Https {
            base: url.into(),
            port,
            key_env,
        })
    }

    /// Render the normalized base URL without trailing slash.
    pub fn url(&self) -> String {
        match self {
            Self::Local(p) => format!("http://127.0.0.1:{p}/v1"),
            Self::Https { base, .. } => base.clone(),
        }
    }

    /// TCP port associated with this destination.
    pub fn port(&self) -> u16 {
        match self {
            Self::Local(p) | Self::Https { port: p, .. } => *p,
        }
    }
}

#[test]
fn rejects_ambiguous_or_credential_bearing_destinations() {
    use serde_json::json;
    for u in [
        "https://user:pass@host/v1",
        "https://test/v1?key=x",
        "https://foo/../v1",
        "https://a/v1#fragment",
        "https://a/b%0a/v1",
        "https://[::1]/v1",
        "https://x\n/v1",
        "https://a:0/v1",
        "http://host/v1",
    ] {
        assert!(Destination::parse(&json!({"url":u}), false).is_err(), "{u}");
    }
    let v = json!({"url":"https://remote.example:8443/api/v1","key_env":"WEFT_TEST_KEY"});
    assert_eq!(Destination::parse(&v, false).unwrap().port(), 8443);
    assert!(Destination::parse(&v, true).is_err());
    for key in ["sk-secret", "A\nB", "", "99TEST"] {
        let mut bad = v.clone();
        bad["key_env"] = json!(key);
        assert!(Destination::parse(&bad, false).is_err());
    }
}
