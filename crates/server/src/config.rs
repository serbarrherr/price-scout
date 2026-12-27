//! Settings, read from environment variables.

use std::{env, net::SocketAddr, path::PathBuf, time::Duration};

use thiserror::Error;
use url::Url;

const MIN_TOKEN_LENGTH: usize = 32;
/// Checking more often would only get the server blocked by the stores.
const MIN_INTERVAL_MINUTES: u64 = 30;

// `Debug` is not derived on purpose: these types hold secrets.
pub struct Config {
    pub bind: SocketAddr,
    pub database: PathBuf,
    pub api_token: String,
    pub check_interval: Duration,
    pub ntfy: Ntfy,
}

pub struct Ntfy {
    pub url: Url,
    pub topic: String,
    pub token: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("{0} is not set")]
    Missing(&'static str),
    #[error("{0} is not valid: {1}")]
    Invalid(&'static str, &'static str),
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::read(|name| env::var(name).ok())
    }

    fn read(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let optional = |name| get(name).filter(|value| !value.trim().is_empty());
        let required = |name| optional(name).ok_or(ConfigError::Missing(name));

        let api_token = required("API_TOKEN")?;
        if api_token.len() < MIN_TOKEN_LENGTH {
            return Err(ConfigError::Invalid(
                "API_TOKEN",
                "use at least 32 characters",
            ));
        }
        let minutes = optional("CHECK_INTERVAL_MINUTES")
            .map_or(Ok(240), |value| value.parse())
            .ok()
            .filter(|minutes| (MIN_INTERVAL_MINUTES..=60 * 24 * 7).contains(minutes))
            .ok_or(ConfigError::Invalid(
                "CHECK_INTERVAL_MINUTES",
                "use a number between 30 and 10080",
            ))?;

        Ok(Self {
            bind: optional("BIND_ADDRESS")
                .as_deref()
                .unwrap_or("127.0.0.1:8080")
                .parse()
                .map_err(|_| ConfigError::Invalid("BIND_ADDRESS", "use <ip>:<port>"))?,
            database: optional("DATABASE_PATH")
                .unwrap_or_else(|| "price-scout.db".to_owned())
                .into(),
            api_token,
            check_interval: Duration::from_secs(minutes * 60),
            ntfy: Ntfy {
                url: required("NTFY_URL")?
                    .parse()
                    .ok()
                    .filter(|url: &Url| matches!(url.scheme(), "http" | "https"))
                    .ok_or(ConfigError::Invalid("NTFY_URL", "use an http(s) URL"))?,
                topic: required("NTFY_TOPIC")?,
                token: optional("NTFY_TOKEN"),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn read(overrides: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let defaults = [
            ("API_TOKEN", TOKEN),
            ("NTFY_URL", "http://ntfy"),
            ("NTFY_TOPIC", "prices"),
        ];
        Config::read(|name| {
            let mut values = overrides.iter().chain(&defaults);
            values
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn has_safe_defaults() {
        let config = read(&[]).unwrap();
        assert!(config.bind.ip().is_loopback());
        assert_eq!(config.check_interval, Duration::from_secs(4 * 60 * 60));
        assert!(config.ntfy.token.is_none());
    }

    #[test]
    fn rejects_missing_or_unsafe_values() {
        for (name, value) in [
            ("API_TOKEN", ""),
            ("API_TOKEN", "short"),
            ("CHECK_INTERVAL_MINUTES", "1"),
            ("CHECK_INTERVAL_MINUTES", "often"),
            ("BIND_ADDRESS", "localhost"),
            ("NTFY_URL", "ntfy.sh"),
            ("NTFY_TOPIC", " "),
        ] {
            assert!(read(&[(name, value)]).is_err(), "{name}={value}");
        }
    }
}
