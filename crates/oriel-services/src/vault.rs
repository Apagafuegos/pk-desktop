//! The open vault: its keys and the encrypted store. Whatever needs either goes through here, so
//! that locking takes both away from everybody at once.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use oriel_client::{ApiRequest, LocalVault, Session, Sync};
use oriel_crypto::{SecretVec, SessionMetadata, UserKey, UserSubkeys};
use oriel_domain::models::{ItemKind, ItemSummary, VaultItem};
use oriel_domain::totp::{parse_otp, totp_at};
use oriel_ipc_proto::seal_unlock_session;
use zeroize::Zeroizing;

use crate::detail::{ItemDetail, value};
use crate::draft::Draft;
use crate::records::Record;
use crate::{Secret, ServiceError, now_ms};

/// How long the master password counts for an item that asks for it.
const CONFIRMED_FOR: Duration = Duration::from_secs(5 * 60);

/// How long a browser has for opening the vault after the answer.
const SESSION_ANSWER_SECS: u64 = 60;

/// Names, user names and addresses of everything in the vault. Nothing secret, but still private:
/// drop it when the vault is locked.
#[derive(Clone, Default)]
pub struct Index {
    /// By name. Includes the trash.
    pub items: Vec<ItemSummary>,
    /// By name.
    pub folders: Vec<FolderName>,
    /// Items that cannot be read.
    pub damaged: usize,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FolderName {
    pub id: String,
    pub name: String,
}

/// A one-time code.
pub struct Code {
    pub text: Secret,
    pub remaining_secs: u64,
    pub period_secs: u64,
}

struct Open {
    user_id: String,
    /// For the browsers that the user opens together with this app.
    user_key: UserKey,
    /// For what is not in the vault, see [`Record`].
    subkeys: UserSubkeys,
    vault: LocalVault,
    /// When the user has entered the master password for an item.
    confirmed: HashMap<String, Instant>,
    /// Right after the master password, the user can turn on the fingerprint without entering it
    /// again. Until [`CONFIRMED_FOR`] has passed.
    fresh_key: Option<(UserKey, Instant)>,
}

#[derive(Default)]
pub struct Vault {
    open: Mutex<Option<Box<Open>>>,
    /// Goes up when the vault is locked, so that nothing begun before can open it after.
    epoch: AtomicU64,
}

impl Vault {
    /// A panic elsewhere must not keep the vault from being locked.
    fn guard(&self) -> MutexGuard<'_, Option<Box<Open>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<R>(
        &self,
        run: impl FnOnce(&mut Open) -> Result<R, ServiceError>,
    ) -> Result<R, ServiceError> {
        let mut guard = self.guard();
        let open = guard.as_deref_mut().ok_or(ServiceError::VaultLocked)?;
        // Every synchronization comes through here, so the key does not stay much longer.
        open.fresh_key.take_if(|it| it.1.elapsed() >= CONFIRMED_FOR);
        run(open)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub fn is_open(&self) -> bool {
        self.guard().is_some()
    }

    /// `epoch` is from before the password was checked. If the vault was locked since then, it
    /// stays locked. `by_password` is false after a fingerprint.
    pub fn open(
        &self,
        epoch: u64,
        user_id: &str,
        user_key: &UserKey,
        store: &Path,
        by_password: bool,
    ) -> Result<(), ServiceError> {
        let session = Session::new(copy_of(user_key)?).map_err(|_| ServiceError::Damaged)?;
        let opened = Box::new(Open {
            user_id: user_id.to_owned(),
            user_key: copy_of(user_key)?,
            subkeys: user_key
                .derive_subkeys()
                .map_err(|_| ServiceError::Damaged)?,
            vault: LocalVault::open(session, user_id, store)?,
            confirmed: HashMap::new(),
            fresh_key: by_password
                .then(|| copy_of(user_key))
                .transpose()?
                .map(|it| (it, Instant::now())),
        });
        let mut guard = self.guard();
        if self.epoch() != epoch {
            return Err(ServiceError::VaultLocked);
        }
        *guard = Some(opened);
        Ok(())
    }

    /// The key itself, shortly after the master password. `None` later.
    pub fn fresh_key(&self) -> Result<Option<UserKey>, ServiceError> {
        self.with(|it| it.fresh_key.as_ref().map(|it| copy_of(&it.0)).transpose())
    }

    /// The key of the open vault for a browser, which alone can read it with the other half of
    /// `response_key`. Whether the browser may have it is decided before. With the ID of the user.
    pub fn seal_session(&self, response_key: &[u8]) -> Result<(String, Vec<u8>), ServiceError> {
        self.with(|open| {
            let now = u64::try_from(now_ms() / 1000).unwrap_or_default();
            let metadata = SessionMetadata {
                account_id: open.user_id.clone(),
                created_at_unix: now,
                expires_at_unix: now + SESSION_ANSWER_SECS,
                auth_epoch: 1,
            };
            let sealed = seal_unlock_session(response_key, &open.user_key, &metadata);
            Ok((
                open.user_id.clone(),
                sealed.map_err(|_| ServiceError::Damaged)?,
            ))
        })
    }

    /// Closes the store and erases the keys. Returns whether the vault was open.
    pub fn lock(&self) -> bool {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.guard().take().is_some()
    }

    /// Encrypts something that is not an item, with a key of the vault.
    pub fn seal(&self, record: Record<'_>, plaintext: &[u8]) -> Result<Vec<u8>, ServiceError> {
        self.with(|it| record.seal(it.subkeys.item_wrap_key().as_wrapping_key(), plaintext))
    }

    pub fn open_record(
        &self,
        record: Record<'_>,
        envelope: &[u8],
    ) -> Result<SecretVec, ServiceError> {
        self.with(|it| record.open(it.subkeys.item_wrap_key().as_wrapping_key(), envelope))
    }

    pub fn index(&self) -> Result<Index, ServiceError> {
        self.with(|open| {
            let list = open.vault.list(now_ms())?;
            let mut items: Vec<_> = list.items.into_iter().map(|it| it.summary).collect();
            for item in &mut items {
                if item.kind == ItemKind::SshKey && item.deleted_at.is_none() {
                    let key = open
                        .vault
                        .field(&item.id, "/data/ssh_key/public_key", true)?;
                    item.subtitle = ssh_name(&key).map(str::to_owned);
                }
            }
            items.sort_by_cached_key(|it| it.name.to_lowercase());
            let folders = open.vault.folders()?.into_iter().map(|it| FolderName {
                id: it.id,
                name: it.name,
            });
            Ok(Index {
                items,
                folders: folders.collect(),
                damaged: list.failed.len(),
            })
        })
    }

    pub fn detail(&self, item_id: &str) -> Result<ItemDetail, ServiceError> {
        self.with(|open| {
            let item = open.item(item_id)?;
            Ok(ItemDetail::new(item_id, &item, open.is_confirmed(item_id)))
        })
    }

    /// One value of an item. For a one-time code, the code of this moment.
    pub fn reveal(&self, item_id: &str, field: &str) -> Result<Secret, ServiceError> {
        self.with(|open| {
            let item = open.item(item_id)?;
            let value = value(&item, field).ok_or(ServiceError::NotFound)?;
            if value.is_secret && item.reprompt && !open.is_confirmed(item_id) {
                return Err(ServiceError::ConfirmationNeeded);
            }
            if value.is_code {
                return code_of(&value.text).map(|it| it.text);
            }
            Ok(Zeroizing::new(value.text.into_owned()))
        })
    }

    pub fn code(&self, item_id: &str) -> Result<Code, ServiceError> {
        self.with(|open| {
            let item = open.item(item_id)?;
            if item.reprompt && !open.is_confirmed(item_id) {
                return Err(ServiceError::ConfirmationNeeded);
            }
            let value = value(&item, "totp").ok_or(ServiceError::NotFound)?;
            code_of(&value.text)
        })
    }

    /// The user has just entered the master password for this item.
    pub fn confirm(&self, epoch: u64, item_id: &str) -> Result<(), ServiceError> {
        self.with(|open| {
            // Answers from before the vault was locked open nothing after.
            if self.epoch() != epoch {
                return Err(ServiceError::VaultLocked);
            }
            open.confirmed.insert(item_id.to_owned(), Instant::now());
            Ok(())
        })
    }

    pub fn draft(&self, item_id: &str) -> Result<Draft, ServiceError> {
        self.with(|open| {
            let item = open.item(item_id)?;
            if item.reprompt && !open.is_confirmed(item_id) {
                return Err(ServiceError::ConfirmationNeeded);
            }
            Ok(Draft {
                id: Some(item_id.to_owned()),
                revision: open.vault.detail(item_id)?.item.revision,
                from: (item.item_version, item.updated_at),
                item,
            })
        })
    }

    /// Returns the ID of the item. If somebody else has changed it since the draft was made, the
    /// next synchronization keeps both.
    pub fn save(&self, draft: &Draft) -> Result<String, ServiceError> {
        let json = draft.item.to_json().map_err(|_| ServiceError::Damaged)?;
        let json = std::str::from_utf8(json.expose()).map_err(|_| ServiceError::Damaged)?;
        self.with(|open| {
            let Some(id) = &draft.id else {
                return Ok(open.vault.create(json, now_ms())?);
            };
            let now = open.item(id)?;
            // The server may have taken our last change meanwhile, which gives the same item
            // another revision. That is no conflict.
            let revision = if draft.from == (now.item_version, now.updated_at) {
                open.vault.detail(id)?.item.revision
            } else {
                draft.revision
            };
            let is_confirmed = open.is_confirmed(id);
            open.vault
                .update(id, revision, json, is_confirmed, now_ms())?;
            Ok(id.clone())
        })
    }

    pub fn trash(&self, item_id: &str) -> Result<(), ServiceError> {
        self.with(|open| Ok(open.vault.trash(item_id, now_ms())?))
    }

    pub fn restore(&self, item_id: &str) -> Result<(), ServiceError> {
        self.with(|open| Ok(open.vault.restore(item_id, now_ms())?))
    }

    /// Whether the store has changes that the server never got.
    pub fn has_unsent(&self) -> Result<bool, ServiceError> {
        self.with(|it| Ok(it.vault.pending_count()? > 0))
    }

    /// For a synchronization that began at `epoch`. It ends when the vault is locked, because
    /// somebody else may be the next to open one.
    fn with_since<R>(
        &self,
        epoch: u64,
        run: impl FnOnce(&mut Open) -> Result<R, ServiceError>,
    ) -> Result<R, ServiceError> {
        self.with(|open| {
            if self.epoch() != epoch {
                return Err(ServiceError::VaultLocked);
            }
            run(open)
        })
    }

    pub fn next_request(
        &self,
        epoch: u64,
        sync: &mut Sync,
    ) -> Result<Option<ApiRequest>, ServiceError> {
        self.with_since(epoch, |it| Ok(sync.next(&it.vault)?))
    }

    pub fn take_answer(
        &self,
        epoch: u64,
        sync: &mut Sync,
        status: u16,
        body: &str,
    ) -> Result<(), ServiceError> {
        self.with_since(epoch, |it| {
            Ok(sync.respond(&mut it.vault, status, body, now_ms())?)
        })
    }
}

impl Open {
    fn is_confirmed(&self, item_id: &str) -> bool {
        self.confirmed
            .get(item_id)
            .is_some_and(|it| it.elapsed() < CONFIRMED_FOR)
    }

