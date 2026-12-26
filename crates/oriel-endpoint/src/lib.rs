//! Where the desktop app and its browser relay meet on this computer, and how they pack what they
//! send. Only the user who runs the app can get in. Nothing here can read what the browser says.

mod wire;

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod system;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use system::{Listener, Stream, connect};
pub use wire::{MAX_MESSAGE, read_message, write_message};

/// The name under which browsers know the relay.
pub const HOST: &str = "com.oriel.bridge";

/// The extension in Chromium browsers. Follows from the `key` in its manifest.
pub const CHROMIUM_ORIGIN: &str = "chrome-extension://pilokmibkhjmbnfkjclejjdndjmepccg/";
/// The extension in Firefox.
pub const FIREFOX_ID: &str = "pk-extension@password-keeper";

/// Why the app cannot listen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EndpointError {
    /// Another Oriel is listening.
    #[error("another process listens already")]
    InUse,
    /// Somebody else could have made it, or could get in.
    #[error("the endpoint belongs to somebody else or is open to others")]
    Unsafe,
    #[error("the system refused")]
    System,
}

/// The first message of a connection. Whoever sends it can claim anything, so it opens nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Hello {
    /// The relay speaks for a browser, whose name is only for people.
    Browser { name: String },
    /// The user has started the app again, and wants to see the one that runs.
    Show(Show),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Show {
    Window,
    Launcher,
}

/// Tells the app that runs to come to the front. Returns whether there is one.
pub async fn show(what: Show) -> bool {
    let Ok(mut stream) = connect(&folder()).await else {
        return false;
    };
    let Ok(hello) = serde_json::to_vec(&Hello::Show(what)) else {
        return false;
    };
    write_message(&mut stream, &hello).await.is_ok()
}

/// The folder of the endpoint. `ORIEL_RUNTIME_DIR` moves it, for a second account or a test.
#[must_use]
pub fn folder() -> PathBuf {
    let named = |name: &str| std::env::var_os(name).filter(|it| !it.is_empty());
    if let Some(folder) = named("ORIEL_RUNTIME_DIR") {
        return folder.into();
    }
    let base = dirs::runtime_dir().or_else(dirs::data_local_dir);
    base.unwrap_or_else(std::env::temp_dir).join("oriel-bridge")
}
