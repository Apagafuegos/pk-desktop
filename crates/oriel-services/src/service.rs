//! What the interface can ask for, and what it is told without asking.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use oriel_bridge::{Bridge, Show};
use oriel_client::{ApiRequest, Sync};
use oriel_platform::{Availability, BiometricVault};
use tokio::sync::Mutex;

use crate::account::{Account, Accounts};
use crate::biometrics::Shortcut;
use crate::bridge::Events;
use crate::browsers;
use crate::files::Files;
use crate::net::{Net, NetError};
use crate::tokens::TokenStore;
use crate::vault::Vault;
use crate::{ServiceError, now_ms};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockReason {
    User,
    Idle,
    /// The computer slept, the screen was locked or another user took over.
    System,
    /// A paired browser was locked.
    Browser,
    /// The app ends.
    Quit,
}

impl LockReason {
    const fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Idle => "idle",
            Self::System => "system",
            Self::Browser => "browser",
            Self::Quit => "quit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Unlocked,
    /// Drop everything that came from the vault.
    Locked(LockReason),
    /// This device was signed out on another one. The vault is locked already.
    SignedOut,
    /// The vault has something new.
    VaultChanged,
    /// The server became reachable, or stopped being so.
    Online(bool),
    /// A browser came, went or was paired, or the pairing went on.
    BrowsersChanged,
    /// A browser wants to be unlocked, and only the user can say whether it may.
    BrowserAsks,
    /// The user has started the app again, or pressed the hotkey.
    Show(Show),
    /// Another state of the hotkey, or other preferences.
    PreferencesChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountState {
    /// Nobody is signed in. Knows the last account, if there was one.
    SignedOut(Option<(String, String)>),
    /// `retry_at` is when the next password is accepted, if that is not now.
    Locked {
        server: String,
        email: String,
        retry_at: Option<i64>,
        shortcut: Shortcut,
    },
    /// With `needs_sign_in`, the server no longer accepts this device until the user signs in.
    Unlocked {
        server: String,
        email: String,
        needs_sign_in: bool,
    },
}

/// What the user can decide about the fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BiometricSetup {
    pub availability: Availability,
    pub shortcut: Shortcut,
    /// The user has not said yet whether they want it, and could turn it on right now.
    pub is_offered: bool,
    /// Turning it on needs the master password.
    pub needs_password: bool,
    /// Other programs of the user could get at the key, too. The user has to know that before.
    pub is_weak: bool,
}

pub struct Service {
    files: Files,
    vault: Arc<Vault>,
    tokens: Arc<TokenStore>,
    accounts: Mutex<Accounts>,
    biometrics: Arc<dyn BiometricVault>,
    /// The system shows one question at a time.
    asking: Mutex<()>,
    /// One at a time, so that two cannot pull the same pages.
    syncing: Mutex<()>,
    is_online: AtomicBool,
    events: Events<Event>,
    /// `None` where no browser should connect, as in most tests.
    browsers: Option<Bridge>,
}

impl Service {
    /// `folder` is created if needed. Nothing else may use it.
    pub fn new(
        folder: &Path,
        biometrics: Arc<dyn BiometricVault>,
        events: Events<Event>,
    ) -> Result<Self, ServiceError> {
        let files = Files::open(folder)?;
        let vault = Arc::new(Vault::default());
        let tokens = Arc::new(TokenStore::new(files.clone(), vault.clone()));
        Ok(Self {
            accounts: Mutex::new(Accounts::new(
                files.clone(),
                vault.clone(),
                tokens.clone(),
                biometrics.clone(),
            )),
            biometrics,
            asking: Mutex::new(()),
            files,
            vault,
            tokens,
            syncing: Mutex::new(()),
            is_online: AtomicBool::new(true),
            events,
            browsers: None,
        })
    }

    /// Lets paired browsers connect. `folder` is that of the app, and `endpoint` where they do.
    #[must_use]
    pub fn with_browsers(mut self, folder: &Path, endpoint: &Path) -> Self {
        let (vault, events) = (self.vault.clone(), self.events.clone());
        let bridge = browsers::start(folder, endpoint, vault.clone(), events.clone());
        // Whatever has locked the vault, the browsers hear of it.
        let (theirs, mut heard) = (bridge.clone(), events.stream());
        tokio::spawn(async move {
            while let Some(event) = heard.next().await {
                match event {
                    Event::Locked(reason) => theirs.locked(reason.name()),
                    Event::SignedOut => theirs.locked("signed-out"),
                    _ => {}
                }
            }
        });
        #[cfg(unix)]
        tokio::spawn(end_with_the_session(vault, bridge.clone()));
        self.browsers = Some(bridge);
        self
    }

