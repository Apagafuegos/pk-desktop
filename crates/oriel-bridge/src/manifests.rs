//! Tells browsers where the relay is. Each looks for a small file in a place of its own, and on
//! Windows for a registry entry that names the file. Only the user's own places are used.

use std::path::{Path, PathBuf};

use oriel_endpoint::{CHROMIUM_ORIGIN, FIREFOX_ID, HOST};
use serde_json::json;

use crate::BridgeError;

/// Everything that is read and written here is below these.
#[derive(Debug, Clone)]
struct Places {
    /// Linux: `~/.config`, macOS: `~/Library/Application Support`, Windows: `%LOCALAPPDATA%`.
    config: PathBuf,
    home: PathBuf,
    relay: PathBuf,
}

impl Places {
    fn here() -> Option<Self> {
        let config = if cfg!(windows) {
            dirs::data_local_dir()
        } else {
            dirs::config_dir()
        };
        Some(Self {
            config: config?,
            home: dirs::home_dir()?,
            relay: relay()?,
        })
    }
}

/// Installed next to the app.
fn relay() -> Option<PathBuf> {
    let app = std::env::current_exe().ok()?;
    let app = app.canonicalize().unwrap_or(app);
    let name = format!("oriel-nm-host{}", std::env::consts::EXE_SUFFIX);
    Some(app.with_file_name(name))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Chromium,
    Firefox,
}

struct Known {
    name: &'static str,
    family: Family,
    /// Below the configuration of the user. The browser makes it when it runs for the first time.
    linux: &'static str,
    macos: &'static str,
    windows: &'static str,
    /// Below `HKEY_CURRENT_USER\Software`. Some read the entries of Chrome.
    #[cfg_attr(not(windows), allow(dead_code))]
    registry: &'static str,
    /// Of Flatpak and Snap, where the browser cannot start other programs.
    boxed: &'static [&'static str],
}

const KNOWN: [Known; 6] = [
    Known {
        name: "Firefox",
        family: Family::Firefox,
        linux: "",
        macos: "Firefox",
        windows: "Mozilla/Firefox",
        registry: "Mozilla",
        boxed: &[".var/app/org.mozilla.firefox"],
    },
    Known {
        name: "Google Chrome",
        family: Family::Chromium,
        linux: "google-chrome",
        macos: "Google/Chrome",
        windows: "Google/Chrome",
        registry: "Google\\Chrome",
        boxed: &[".var/app/com.google.Chrome"],
    },
    Known {
        name: "Chromium",
        family: Family::Chromium,
        linux: "chromium",
        macos: "Chromium",
        windows: "Chromium",
        registry: "Chromium",
        boxed: &["snap/chromium", ".var/app/org.chromium.Chromium"],
    },
    Known {
        name: "Microsoft Edge",
        family: Family::Chromium,
        linux: "microsoft-edge",
        macos: "Microsoft Edge",
        windows: "Microsoft/Edge",
        registry: "Microsoft\\Edge",
        boxed: &[".var/app/com.microsoft.Edge"],
    },
    Known {
        name: "Brave",
        family: Family::Chromium,
        linux: "BraveSoftware/Brave-Browser",
        macos: "BraveSoftware/Brave-Browser",
        windows: "BraveSoftware/Brave-Browser",
        registry: "Google\\Chrome",
        boxed: &["snap/brave", ".var/app/com.brave.Browser"],
    },
    Known {
        name: "Vivaldi",
        family: Family::Chromium,
        linux: "vivaldi",
        macos: "Vivaldi",
        windows: "Vivaldi",
        registry: "Google\\Chrome",
        boxed: &[".var/app/com.vivaldi.Vivaldi"],
    },
];

