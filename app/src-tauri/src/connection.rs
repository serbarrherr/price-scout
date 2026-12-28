//! Server address and token, kept in the app's private storage.
//!
//! `PriceWorker.kt` reads the same file to check for notifications while the
//! app is closed, so keep both in step.

use std::{
    fs, io,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
};

use price_scout_client::{Client, parse_address};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    address: String,
    token: String,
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

    pub fn address(&self) -> Option<String> {
        self.lock().as_ref().map(|saved| saved.address.clone())
    }

    pub fn client(&self) -> Result<Client, String> {
        let saved = self.lock().clone().ok_or("not connected")?;
        parse_address(&saved.address)
            .and_then(|address| Client::new(address, &saved.token))
            .map_err(|error| error.to_string())
    }

    pub fn save(&self, address: &impl ToString, token: &str) -> Result<(), String> {
        let saved = Saved {
            address: address.to_string(),
            token: token.to_owned(),
        };
        self.write(&saved)
            .map_err(|_| "could not save the connection")?;
        *self.lock() = Some(saved);
        Ok(())
    }

    pub fn forget(&self) -> Result<(), String> {
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err("could not delete the connection".to_owned());
            }
            _ => {}
        }
        *self.lock() = None;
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