    fn browsers(&self) -> Result<&Bridge, ServiceError> {
        self.browsers.as_ref().ok_or(ServiceError::NotFound)
    }

    fn account(&self) -> Result<Account, ServiceError> {
        Accounts::read(&self.files)
            .filter(|it| !it.is_signed_out())
            .ok_or(ServiceError::SignInNeeded)
    }

    fn set_online(&self, is_online: bool) {
        if self.is_online.swap(is_online, Ordering::SeqCst) != is_online {
            self.events.emit(Event::Online(is_online));
        }
    }

    fn lock(&self, reason: LockReason) {
        if self.vault.lock() {
            self.events.emit(Event::Locked(reason));
        }
    }

    /// Asks the server in the name of the user. Needs the open vault.
    async fn ask(
        &self,
        user_id: &str,
        net: &Net,
        request: &ApiRequest,
    ) -> Result<(u16, String), ServiceError> {
        let token = self.tokens.access(user_id, net, None).await?;
        let answer = match net.carry(request, &token).await {
            Ok((401, _)) => {
                let renewed = self.tokens.access(user_id, net, Some(&token)).await?;
                net.carry(request, &renewed).await
            }
            answer => answer,
        };
        self.set_online(!matches!(answer, Err(NetError::Offline)));
        Ok(answer?)
    }

    /// Sends what was changed here, then brings what was changed elsewhere.
    async fn sync(&self) -> Result<(), ServiceError> {
        let _turn = self.syncing.lock().await;
        let account = self.account()?;
        let user_id = account.user_id.to_string();
        let net = Net::new(&account.server)?;
        let epoch = self.vault.epoch();
        let mut sync = Sync::new();
        let result = loop {
            let request = match self.vault.next_request(epoch, &mut sync) {
                Ok(Some(request)) => request,
                Ok(None) => break Ok(()),
                Err(error) => break Err(error),
            };
            let answer = match self.ask(&user_id, &net, &request).await {
                Ok((status, body)) => self.vault.take_answer(epoch, &mut sync, status, &body),
                Err(error) => Err(error),
            };
            if let Err(error) = answer {
                break Err(error);
            }
        };
        if sync.has_news() {
            self.events.emit(Event::VaultChanged);
        }
        match result {
            Err(ServiceError::Offline) => self.set_online(false),
            Err(ServiceError::SignedOut) => {
                self.accounts.lock().await.forget().await?;
                self.events.emit(Event::SignedOut);
            }
            _ => {}
        }
        result
    }

    /// After a change on this device. It is stored already, so nobody waits for the server.
    fn changed(self: Arc<Self>) {
        self.events.emit(Event::VaultChanged);
        tokio::spawn(async move { self.sync().await });
    }
}

/// The computer is about to shut down, or the user signs out of it.
#[cfg(unix)]
async fn end_with_the_session(vault: Arc<Vault>, browsers: Bridge) {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut end) = signal(SignalKind::terminate()) else {
        return;
    };
    end.recv().await;
    vault.lock();
    browsers.locked(LockReason::Quit.name());
    browsers.stop().await;
    std::process::exit(0);
}

/// What the interface can ask for. The answers hold no secrets, except for those of
/// [`Reveal`](requests::Reveal), [`GetCode`](requests::GetCode) and
/// [`GetDraft`](requests::GetDraft).
pub mod requests {
    use oriel_bridge::BridgeState;
    use oriel_bridge::manifests::{self, Installed};
    use oriel_crypto::WrappingKey;
    use uuid::Uuid;

    use super::{
        AccountState, Accounts, Arc, Availability, BiometricSetup, Event, LockReason, Service,
        ServiceError, Shortcut, now_ms,
    };
    use crate::Secret;
    use crate::account::{Method, SignInStep, is_pin_too_short};
    use crate::biometrics::Saved;
    use crate::bridge::Request;
    use crate::browsers::Proof;
    use crate::detail::ItemDetail;
    use crate::draft::Draft;
    use crate::preferences::{self, Preferences};
    use crate::vault::{Code, Index};