impl Known {
    fn is_installed(&self, at: &Places) -> bool {
        if cfg!(windows) {
            at.config.join(self.windows).is_dir()
        } else if cfg!(target_os = "macos") {
            at.config.join(self.macos).is_dir()
        } else if self.family == Family::Firefox {
            // The one of Ubuntu is a Snap, which asks the system to start the relay.
            [
                ".mozilla/firefox",
                ".config/mozilla/firefox",
                "snap/firefox",
            ]
            .iter()
            .any(|it| at.home.join(it).is_dir())
        } else {
            at.config.join(self.linux).is_dir()
        }
    }

    fn is_boxed(&self, at: &Places) -> bool {
        cfg!(target_os = "linux") && self.boxed.iter().any(|it| at.home.join(it).is_dir())
    }

    /// Where this browser looks for the file. On Windows, it can be anywhere.
    fn folders(&self, at: &Places) -> Vec<PathBuf> {
        if cfg!(windows) {
            return vec![at.config.join("oriel").join(match self.family {
                Family::Chromium => "chromium",
                Family::Firefox => "firefox",
            })];
        }
        let hosts = "NativeMessagingHosts";
        if cfg!(target_os = "macos") {
            return vec![match self.family {
                Family::Chromium => at.config.join(self.macos).join(hosts),
                Family::Firefox => at.config.join("Mozilla").join(hosts),
            }];
        }
        if self.family == Family::Chromium {
            return vec![at.config.join(self.linux).join(hosts)];
        }
        // Newer versions of Firefox may keep everything below `.config`.
        let mut all = vec![at.home.join(".mozilla/native-messaging-hosts")];
        let new = at.home.join(".config/mozilla");
        if new.is_dir() {
            all.push(new.join("native-messaging-hosts"));
        }
        all
    }

    fn content(&self, at: &Places) -> String {
        let mut it = json!({
            "name": HOST,
            "description": "Oriel",
            "path": at.relay,
            "type": "stdio",
        });
        match self.family {
            Family::Chromium => it["allowed_origins"] = json!([CHROMIUM_ORIGIN]),
            Family::Firefox => it["allowed_extensions"] = json!([FIREFOX_ID]),
        }
        format!("{it:#}\n")
    }

    fn files(&self, at: &Places) -> Vec<PathBuf> {
        let folders = self.folders(at).into_iter();
        folders.map(|it| it.join(format!("{HOST}.json"))).collect()
    }

    fn is_registered(&self, at: &Places) -> bool {
        self.files(at).iter().any(|it| it.exists())
    }

    fn register(&self, at: &Places) -> std::io::Result<()> {
        let content = self.content(at);
        for file in self.files(at) {
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder)?;
            }
            if std::fs::read_to_string(&file).ok().as_deref() != Some(&content) {
                std::fs::write(&file, &content)?;
            }
            self.enter(&file)?;
        }
        Ok(())
    }

    fn unregister(&self, at: &Places) {
        for file in self.files(at) {
            let _ = std::fs::remove_file(file);
        }
        self.leave();
    }

    #[cfg(windows)]
    fn enter(&self, file: &Path) -> std::io::Result<()> {
        let key = format!("Software\\{}\\NativeMessagingHosts\\{HOST}", self.registry);
        let entered = windows_registry::CURRENT_USER
            .create(key)
            .and_then(|it| it.set_string("", file.to_string_lossy().as_ref()));
        entered.map_err(std::io::Error::other)
    }
    #[cfg(windows)]
    fn leave(&self) {
        let key = format!("Software\\{}\\NativeMessagingHosts\\{HOST}", self.registry);
        let _ = windows_registry::CURRENT_USER.remove_tree(key);
    }
    #[cfg(not(windows))]
    #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
    fn enter(&self, _: &Path) -> std::io::Result<()> {
        Ok(())
    }
    #[cfg(not(windows))]
    #[allow(clippy::unused_self)]
    fn leave(&self) {}
}

/// A browser on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub name: &'static str,
    /// Its package keeps it from reaching the app.
    pub is_boxed: bool,
}

fn installed_in(at: &Places) -> Vec<Installed> {
    let all = KNOWN.iter().filter_map(|it| {
        let is_installed = it.is_installed(at);
        (is_installed || it.is_boxed(at)).then_some(Installed {
            name: it.name,
            is_boxed: !is_installed,
        })
    });
    all.collect()
}

