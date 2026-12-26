//! Signs in and unlocks. The server never gets the password: OPAQUE proves that both sides know
//! their half. After the first time, the vault opens with a record on this device, without the
//! server.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oriel_crypto::WrappingKey;
use oriel_crypto::{
    AccountWrap, ClientLoginStarted, ClientRegistrationStarted, DeviceUnlockRecord,
    ED25519_PUBLIC_KEY_LEN, HybridLoginConfirmed, HybridLoginResponse, HybridRegistrationResponse,
    KdfParams, MasterPassword, OpaqueExportKey, UserHybridKeypair, UserKey,
};
use oriel_domain::strength::estimate_strength;
use oriel_platform::{BiometricError, BiometricVault};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::biometrics::{MIN_PIN, Saved, SavedKey, Shortcut};
use crate::files::Files;
use crate::net::Net;
use crate::records::bytes;
use crate::server_url::parse_server_url;
use crate::tokens::{TokenReply, TokenStore, Tokens};
use crate::vault::Vault;
use crate::{ServiceError, now_ms};

const ACCOUNT: &str = "account.json";
const ATTEMPTS: &str = "attempts.json";
/// The server forgets about a sign-in without a second factor after this time.
const SECOND_FACTOR: Duration = Duration::from_secs(5 * 60);
const FREE_ATTEMPTS: u32 = 3;
const MAX_DELAY_MS: i64 = 5 * 60_000;
/// Of 0 to 4. From here on, guessing takes long even with the data of the server.
const MIN_STRENGTH: u8 = 3;

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    v: u32,
    pub server: String,
    pub email: String,
    pub user_id: Uuid,
    pub device_id: Uuid,
    /// Opens the vault together with the password. `None` after signing out.
    #[serde(default)]
    unlock_record: Option<String>,
}