    pub struct GetState;
    impl Request<Service> for GetState {
        type Reply = AccountState;
        async fn run(self, it: Arc<Service>) -> Result<AccountState, ServiceError> {
            let Some(account) = Accounts::read(&it.files) else {
                return Ok(AccountState::SignedOut(None));
            };
            let is_signed_out = account.is_signed_out();
            let (server, email) = (account.server, account.email);
            Ok(if is_signed_out {
                AccountState::SignedOut(Some((server, email)))
            } else if it.vault.is_open() {
                AccountState::Unlocked {
                    server,
                    email,
                    needs_sign_in: !it.tokens.exist(),
                }
            } else {
                AccountState::Locked {
                    server,
                    email,
                    retry_at: Accounts::retry_at(&it.files),
                    shortcut: Saved::read(&it.files).shortcut(account.user_id),
                }
            })
        }
    }

    /// Creates an account and signs in.
    pub struct Register {
        pub server: String,
        pub email: String,
        pub password: Secret,
    }
    impl Request<Service> for Register {
        type Reply = SignInStep;
        async fn run(self, it: Arc<Service>) -> Result<SignInStep, ServiceError> {
            let mut accounts = it.accounts.lock().await;
            let step = accounts
                .register(&self.server, &self.email, &self.password)
                .await?;
            if step == SignInStep::Done {
                it.events.emit(Event::Unlocked);
            }
            Ok(step)
        }
    }

    pub struct SignIn {
        pub server: String,
        pub email: String,
        pub password: Secret,
    }
    impl Request<Service> for SignIn {
        type Reply = SignInStep;
        async fn run(self, it: Arc<Service>) -> Result<SignInStep, ServiceError> {
            let mut accounts = it.accounts.lock().await;
            let step = accounts
                .sign_in(&self.server, &self.email, &self.password)
                .await?;
            if step == SignInStep::Done {
                it.events.emit(Event::Unlocked);
            }
            Ok(step)
        }
    }

