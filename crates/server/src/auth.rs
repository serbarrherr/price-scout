//! Passwords, session tokens and protection against guessing them.

use std::{
    fmt::Write,
    hash::{BuildHasher, RandomState},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{
        SaltString,
        rand_core::{OsRng, RngCore},
    },
};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::Semaphore;

const MIN_PASSWORD_CHARS: usize = 12;
const MAX_PASSWORD_BYTES: usize = 256;
/// Each hash takes 19 MiB and a CPU core, so a flood of logins has to queue.
const MAX_PARALLEL_HASHES: usize = 2;

#[derive(Debug, Error)]
#[error("could not process the password")]
pub struct HashingError;

/// Hashes passwords with Argon2id, away from the threads that serve requests.
#[derive(Clone)]
pub struct Passwords {
    permits: Arc<Semaphore>,
}

impl Default for Passwords {
    fn default() -> Self {
        Self {
            permits: Arc::new(Semaphore::new(MAX_PARALLEL_HASHES)),
        }
    }
}

impl Passwords {
    pub async fn hash(&self, password: String) -> Result<String, HashingError> {
        self.run(move || hash(&password)).await?
    }

    /// Without a hash to compare with, it takes just as long to say no. This
    /// way response times do not reveal which users exist.
    pub async fn verify(
        &self,
        password: String,
        expected: Option<String>,
    ) -> Result<bool, HashingError> {
        self.run(move || {
            let Some(expected) = expected else {
                return hash(&password).map(|_| false);
            };
            let expected = PasswordHash::new(&expected).map_err(|_| HashingError)?;
            Ok(Argon2::default()
                .verify_password(password.as_bytes(), &expected)
                .is_ok())
        })
        .await?
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, HashingError> {
        let permits = self.permits.clone();
        let permit = permits.acquire_owned().await.map_err(|_| HashingError)?;
        tokio::task::spawn_blocking(move || {
            // Held until the work ends, even if the client has gone away.
            let _permit = permit;
            work()
        })
        .await
        .map_err(|_| HashingError)
    }
}

fn hash(password: &str) -> Result<String, HashingError> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|hash| hash.to_string())
        .map_err(|_| HashingError)
}

pub fn is_acceptable_password(password: &str) -> bool {
    password.chars().count() >= MIN_PASSWORD_CHARS && password.len() <= MAX_PASSWORD_BYTES
}

/// Returns the name as it is stored, or `None` if it is not valid.
pub fn normalize_name(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    let valid = (3..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
    valid.then_some(name)
}

/// A password for someone else to type once: no look-alike characters, and
/// about 59 bits of randomness.
pub fn temporary_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut password = String::new();
    while password.len() < 14 {
        if password.len() % 5 == 4 {
            password.push('-');
        }
        // Values past the alphabet are discarded, as wrapping them around would
        // make some characters more likely.
        let index = usize::from(random_bytes::<1>()[0] & 31);
        if let Some(character) = ALPHABET.get(index) {
            password.push(char::from(*character));
        }
    }
    password
}

/// Identifies a session in the database, which never sees the token itself.
pub type TokenHash = [u8; 32];

pub fn new_token() -> String {
    random_bytes::<32>()
        .iter()
        .fold(String::new(), |mut token, byte| {
            let _ = write!(token, "{byte:02x}");
            token
        })
}

/// Tokens are random, so unlike passwords they need no slow hash.
pub fn hash_token(token: &str) -> TokenHash {
    Sha256::digest(token.as_bytes()).into()
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

const FREE_ATTEMPTS: u32 = 5;
const MAX_WAIT: Duration = Duration::from_secs(60);
const SLOTS: usize = 1024;

/// Makes each failed login wait longer than the last.
///
/// It counts by user name, because behind a proxy every client has the same
/// address. Names share a fixed number of slots, so memory use is bounded.
pub struct Throttle {
    slots: Mutex<Vec<Slot>>,
    hasher: RandomState,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    attempts: u32,
    blocked_until: Option<Instant>,
}

impl Default for Throttle {
    fn default() -> Self {
        Self {
            slots: Mutex::new(vec![Slot::default(); SLOTS]),
            hasher: RandomState::new(),
        }
    }
}

impl Throttle {
    /// Counts an attempt, or refuses it if it comes too soon. Counting before
    /// the password is checked stops parallel attempts from slipping through.
    pub fn try_begin(&self, name: &str, now: Instant) -> bool {
        self.with_slot(name, |slot| {
            if slot.blocked_until.is_some_and(|until| now < until) {
                return false;
            }
            slot.attempts = slot.attempts.saturating_add(1);
            if let Some(extra) = slot.attempts.checked_sub(FREE_ATTEMPTS) {
                let wait = Duration::from_secs(1 << extra.min(6)).min(MAX_WAIT);
                slot.blocked_until = Some(now + wait);
            }
            true
        })
    }

    pub fn succeeded(&self, name: &str) {
        self.with_slot(name, |slot| *slot = Slot::default());
    }

    #[allow(clippy::cast_possible_truncation)] // Any bits do, as it is a hash.
    fn with_slot<T>(&self, name: &str, action: impl FnOnce(&mut Slot) -> T) -> T {
        let index = self.hasher.hash_one(name) as usize % SLOTS;
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        action(&mut slots[index])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn verifies_passwords() {
        let passwords = Passwords::default();
        let hash = passwords.hash("correct horse".into()).await.unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert_ne!(hash, passwords.hash("correct horse".into()).await.unwrap());

        for (password, expected, result) in [
            ("correct horse", Some(hash.clone()), true),
            ("wrong horse", Some(hash), false),
            ("correct horse", None, false),
        ] {
            let verified = passwords.verify(password.into(), expected).await;
            assert_eq!(verified.unwrap(), result);
        }
    }

    #[test]
    fn validates_names_and_passwords() {
        assert_eq!(normalize_name(" Ana.B-2 ").as_deref(), Some("ana.b-2"));
        for name in ["", "ab", "two words", "ñandú", "a'--", &"a".repeat(33)] {
            assert_eq!(normalize_name(name), None, "{name}");
        }
        assert!(is_acceptable_password("contraseña ok"));
        assert!(!is_acceptable_password("eleven char"));
        assert!(!is_acceptable_password(&"a".repeat(257)));
    }

    #[test]
    fn generates_unpredictable_secrets() {
        let password = temporary_password();
        assert!(is_acceptable_password(&password));
        assert_eq!(
            password.split('-').map(str::len).collect::<Vec<_>>(),
            [4; 3]
        );
        assert_ne!(password, temporary_password());
        assert_eq!(new_token().len(), 64);
        assert_ne!(new_token(), new_token());
    }

    #[test]
    fn slows_down_repeated_attempts() {
        let throttle = Throttle::default();
        let start = Instant::now();
        for _ in 0..FREE_ATTEMPTS {
            assert!(throttle.try_begin("ana", start));
        }
        assert!(!throttle.try_begin("ana", start));
        assert!(throttle.try_begin("ana", start + Duration::from_secs(1)));
        assert!(!throttle.try_begin("ana", start + Duration::from_secs(2)));

        // However many there have been, the wait has a limit.
        let mut now = start;
        for _ in 0..50 {
            now += MAX_WAIT;
            assert!(throttle.try_begin("ana", now));
        }
        now += MAX_WAIT;
        throttle.succeeded("ana");
        assert!(throttle.try_begin("ana", now) && throttle.try_begin("ana", now));
    }
}
