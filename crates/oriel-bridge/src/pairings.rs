//! The browsers that the user has paired, and the keys of this app towards them.
//!
//! The keys have to work while the vault is locked, so only the permissions of the file protect
//! them. With them, somebody could pretend to be this app. They open nothing of the vault.

use std::io::Write;
use std::path::PathBuf;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oriel_ipc_proto::BridgeIdentity;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::BridgeError;

/// One paired browser, as the user sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    pub id: String,
    /// Such as `Firefox`, or `Firefox 2` for another profile.
    pub name: String,
    pub is_connected: bool,
    /// Seconds since 1970.
    pub used_at: i64,
    /// Opens without a question while the vault is open here.
    pub is_trusted: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Paired {
    pub id: String,
    pub name: String,
    /// Its public keys. Nobody else is this browser.
    peer: String,
    pub used_at: i64,
    pub is_trusted: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    v: u8,
    seeds: String,
    browsers: Vec<Paired>,
}

impl Drop for Saved {
    fn drop(&mut self) {
        self.seeds.zeroize();
    }
}

pub(crate) struct Pairings {
    file: PathBuf,
    saved: Option<Saved>,
}

impl Pairings {
    /// The folder of the file belongs to the user alone.
    pub fn open(file: PathBuf) -> Self {
        let saved = std::fs::read(&file).ok().map(Zeroizing::new);
        let saved = saved.and_then(|it| serde_json::from_slice::<Saved>(&it).ok());
        Self {
            file,
            saved: saved.filter(|it| it.v == 1),
        }
    }

    pub fn all(&self) -> &[Paired] {
        self.saved.as_ref().map_or(&[], |it| &it.browsers)
    }

    pub fn find(&self, id: &str) -> Option<&Paired> {
        self.all().iter().find(|it| it.id == id)
    }

    /// Whose public keys these are.
    pub fn whose(&self, peer: &[u8]) -> Option<&Paired> {
        let peer = STANDARD.encode(peer);
        self.all().iter().find(|it| it.peer == peer)
    }

    /// The keys of this app. The first pairing makes them.
    pub fn identity(&mut self) -> Result<BridgeIdentity, BridgeError> {
        if let Some(saved) = &self.saved {
            let seeds = STANDARD.decode(saved.seeds.as_bytes()).map(Zeroizing::new);
            let identity = seeds
                .ok()
                .and_then(|it| BridgeIdentity::from_seed_bytes(&it).ok());
            if let Some(identity) = identity {
                return Ok(identity);
            }
        }
        // Without the old keys, no browser would accept this app anyway.
        let identity = BridgeIdentity::generate().map_err(|_| BridgeError::Storage)?;
        self.saved = Some(Saved {
            v: 1,
            seeds: STANDARD.encode(identity.to_seed_bytes().expose()),
            browsers: Vec::new(),
        });
        self.write()?;
        Ok(identity)
    }

    pub fn add(&mut self, kind: &str, peer: &[u8], now: i64) -> Result<String, BridgeError> {
        let names: Vec<_> = self.all().iter().map(|it| it.name.as_str()).collect();
        let numbered = (2..).map(|it| format!("{kind} {it}"));
        let name = std::iter::once(kind.to_owned())
            .chain(numbered)
            .find(|it| !names.contains(&it.as_str()));
        let id = Uuid::new_v4().to_string();
        let browser = Paired {
            id: id.clone(),
            name: name.unwrap_or_default(),
            peer: STANDARD.encode(peer),
            used_at: now,
            is_trusted: false,
        };
        self.change(|it| it.push(browser))?;
        Ok(id)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), BridgeError> {
        self.change(|it| it.retain(|it| it.id != id))
    }

    pub fn trust(&mut self, id: &str, is_trusted: bool) -> Result<(), BridgeError> {
        self.edit(id, |it| it.is_trusted = is_trusted)
    }

    pub fn used(&mut self, id: &str, now: i64) -> Result<(), BridgeError> {
        self.edit(id, |it| it.used_at = now)
    }

    fn edit(&mut self, id: &str, edit: impl FnOnce(&mut Paired)) -> Result<(), BridgeError> {
        self.find(id).ok_or(BridgeError::NotFound)?;
        self.change(|all| {
            if let Some(browser) = all.iter_mut().find(|it| it.id == id) {
                edit(browser);
            }
        })
    }

    /// Nothing changes if it cannot be stored.
    fn change(&mut self, change: impl FnOnce(&mut Vec<Paired>)) -> Result<(), BridgeError> {
        let saved = self.saved.as_mut().ok_or(BridgeError::NotFound)?;
        let before = saved.browsers.clone();
        change(&mut saved.browsers);
        self.write().inspect_err(|_| {
            if let Some(saved) = &mut self.saved {
                saved.browsers = before;
            }
        })
    }

    fn write(&self) -> Result<(), BridgeError> {
        let write = || -> std::io::Result<()> {
            let folder = self.file.parent().unwrap_or(&self.file);
            // Other users cannot read temporary files either.
            let mut file = tempfile::NamedTempFile::new_in(folder)?;
            file.write_all(&Zeroizing::new(serde_json::to_vec(&self.saved)?))?;
            file.as_file().sync_all()?;
            file.persist(&self.file)?;
            Ok(())
        };
        write().map_err(|_| BridgeError::Storage)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn browsers_and_keys_survive_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("browsers.json");
        let mut it = Pairings::open(file.clone());
        let identity = it.identity().unwrap().public();
        let first = it.add("Firefox", &[1], 10).unwrap();
        let second = it.add("Firefox", &[2], 20).unwrap();
        it.trust(&second, true).unwrap();
        it.used(&first, 30).unwrap();

        let mut it = Pairings::open(file);
        assert_eq!(it.identity().unwrap().public(), identity);
        let first = it.whose(&[1]).unwrap().clone();
        assert_eq!((first.name.as_str(), first.used_at), ("Firefox", 30));
        assert_eq!(it.whose(&[2]).unwrap().name, "Firefox 2");
        assert!(it.whose(&[2]).unwrap().is_trusted);
        it.remove(&first.id).unwrap();
        assert!(it.whose(&[1]).is_none());
        assert_eq!(it.trust(&first.id, true), Err(BridgeError::NotFound));
    }
}