    pub struct SecondFactor {
        pub method: Method,
        pub code: Secret,
    }
    impl Request<Service> for SecondFactor {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.accounts
                .lock()
                .await
                .second_factor(self.method, &self.code)
                .await?;
            it.events.emit(Event::Unlocked);
            Ok(())
        }
    }

    /// Forgets a sign-in that still needs its second factor.
    pub struct CancelSignIn;
    impl Request<Service> for CancelSignIn {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.accounts.lock().await.cancel();
            Ok(())
        }
    }

    pub struct Unlock {
        pub password: Secret,
    }
    impl Request<Service> for Unlock {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.accounts.lock().await.unlock(&self.password).await?;
            it.biometrics.cancel().await;
            it.events.emit(Event::Unlocked);
            Ok(())
        }
    }

    /// Opens the vault after the system has recognized the user. It shows its own window
    /// meanwhile. The master password works at the same time.
    pub struct UnlockWithBiometrics {
        pub pin: Option<Secret>,
    }
    impl Request<Service> for UnlockWithBiometrics {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            let _turn = it.asking.try_lock().map_err(|_| ServiceError::Cancelled)?;
            let epoch = it.vault.epoch();
            let id = Accounts::biometric_key(&it.files)?;
            let answer = it.biometrics.release(&id.to_string()).await;
            let accounts = it.accounts.lock().await;
            let was_open = it.vault.is_open();
            let result = accounts
                .unlock_with_biometrics(epoch, id, answer, self.pin)
                .await;
            if result.is_err() {
                // That may have been the last attempt.
                Accounts::biometric_key(&it.files)?;
            }
            result?;
            if !was_open {
                it.events.emit(Event::Unlocked);
            }
            Ok(())
        }
    }

    /// Closes the window of the system.
    pub struct CancelBiometrics;
    impl Request<Service> for CancelBiometrics {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.biometrics.cancel().await;
            Ok(())
        }
    }

    pub struct GetBiometrics;
    impl Request<Service> for GetBiometrics {
        type Reply = BiometricSetup;
        async fn run(self, it: Arc<Service>) -> Result<BiometricSetup, ServiceError> {
            let account = it.account()?;
            let availability = it.biometrics.availability().await;
            let saved = Saved::read(&it.files);
            let shortcut = saved.shortcut(account.user_id);
            let needs_password = it.vault.fresh_key()?.is_none();
            Ok(BiometricSetup {
                availability,
                shortcut,
                is_offered: availability == Availability::Ready
                    && shortcut == Shortcut::Off
                    && !saved.was_offered
                    && !needs_password,
                needs_password,
                is_weak: it.biometrics.is_weak(),
            })
        }
    }

    /// Lets the system ask for the user once, and from then on opens the vault that way too.
    /// Fails with [`ServiceError::ConfirmationNeeded`] if it needs the master password.
    pub struct TurnOnBiometrics {
        pub password: Option<Secret>,
        pub pin: Option<Secret>,
    }
    impl Request<Service> for TurnOnBiometrics {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            if self.pin.as_ref().is_some_and(|it| is_pin_too_short(it)) {
                return Err(ServiceError::WeakPassword);
            }
            let _turn = it.asking.try_lock().map_err(|_| ServiceError::Cancelled)?;
            let epoch = it.vault.epoch();
            let password = self.password.as_ref().map(|it| it.as_str());
            let key = it
                .accounts
                .lock()
                .await
                .key_for_biometrics(password)
                .await?;
            let with = WrappingKey::random().map_err(|_| ServiceError::Damaged)?;
            let id = Uuid::new_v4();
            it.biometrics.store(&id.to_string(), with.expose()).await?;
            let accounts = it.accounts.lock().await;
            let result = accounts
                .turn_on_biometrics(epoch, key, with, id, self.pin)
                .await;
            if result.is_err() {
                let _ = it.biometrics.remove(&id.to_string()).await;
            }
            result
        }
    }

    pub struct TurnOffBiometrics;
    impl Request<Service> for TurnOffBiometrics {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.accounts.lock().await.turn_off_biometrics()
        }
    }

    /// Never offers it again.
    pub struct DeclineBiometrics;
    impl Request<Service> for DeclineBiometrics {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.accounts.lock().await.decline_biometrics()
        }
    }

    pub struct Lock(pub LockReason);
    impl Request<Service> for Lock {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.lock(self.0);
            Ok(())
        }
    }

    /// The names of everything in the vault.
    pub struct GetIndex;
    impl Request<Service> for GetIndex {
        type Reply = Arc<Index>;
        async fn run(self, it: Arc<Service>) -> Result<Arc<Index>, ServiceError> {
            tokio::task::spawn_blocking(move || it.vault.index().map(Arc::new))
                .await
                .map_err(|_| ServiceError::Stopped)?
        }
    }

    /// One item without its secrets.
    pub struct GetDetail(pub String);
    impl Request<Service> for GetDetail {
        type Reply = ItemDetail;
        async fn run(self, it: Arc<Service>) -> Result<ItemDetail, ServiceError> {
            it.vault.detail(&self.0)
        }
    }

    /// One value of an item, secret or not. For a one-time code, the code of this moment.
    pub struct Reveal {
        pub item_id: String,
        pub field: String,
    }
    impl Request<Service> for Reveal {
        type Reply = Secret;
        async fn run(self, it: Arc<Service>) -> Result<Secret, ServiceError> {
            it.vault.reveal(&self.item_id, &self.field)
        }
    }

    /// One item with its secrets, for editing.
    pub struct GetDraft(pub String);
    impl Request<Service> for GetDraft {
        type Reply = Draft;
        async fn run(self, it: Arc<Service>) -> Result<Draft, ServiceError> {
            it.vault.draft(&self.0)
        }
    }

    /// Stores a new or an edited item and returns its ID. The server gets it as soon as it can be
    /// reached.
    pub struct Save(pub Draft);
    impl Request<Service> for Save {
        type Reply = String;
        async fn run(self, it: Arc<Service>) -> Result<String, ServiceError> {
            let id = it.vault.save(&self.0)?;
            it.changed();
            Ok(id)
        }
    }

    /// Moves an item to the trash.
    pub struct Trash(pub String);
    impl Request<Service> for Trash {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.vault.trash(&self.0)?;
            it.changed();
            Ok(())
        }
    }

    /// Takes an item out of the trash.
    pub struct Restore(pub String);
    impl Request<Service> for Restore {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.vault.restore(&self.0)?;
            it.changed();
            Ok(())
        }
    }

    pub struct GetCode(pub String);
    impl Request<Service> for GetCode {
        type Reply = Code;
        async fn run(self, it: Arc<Service>) -> Result<Code, ServiceError> {
            it.vault.code(&self.0)
        }
    }

    /// Proves the master password for an item that asks for it. Counts for a few minutes.
    pub struct Confirm {
        pub item_id: String,
        pub password: Secret,
    }
    impl Request<Service> for Confirm {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.accounts
                .lock()
                .await
                .confirm(&self.password, &self.item_id)
                .await
        }
    }

    /// Sends our changes and brings those of the server. Emits [`Event::VaultChanged`] if there were any.
    pub struct Sync;
    impl Request<Service> for Sync {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.sync().await
        }
    }

    /// The paired browsers, and what goes on with them.
    pub struct GetBrowsers;
    impl Request<Service> for GetBrowsers {
        type Reply = BridgeState;
        async fn run(self, it: Arc<Service>) -> Result<BridgeState, ServiceError> {
            Ok(it.browsers()?.state())
        }
    }

    /// The browsers on this computer.
    pub struct GetInstalled;
    impl Request<Service> for GetInstalled {
        type Reply = Vec<Installed>;
        async fn run(self, _: Arc<Service>) -> Result<Vec<Installed>, ServiceError> {
            tokio::task::spawn_blocking(manifests::installed)
                .await
                .map_err(|_| ServiceError::Stopped)
        }
    }

    /// Lets the browsers find this app, and accepts one new one. The rest comes with
    /// [`Event::BrowsersChanged`].
    pub struct StartPairing;
    impl Request<Service> for StartPairing {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            tokio::task::spawn_blocking(manifests::register)
                .await
                .map_err(|_| ServiceError::Stopped)??;
            it.browsers()?.start_pairing();
            Ok(())
        }
    }

    /// The user sees the same words in the browser.
    pub struct ConfirmPairing;
    impl Request<Service> for ConfirmPairing {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.browsers()?.confirm_pairing();
            Ok(())
        }
    }

    pub struct CancelPairing;
    impl Request<Service> for CancelPairing {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.browsers()?.cancel_pairing();
            Ok(())
        }
    }

    pub struct RemoveBrowser(pub String);
    impl Request<Service> for RemoveBrowser {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            Ok(it.browsers()?.remove(&self.0)?)
        }
    }

    /// Whether a browser opens without a question while the vault is open here.
    pub struct TrustBrowser {
        pub id: String,
        pub is_trusted: bool,
    }
    impl Request<Service> for TrustBrowser {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            Ok(it.browsers()?.trust(&self.id, self.is_trusted)?)
        }
    }

    /// Unlocks the browser that asks. `trusts` is for the next times.
    pub struct AllowBrowser {
        /// Of the question, not of the browser.
        pub asking: String,
        pub proof: Proof,
        pub trusts: bool,
    }
    impl Request<Service> for AllowBrowser {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            match self.proof {
                Proof::Unlocked => {}
                Proof::Password(password) => it.accounts.lock().await.check(&password).await?,
                Proof::Fingerprint { pin } => {
                    let _turn = it.asking.try_lock().map_err(|_| ServiceError::Cancelled)?;
                    let id = Accounts::biometric_key(&it.files)?;
                    let answer = it.biometrics.release(&id.to_string()).await;
                    let accounts = it.accounts.lock().await;
                    accounts.biometrics_answered(id, answer, pin).await?;
                }
            }
            let browsers = it.browsers()?;
            let browser = browsers.answer(&self.asking, true)?;
            if self.trusts {
                browsers.trust(&browser, true)?;
            }
            Ok(())
        }
    }

    pub struct RefuseBrowser(pub String);
    impl Request<Service> for RefuseBrowser {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.biometrics.cancel().await;
            it.browsers()?.answer(&self.0, false)?;
            Ok(())
        }
    }

    /// Opens the website of a login in the browser used last, which fills it in. Returns the name
    /// of the browser, or `None` if none is connected.
    pub struct OpenAndFill {
        pub item_id: String,
        pub uri: String,
    }
    impl Request<Service> for OpenAndFill {
        type Reply = Option<String>;
        async fn run(self, it: Arc<Service>) -> Result<Option<String>, ServiceError> {
            Ok(it.browsers()?.open_and_fill(&self.item_id, &self.uri))
        }
    }

    pub struct GetPreferences;
    impl Request<Service> for GetPreferences {
        type Reply = Preferences;
        async fn run(self, it: Arc<Service>) -> Result<Preferences, ServiceError> {
            Ok(it.files.read(preferences::FILE).unwrap_or_default())
        }
    }

    pub struct SetPreferences(pub Preferences);
    impl Request<Service> for SetPreferences {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.files.write(preferences::FILE, &self.0)
        }
    }

    /// Before the app ends. Takes at most half a second.
    pub struct Quit;
    impl Request<Service> for Quit {
        type Reply = ();
        async fn run(self, it: Arc<Service>) -> Result<(), ServiceError> {
            it.vault.lock();
            if let Some(browsers) = &it.browsers {
                browsers.locked(LockReason::Quit.name());
                browsers.stop().await;
            }
            Ok(())
        }
    }

    /// Seconds until the next password is accepted.
    #[must_use]
    pub fn seconds_until(retry_at: i64) -> u64 {
        u64::try_from((retry_at - now_ms() + 999) / 1000).unwrap_or_default()
    }
}
