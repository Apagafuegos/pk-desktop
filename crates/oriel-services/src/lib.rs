//! Everything the desktop app does without its interface: the account, the vault and its
//! synchronization. Runs on a runtime of its own, see [`bridge`].

mod account;
mod biometrics;
pub mod bridge;
mod browsers;
mod detail;
mod draft;
mod error;
mod files;
mod net;
mod preferences;
mod records;
mod search;
mod server_url;
mod service;
mod tokens;
mod vault;

pub use account::{Method, SignInStep};
pub use biometrics::{MIN_PIN, Shortcut};
pub use browsers::Proof;
pub use detail::{Field, FieldValue, ItemDetail};
pub use draft::{Draft, InputKind, PublicKey};
pub use error::ServiceError;
pub use oriel_bridge::manifests::{Installed, unregister as unregister_browsers};
pub use oriel_bridge::{
    Asking, BridgeState, Browser, EndpointError, Pairing, PairingProblem, Show, endpoint,
};
pub use oriel_domain::SecretString;
pub use oriel_domain::generator;
pub use oriel_domain::models::{self, ItemKind, ItemSummary};
pub use oriel_platform::{Availability, BiometricVault};
pub use preferences::Preferences;
pub use search::Search;
pub use service::{AccountState, BiometricSetup, Event, LockReason, Service, requests};
pub use vault::{Code, FolderName, Index};

/// Lets the app that runs already come to the front. Returns whether there is one.
#[must_use]
pub fn show_running(what: Show) -> bool {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    runtime.is_ok_and(|it| it.block_on(oriel_bridge::show(what)))
}

/// Text that is wiped from memory once nobody needs it.
pub type Secret = zeroize::Zeroizing<String>;

/// Milliseconds since 1970.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |it| i64::try_from(it.as_millis()).unwrap_or(i64::MAX))
}
