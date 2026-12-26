//! What the paired browsers may do with the vault.

use std::path::Path;
use std::sync::Arc;

use oriel_bridge::{Bridge, BridgeError, Desk, Show};

use crate::bridge::Events;
use crate::service::{Event, LockReason};
use crate::vault::Vault;
use crate::{Secret, ServiceError};

/// That it is really the user who lets a browser in while the vault is open.
pub enum Proof {
    /// The user has opened the vault for this browser just now.
    Unlocked,
    Password(Secret),
    Fingerprint {
        pin: Option<Secret>,
    },
}

/// The vault as the bridge sees it.
struct OpenVault {
    vault: Arc<Vault>,
    events: Events<Event>,
}

impl Desk for OpenVault {
    fn seal(&self, response_key: &[u8]) -> Option<(String, Vec<u8>)> {
        self.vault.seal_session(response_key).ok()
    }
    fn lock(&self) {
        if self.vault.lock() {
            self.events.emit(Event::Locked(LockReason::Browser));
        }
    }
    fn changed(&self) {
        self.events.emit(Event::BrowsersChanged);
    }
    fn asked(&self) {
        self.events.emit(Event::BrowserAsks);
    }
    fn show(&self, what: Show) {
        self.events.emit(Event::Show(what));
    }
}

pub fn start(folder: &Path, endpoint: &Path, vault: Arc<Vault>, events: Events<Event>) -> Bridge {
    let desk = OpenVault { vault, events };
    Bridge::start(folder, endpoint.to_owned(), Arc::new(desk))
}

impl From<BridgeError> for ServiceError {
    fn from(error: BridgeError) -> Self {
        match error {
            BridgeError::Storage => Self::Storage,
            BridgeError::NotFound => Self::NotFound,
        }
    }
}
