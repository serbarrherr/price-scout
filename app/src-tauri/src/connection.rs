//! Server address and session, kept in the app's private storage.
//!
//! `PriceWorker.kt` reads the same file to check for notifications while the
//! app is closed, so keep both in step.

use std::{
    fs, io,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
};

use price_scout_client::{Client, ClientError, Session, User, parse_address};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    address: String,
    /// Without it, the address only saves typing it again to log in.
    #[serde(flatten)]
    session: Option<SavedSession>,
}

#[derive(Clone, Serialize, Deserialize)]
struct SavedSession {
    token: String,
    user: User,
}

/// What the interface needs to know. The token never reaches it.
#[derive(Serialize)]
pub struct Status {
    address: String,
    user: Option<User>,
}

pub struct Connection {
    file: PathBuf,
    saved: Mutex<Option<Saved>>,
}

impl Connection {
    pub fn load(file: PathBuf) -> Self {
        let saved = fs::read(&file)
            .ok()
            .and_then(|content| serde_json::from_slice(&content).ok());
        Self {
            file,
            saved: Mutex::new(saved),
        }
    }

    pub fn status(&self) -> Option<Status> {
        self.lock().as_ref().map(|saved| Status {
            address: saved.address.clone(),
            user: saved.session.as_ref().map(|session| session.user.clone()),
        })
    }

    pub fn client(&self) -> Result<Client, ClientError> {
        let saved = self.lock().clone();
        let Some(Saved {
            address,
            session: Some(session),
        }) = saved
        else {
            return Err(ClientError::Unauthorized);
        };
        Client::new(parse_address(&address)?, session.token)
    }

    pub fn start(&self, address: &impl ToString, session: Session) -> Result<(), String> {
        self.save(Saved {
            address: address.to_string(),
            session: Some(SavedSession {
                token: session.token,
                user: session.user,
            }),
        })
    }

    /// Notes that the user no longer has a temporary password.
    pub fn password_changed(&self) -> Result<(), String> {
        let saved = self.lock().clone();
        let Some(mut saved) = saved else {
            return Ok(());
        };
        if let Some(session) = &mut saved.session {
            session.user.must_change_password = false;
        }
        self.save(saved)
    }

    /// Forgets the session but not the address.
    pub fn end(&self) -> Result<(), String> {
        let saved = self.lock().clone();
        let Some(mut saved) = saved else {
            return Ok(());
        };
        saved.session = None;
        self.save(saved)
    }

    fn save(&self, saved: Saved) -> Result<(), String> {
        self.write(&saved)
            .map_err(|_| "could not save the session")?;
        *self.lock() = Some(saved);
        Ok(())
    }

    /// Replaces the file in one step, so the worker never reads half of it.
    fn write(&self, saved: &Saved) -> io::Result<()> {
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let draft = self.file.with_extension("tmp");
        fs::write(&draft, serde_json::to_vec(saved)?)?;
        fs::rename(draft, &self.file)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Saved>> {
        self.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
