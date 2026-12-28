//! Settings, read from environment variables.

use std::{env, net::SocketAddr, path::PathBuf, time::Duration};

use thiserror::Error;

/// Checking more often would only get the server blocked by the stores.
const MIN_INTERVAL_MINUTES: u64 = 30;

#[derive(Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub database: PathBuf,
    pub check_interval: Duration,
}

#[derive(Debug, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("{0} is not valid: {1}")]
    Invalid(&'static str, &'static str),
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::read(|name| env::var(name).ok())
    }

    fn read(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let optional = |name| get(name).filter(|value| !value.trim().is_empty());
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
                .unwrap_or("127.0.0.1:9929")
                .parse()
                .map_err(|_| ConfigError::Invalid("BIND_ADDRESS", "use <ip>:<port>"))?,
            database: optional("DATABASE_PATH")
                .unwrap_or_else(|| "price-scout.db".to_owned())
                .into(),
            check_interval: Duration::from_secs(minutes * 60),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(values: &[(&str, &str)]) -> Result<Config, ConfigError> {
        Config::read(|name| {
            let mut values = values.iter();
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
    }

    #[test]
    fn rejects_unsafe_values() {
        for (name, value) in [
            ("CHECK_INTERVAL_MINUTES", "1"),
            ("CHECK_INTERVAL_MINUTES", "often"),
            ("BIND_ADDRESS", "localhost"),
        ] {
            assert!(read(&[(name, value)]).is_err(), "{name}={value}");
        }
    }
}