impl Account {
    pub const fn is_signed_out(&self) -> bool {
        self.unlock_record.is_none()
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Attempts {
    count: u32,
    retry_at: i64,
}

const fn delay_after(failures: u32) -> i64 {
    if failures < FREE_ATTEMPTS {
        return 0;
    }
    let exponent = failures - FREE_ATTEMPTS;
    if exponent > 8 {
        return MAX_DELAY_MS;
    }
    let delay = 1000_i64 << exponent;
    if delay > MAX_DELAY_MS {
        MAX_DELAY_MS
    } else {
        delay
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInStep {
    Done,
    SecondFactor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    App,
    RecoveryCode,
}

#[derive(Deserialize)]
struct KdfReply {
    #[serde(with = "bytes")]
    kdf_params: Vec<u8>,
}
#[derive(Deserialize)]
struct MessageReply {
    #[serde(with = "bytes")]
    message: Vec<u8>,
}
#[derive(Deserialize)]
struct StartReply {
    login_id: Uuid,
    #[serde(with = "bytes")]
    message: Vec<u8>,
}
#[derive(Deserialize)]
struct FinishReply {
    #[serde(with = "bytes")]
    confirmed_message: Vec<u8>,
    #[serde(flatten)]
    outcome: Outcome,
}
#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Authenticated(SignedIn),
    MfaRequired { mfa_challenge_token: String },
}
#[derive(Deserialize)]
struct SignedIn {
    user_id: Uuid,
    device_id: Uuid,
    #[serde(with = "bytes")]
    account_wrap: Vec<u8>,
    #[serde(flatten)]
    tokens: TokenReply,
}

/// A sign-in that the server has accepted, except maybe for the second factor.
struct Accepted {
    net: Net,
    server: String,
    email: String,
    password: MasterPassword,
    params: KdfParams,
    device_id: Uuid,
    export_key: OpaqueExportKey,
    /// Of the vault, from before the password was checked.
    epoch: u64,
}
struct Pending {
    accepted: Accepted,
    challenge: Zeroizing<String>,
    since: Instant,
}

/// Has to give the same result as the server, which only changes ASCII letters.
fn normalize_email(typed: &str) -> String {
    typed.trim().to_ascii_lowercase()
}

/// Deriving keys takes long, so it may not keep the other requests waiting.
async fn blocking<T: Send + 'static>(
    run: impl FnOnce() -> Result<T, ServiceError> + Send + 'static,
) -> Result<T, ServiceError> {
    tokio::task::spawn_blocking(run)
        .await
        .map_err(|_| ServiceError::Stopped)?
}

fn master_password(password: &str) -> Result<MasterPassword, ServiceError> {
    MasterPassword::new(password).map_err(|_| ServiceError::AuthenticationFailed)
}

/// Sees one password at a time, so that parallel attempts are delayed too.
pub struct Accounts {
    files: Files,
    vault: Arc<Vault>,
    tokens: Arc<TokenStore>,
    biometrics: Arc<dyn BiometricVault>,
    pending: Option<Pending>,
}

impl Accounts {
    pub const fn new(
        files: Files,
        vault: Arc<Vault>,
        tokens: Arc<TokenStore>,
        biometrics: Arc<dyn BiometricVault>,
    ) -> Self {
        Self {
            biometrics,
            files,
            vault,
            tokens,
            pending: None,
        }
    }

    /// The account in use, or the last one after signing out.
    pub fn read(files: &Files) -> Option<Account> {
        files.read(ACCOUNT)
    }

    /// When the next password is accepted, if that is not now.
    pub fn retry_at(files: &Files) -> Option<i64> {
        let attempts: Attempts = files.read(ATTEMPTS).unwrap_or_default();
        // The clock may have been wrong when this was written.
        let retry_at = attempts.retry_at.min(now_ms() + MAX_DELAY_MS);
        (retry_at > now_ms()).then_some(retry_at)
    }

    pub async fn register(
        &mut self,
        server: &str,
        email: &str,
        password: &str,
    ) -> Result<SignInStep, ServiceError> {
        let (origin, account) = (parse_server_url(server)?, normalize_email(email));
        let guesses: Vec<&str> = std::iter::once(account.as_str())
            .chain(account.split(['@', '.', '+', '_', '-']))
            .filter(|it| !it.is_empty())
            .collect();
        // The server cannot check this, because it never sees the password.
        if estimate_strength(password, &guesses).score.as_u8() < MIN_STRENGTH {
            return Err(ServiceError::WeakPassword);
        }
        let net = Net::new(&origin)?;
        let master = master_password(password)?;
        let (id, params) = (account.clone(), KdfParams::default_profile());
        let (state, master, message) = blocking(move || {
            let (state, message) = ClientRegistrationStarted::start(&id, &master, params)
                .map_err(|_| ServiceError::Server)?;
            Ok((state, master, message.to_bytes()))
        })
        .await?;
        let body = json!({ "email": account, "message": STANDARD.encode(message) });
        let reply: MessageReply = net.post("auth/register/start", &body, None).await?;

        let id = account.clone();
        let body = blocking(move || {
            let failed = |_| ServiceError::Server;
            let response =
                HybridRegistrationResponse::from_bytes(&reply.message).map_err(failed)?;
            let (message, export_key) = state
                .finish(&master, &response)
                .map_err(failed)?
                .into_parts();
            let user_key = UserKey::random().map_err(failed)?;
            let wrap = AccountWrap::seal(&export_key, &id, &user_key).map_err(failed)?;
            let pair = UserHybridKeypair::generate().map_err(failed)?;
            let pair_key = user_key.derive_hybrid_keypair_wrap_key().map_err(failed)?;
            let wrapped = pair.seal(&pair_key, &id).map_err(failed)?;
            // `suite (1 B) || Ed25519 || ML-DSA-65`. The server stores the parts.
            let verifying = pair.signing().verifying_key().to_bytes();
            let (ed25519, mldsa65) = verifying
                .get(1..)
                .and_then(|it| it.split_at_checked(ED25519_PUBLIC_KEY_LEN))
                .ok_or(ServiceError::Server)?;
            Ok(json!({
                "email": id,
                "message": STANDARD.encode(message.to_bytes().expose()),
                "account_wrap": STANDARD.encode(wrap.to_bytes()),
                "public_xwing": STANDARD.encode(pair.kem().public_key().to_bytes()),
                "public_ed25519": STANDARD.encode(ed25519),
                "public_mldsa65": STANDARD.encode(mldsa65),
                "wrapped_keypair": STANDARD.encode(wrapped.to_bytes()),
            }))
        })
        .await?;
        let _: serde_json::Value = net.post("auth/register/finish", &body, None).await?;
        // Opens the vault from what the server has stored, which proves that it can.
        self.sign_in(server, email, password).await
    }

    pub async fn sign_in(
        &mut self,
        server: &str,
        email: &str,
        password: &str,
    ) -> Result<SignInStep, ServiceError> {
        self.pending = None;
        let epoch = self.vault.epoch();
        let (server, email) = (parse_server_url(server)?, normalize_email(email));
        // The server refuses a device that already belongs to another user.
        let device_id = Self::read(&self.files)
            .filter(|it| it.server == server && it.email == email)
            .map_or_else(Uuid::new_v4, |it| it.device_id);
        let net = Net::new(&server)?;
        let password = master_password(password)?;

        let reply: KdfReply = net
            .post("auth/kdf-params", &json!({ "email": email }), None)
            .await?;
        let params = KdfParams::from_bytes(&reply.kdf_params).map_err(|_| ServiceError::Server)?;
        let id = email.clone();
        let (state, password, message) = blocking(move || {
            let (state, message) = ClientLoginStarted::start(&id, &password, params)
                .map_err(|_| ServiceError::Server)?;
            Ok((state, password, message.to_bytes()))
        })
        .await?;
        let body = json!({
            "email": email,
            "message": STANDARD.encode(message),
            "device_id": device_id,
            "device_name": device_name(),
            "device_platform": std::env::consts::OS,
        });
        let started: StartReply = net.post("auth/login/start", &body, None).await?;
        let (state, password, message) = blocking(move || {
            let response = HybridLoginResponse::from_bytes(&started.message)
                .map_err(|_| ServiceError::Server)?;
            let (state, message) = state
                .finish(&password, &response)
                .map_err(|_| ServiceError::AuthenticationFailed)?;
            Ok((state, password, message.to_bytes()))
        })
        .await?;
        let body = json!({ "login_id": started.login_id, "message": STANDARD.encode(message) });
        let reply: FinishReply = net.post("auth/login/finish", &body, None).await?;
        // Proves that the server knows the account, and is not somebody who only claims to.
        let confirmation = HybridLoginConfirmed::from_bytes(&reply.confirmed_message)
            .map_err(|_| ServiceError::Server)?;
        let (_, export_key) = state
            .confirm(&confirmation)
            .map_err(|_| ServiceError::AuthenticationFailed)?
            .into_parts();
        let accepted = Accepted {
            net,
            server,
            email,
            password,
            params,
            device_id,
            export_key,
            epoch,
        };
        match reply.outcome {
            Outcome::Authenticated(signed_in) => {
                self.finish(accepted, signed_in).await?;
                Ok(SignInStep::Done)
            }
            Outcome::MfaRequired {
                mfa_challenge_token,
            } => {
                self.pending = Some(Pending {
                    accepted,
                    challenge: Zeroizing::new(mfa_challenge_token),
                    since: Instant::now(),
                });
                Ok(SignInStep::SecondFactor)
            }
        }
    }

    pub async fn second_factor(&mut self, method: Method, code: &str) -> Result<(), ServiceError> {
        let pending = self
            .pending
            .take_if(|it| it.since.elapsed() >= SECOND_FACTOR)
            .map_or(self.pending.as_ref(), |_| None)
            .ok_or(ServiceError::SignInNeeded)?;
        // The server compares the code without its spaces.
        let code: String = code.split_whitespace().collect();
        let name = match method {
            Method::App => "totp_code",
            Method::RecoveryCode => "recovery_code",
        };
        let body = json!({ "mfa_challenge_token": *pending.challenge, name: code });
        // After a wrong code, the user can try another one.
        let reply = pending
            .accepted
            .net
            .post("auth/mfa/verify", &body, None)
            .await?;
        let accepted = self
            .pending
            .take()
            .ok_or(ServiceError::SignInNeeded)?
            .accepted;
        self.finish(accepted, reply).await
    }

    /// Forgets a sign-in that still needs its second factor.
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    async fn finish(&self, it: Accepted, reply: SignedIn) -> Result<(), ServiceError> {
        if reply.device_id != it.device_id {
            return Err(ServiceError::Server);
        }
        let user_id = reply.user_id;
        let (vault, store) = (self.vault.clone(), self.files.store(&user_id.to_string()));
        let (email, device_id) = (it.email.clone(), it.device_id.to_string());
        let record = blocking(move || {
            let user_key = AccountWrap::from_bytes(&reply.account_wrap)
                .and_then(|wrap| wrap.open(&it.export_key, &email))
                .map_err(|_| ServiceError::Damaged)?;
            let record =
                DeviceUnlockRecord::seal(&it.password, it.params, &email, &device_id, &user_key)
                    .map_err(|_| ServiceError::Damaged)?;
            vault.open(it.epoch, &user_id.to_string(), &user_key, &store, true)?;
            Ok(STANDARD.encode(record.to_bytes()))
        })
        .await?;
        let store = async {
            // The account comes last. Until then, the next start would still know the previous one.
            let tokens = Tokens::from(reply.tokens);
            self.tokens.replace(&user_id.to_string(), &tokens).await?;
            let account = Account {
                v: 1,
                server: it.server,
                email: it.email,
                user_id,
                device_id: it.device_id,
                unlock_record: Some(record),
            };
            self.files.write(ACCOUNT, &account)?;
            self.password_entered(user_id)?;
            self.files.remove(ATTEMPTS)
        };
        let stored = store.await;
        if stored.is_err() {
            self.vault.lock();
        }
        stored
    }

    /// Counted before the attempt, so that ending the application does not make it free.
    fn count_attempt(&self) -> Result<(), ServiceError> {
        if let Some(retry_at) = Self::retry_at(&self.files) {
            return Err(ServiceError::TooManyAttempts {
                retry_at: Some(retry_at),
            });
        }
        let before: Attempts = self.files.read(ATTEMPTS).unwrap_or_default();
        let count = before.count.saturating_add(1);
        let retry_at = now_ms() + delay_after(count);
        self.files.write(ATTEMPTS, &Attempts { count, retry_at })
    }

    /// The key of the vault. Wrong passwords make the next attempt wait, whatever it is for.
    async fn open_record(&self, password: &str) -> Result<(Account, UserKey), ServiceError> {
        let account = Self::read(&self.files).ok_or(ServiceError::SignInNeeded)?;
        let record = account
            .unlock_record
            .as_deref()
            .ok_or(ServiceError::SignInNeeded)?;
        let record = STANDARD
            .decode(record)
            .ok()
            .and_then(|it| DeviceUnlockRecord::from_bytes(&it).ok())
            .ok_or(ServiceError::Storage)?;
        self.count_attempt()?;
        let password = master_password(password)?;
        let (email, device_id) = (account.email.clone(), account.device_id.to_string());
        let user_key = blocking(move || {
            record
                .open(&password, &email, &device_id)
                .map_err(|_| ServiceError::AuthenticationFailed)
        })
        .await?;
        self.files.remove(ATTEMPTS)?;
        Ok((account, user_key))
    }

    /// Opens the vault on this device. Works without the server.
    pub async fn unlock(&self, password: &str) -> Result<(), ServiceError> {
        let epoch = self.vault.epoch();
        let (account, user_key) = self.open_record(password).await?;
        let user_id = account.user_id.to_string();
        let (vault, store) = (self.vault.clone(), self.files.store(&user_id));
        blocking(move || vault.open(epoch, &user_id, &user_key, &store, true)).await?;
        self.password_entered(account.user_id)
    }

    /// The fingerprint works again, but only for the account that it was set up for.
    fn password_entered(&self, user_id: Uuid) -> Result<(), ServiceError> {
        self.files.remove_old_store(&user_id.to_string())?;
        let mut saved = Saved::read(&self.files);
        match &mut saved.key {
            Some(key) if key.user_id == user_id => key.renew(),
            Some(_) => return self.turn_off_biometrics(),
            None => return Ok(()),
        }
        saved.write(&self.files)
    }

    /// The key of the open vault, to encrypt it for the fingerprint. Without `password`, only
    /// shortly after the user has entered it anyway.
    pub async fn key_for_biometrics(
        &self,
        password: Option<&str>,
    ) -> Result<(Uuid, UserKey), ServiceError> {
        if !self.vault.is_open() {
            return Err(ServiceError::VaultLocked);
        }
        if let Some(password) = password {
            let (account, user_key) = self.open_record(password).await?;
            return Ok((account.user_id, user_key));
        }
        let user_key = self.vault.fresh_key()?;
        let user_key = user_key.ok_or(ServiceError::ConfirmationNeeded)?;
        let account = Self::read(&self.files).ok_or(ServiceError::SignInNeeded)?;
        Ok((account.user_id, user_key))
    }

    /// `epoch` is from before the system has asked. Nothing is kept if the vault was locked since.
    pub async fn turn_on_biometrics(
        &self,
        epoch: u64,
        (user_id, user_key): (Uuid, UserKey),
        with: WrappingKey,
        id: Uuid,
        pin: Option<Zeroizing<String>>,
    ) -> Result<(), ServiceError> {
        let key = blocking(move || {
            let pin = pin.as_deref().map(String::as_str);
            let key = SavedKey::seal(user_id, &user_key, &with, id, pin)?;
            if key.open(&with, pin)? != user_key {
                return Err(ServiceError::Damaged);
            }
            Ok(key)
        })
        .await?;
        if self.vault.epoch() != epoch || !self.vault.is_open() {
            return Err(ServiceError::VaultLocked);
        }
        // Replaces an older one.
        self.turn_off_biometrics()?;
        let mut saved = Saved::read(&self.files);
        saved.was_offered = true;
        saved.key = Some(key);
        saved.write(&self.files)
    }

    pub fn turn_off_biometrics(&self) -> Result<(), ServiceError> {
        let mut saved = Saved::read(&self.files);
        let Some(key) = saved.key.take() else {
            return Ok(());
        };
        saved.write(&self.files)?;
        // Opens nothing any more. The keyring may have to ask the user, so nobody waits for it.
        let biometrics = self.biometrics.clone();
        tokio::spawn(async move { biometrics.remove(&key.id.to_string()).await });
        Ok(())
    }

    pub fn decline_biometrics(&self) -> Result<(), ServiceError> {
        let mut saved = Saved::read(&self.files);
        saved.was_offered = true;
        saved.write(&self.files)
    }

    /// The name of the key that the system has to give back, if it may be asked at all.
    pub fn biometric_key(files: &Files) -> Result<Uuid, ServiceError> {
        let account = Self::read(files).filter(|it| !it.is_signed_out());
        let account = account.ok_or(ServiceError::SignInNeeded)?;
        let saved = Saved::read(files);
        match (saved.shortcut(account.user_id), saved.key) {
            (Shortcut::On { .. }, Some(key)) => Ok(key.id),
            (Shortcut::Paused, _) => Err(ServiceError::PasswordNeeded),
            _ => Err(ServiceError::NoBiometrics),
        }
    }

    /// Opens the vault with the answer of the system, which was asked for `id`.
    pub async fn unlock_with_biometrics(
        &self,
        epoch: u64,
        id: Uuid,
        answer: Result<Zeroizing<Vec<u8>>, BiometricError>,
        pin: Option<Zeroizing<String>>,
    ) -> Result<(), ServiceError> {
        // Things may have changed while the system was asking.
        if self.vault.is_open() {
            return Ok(());
        }
        let (user_id, user_key) = self.biometrics_answered(id, answer, pin).await?;
        let user_id = user_id.to_string();
        let (vault, store) = (self.vault.clone(), self.files.store(&user_id));
        blocking(move || vault.open(epoch, &user_id, &user_key, &store, false)).await
    }

    /// The key of the vault, if the system has recognized the user. Counts wrong attempts.
    pub async fn biometrics_answered(
        &self,
        id: Uuid,
        answer: Result<Zeroizing<Vec<u8>>, BiometricError>,
        pin: Option<Zeroizing<String>>,
    ) -> Result<(Uuid, UserKey), ServiceError> {
        if Self::biometric_key(&self.files)? != id {
            return Err(ServiceError::NoBiometrics);
        }
        let mut saved = Saved::read(&self.files);
        let key = saved.key.as_mut().ok_or(ServiceError::NoBiometrics)?;
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                if error == BiometricError::Failed {
                    key.count_failure();
                    saved.write(&self.files)?;
                }
                return Err(error.into());
            }
        };
        // Counted before the attempt, so that ending the application does not make it free.
        if key.has_pin {
            key.count_failure();
            saved.write(&self.files)?;
        }
        let with = WrappingKey::try_from_slice(&answer).map_err(|_| ServiceError::NoBiometrics)?;
        let key = saved.key.clone().ok_or(ServiceError::NoBiometrics)?;
        let user_id = key.user_id;
        let user_key = blocking(move || {
            let pin = pin.as_deref().map(String::as_str);
            key.open(&with, pin)
        })
        .await?;
        if let Some(key) = &mut saved.key {
            key.forgive();
        }
        saved.write(&self.files)?;
        Ok((user_id, user_key))
    }