/// The browsers that this user has.
#[must_use]
pub fn installed() -> Vec<Installed> {
    Places::here().map_or_else(Vec::new, |it| installed_in(&it))
}

/// Lets all browsers of this user find the relay. Until they are paired, that opens nothing.
pub fn register() -> Result<(), BridgeError> {
    let at = Places::here().ok_or(BridgeError::Storage)?;
    register_in(&at)
}

fn register_in(at: &Places) -> Result<(), BridgeError> {
    if !at.relay.is_file() {
        return Err(BridgeError::NotFound);
    }
    let mut all = KNOWN.iter().filter(|it| it.is_installed(at));
    all.try_for_each(|it| it.register(at))
        .map_err(|_| BridgeError::Storage)
}

/// After the app was moved, the browsers that know it already have to learn its new place.
pub(crate) fn repair() {
    if let Some(at) = Places::here() {
        repair_in(&at);
    }
}

fn repair_in(at: &Places) {
    if at.relay.is_file() {
        for browser in KNOWN.iter().filter(|it| it.is_registered(at)) {
            let _ = browser.register(at);
        }
    }
}

/// Removes everything that [`register`] has made. For uninstalling.
pub fn unregister() {
    if let Some(at) = Places::here() {
        KNOWN.iter().for_each(|it| it.unregister(&at));
    }
}

#[cfg(all(test, target_os = "linux"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::*;

    fn places(home: &Path) -> Places {
        for folder in [
            ".config/google-chrome",
            ".mozilla/firefox",
            "snap/chromium",
            "app",
        ] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        let relay = home.join("app/oriel-nm-host");
        fs::write(&relay, "").unwrap();
        Places {
            config: home.join(".config"),
            home: home.to_owned(),
            relay,
        }
    }

    #[test]
    fn manifests_name_the_relay_and_only_our_extension() {
        let home = tempfile::tempdir().unwrap();
        let at = places(home.path());
        let names = installed_in(&at);
        let names: Vec<_> = names.iter().map(|it| (it.name, it.is_boxed)).collect();
        assert_eq!(
            names,
            [
                ("Firefox", false),
                ("Google Chrome", false),
                ("Chromium", true)
            ]
        );
        register_in(&at).unwrap();

        let read = |folder: &str| -> serde_json::Value {
            let file = home.path().join(folder).join("com.oriel.bridge.json");
            serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
        };
        let chrome = read(".config/google-chrome/NativeMessagingHosts");
        assert_eq!(chrome["name"], HOST);
        assert_eq!(chrome["path"], json!(at.relay));
        assert_eq!(chrome["allowed_origins"], json!([CHROMIUM_ORIGIN]));
        let firefox = read(".mozilla/native-messaging-hosts");
        assert_eq!(firefox["allowed_extensions"], json!([FIREFOX_ID]));
        assert!(!home.path().join(".config/chromium").exists());
    }

    #[test]
    fn manifests_follow_the_app_and_go_with_it() {
        let home = tempfile::tempdir().unwrap();
        let mut at = places(home.path());
        register_in(&at).unwrap();
        fs::create_dir_all(home.path().join(".config/vivaldi")).unwrap();
        at.relay = home.path().join("app/moved");
        assert_eq!(register_in(&at), Err(BridgeError::NotFound));
        fs::write(&at.relay, "").unwrap();
        repair_in(&at);
        let file = home
            .path()
            .join(".config/google-chrome/NativeMessagingHosts/com.oriel.bridge.json");
        assert!(fs::read_to_string(&file).unwrap().contains("app/moved"));
        // Repairing does not tell anybody new.
        assert!(
            !home
                .path()
                .join(".config/vivaldi/NativeMessagingHosts")
                .exists()
        );
        KNOWN.iter().for_each(|it| it.unregister(&at));
        assert!(!file.exists());
    }
}