    /// The keys of its passkeys are empty. Items in the trash are not found.
    fn item(&self, item_id: &str) -> Result<VaultItem, ServiceError> {
        let json = Zeroizing::new(self.vault.draft(item_id, true)?);
        VaultItem::from_json(json.as_bytes()).map_err(|_| ServiceError::Damaged)
    }
}

fn copy_of(key: &UserKey) -> Result<UserKey, ServiceError> {
    UserKey::try_from_slice(key.expose()).map_err(|_| ServiceError::Damaged)
}

/// What the owner called an SSH key, such as `jane@laptop`, or else its type. Nobody knows a key by
/// its fingerprint.
fn ssh_name(public_key: &str) -> Option<&str> {
    let mut parts = public_key.trim().splitn(3, char::is_whitespace);
    let kind = parts.next().filter(|it| !it.is_empty());
    let comment = parts.nth(1).map(str::trim).filter(|it| !it.is_empty());
    comment.or(kind)
}

fn code_of(saved: &str) -> Result<Code, ServiceError> {
    let config = parse_otp(saved).map_err(|_| ServiceError::Damaged)?;
    let now = u64::try_from(now_ms() / 1000).unwrap_or_default();
    let code = totp_at(&config, now).map_err(|_| ServiceError::Damaged)?;
    Ok(Code {
        text: Zeroizing::new(code.code.expose().to_owned()),
        remaining_secs: code.remaining_secs,
        period_secs: code.period,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ssh_key_goes_by_its_comment() {
        assert_eq!(
            ssh_name("ssh-ed25519 AAAA jane@laptop"),
            Some("jane@laptop")
        );
        assert_eq!(
            ssh_name("ssh-ed25519 AAAA My old key\n"),
            Some("My old key")
        );
        assert_eq!(ssh_name("ssh-ed25519 AAAA "), Some("ssh-ed25519"));
        assert_eq!(ssh_name(""), None);
    }
}