    /// Whether this is the master password of the vault, which is already open.
    pub async fn check(&self, password: &str) -> Result<(), ServiceError> {
        if !self.vault.is_open() {
            return Err(ServiceError::VaultLocked);
        }
        self.open_record(password).await.map(|_| ())
    }

    /// The same, for an item that asks for it.
    pub async fn confirm(&self, password: &str, item_id: &str) -> Result<(), ServiceError> {
        let epoch = self.vault.epoch();
        self.check(password).await?;
        self.vault.confirm(epoch, item_id)
    }

    /// Without the record, the password no longer opens anything on this device. Changes that the
    /// server never got stay, encrypted, for the next time that this account signs in here.
    pub async fn forget(&mut self) -> Result<(), ServiceError> {
        self.pending = None;
        let has_unsent = self.vault.has_unsent().unwrap_or(true);
        self.vault.lock();
        self.turn_off_biometrics()?;
        self.tokens.clear().await?;
        if let Some(account) = Self::read(&self.files) {
            let store = self.files.store(&account.user_id.to_string());
            self.files.write(
                ACCOUNT,
                &Account {
                    unlock_record: None,
                    ..account
                },
            )?;
            if !has_unsent {
                Files::remove_store(&store)?;
            }
        }
        self.files.remove(ATTEMPTS)
    }
}

/// How the server lists this device.
fn device_name() -> String {
    let system = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    format!("Oriel on {system}")
}

/// A PIN protects against programs of the same user, who can try many.
pub fn is_pin_too_short(pin: &str) -> bool {
    pin.chars().count() < MIN_PIN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_grows_with_every_wrong_password() {
        let delays: Vec<_> = (0..8).map(delay_after).collect();
        assert_eq!(delays, [0, 0, 0, 1000, 2000, 4000, 8000, 16_000]);
        assert_eq!(delay_after(u32::MAX), MAX_DELAY_MS);
    }

    #[test]
    fn emails_change_only_in_ascii() {
        assert_eq!(normalize_email(" Jane@Example.COM "), "jane@example.com");
        assert_eq!(normalize_email("ÄNNE@example.com"), "Änne@example.com");
    }
}
