//! One combination of keys that works in every application.

#[cfg(target_os = "linux")]
mod portal;

use std::str::FromStr;
use std::sync::Arc;

use global_hotkey::hotkey::{HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// `cmdorctrl` is the command key on macOS.
pub const DEFAULT_HOTKEY: &str = "cmdorctrl+shift+space";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyState {
    Off,
    /// As it was set.
    On(String),
    /// The desktop environment decides about the keys. This is how it calls them, which is empty as
    /// long as the user has chosen none there.
    BySystem(String),
    /// Another application has this combination.
    Taken(String),
    /// This desktop environment has no such thing. It can still start the app with `--launcher`.
    Unsupported,
}

type Told = Arc<dyn Fn() + Send + Sync>;

/// Works for as long as it is there. Belongs to the main thread.
pub struct Hotkey {
    manager: Option<GlobalHotKeyManager>,
    current: Option<HotKey>,
    state: HotkeyState,
    #[cfg(target_os = "linux")]
    portal: Option<portal::Portal>,
}

/// Whether something can be a hotkey: letters alone would take them away from everybody else.
#[must_use]
pub fn is_hotkey(keys: &str) -> bool {
    let strong = Modifiers::CONTROL | Modifiers::ALT | Modifiers::META;
    HotKey::from_str(keys).is_ok_and(|it| it.mods.intersects(strong))
}

impl Hotkey {
    /// `pressed` and `changed` are called on other threads. `changed` says that there is another
    /// [`Self::state`]. `description` is what the desktop environment may show for it.
    pub fn new(
        description: &str,
        pressed: impl Fn() + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let pressed: Told = Arc::new(pressed);
        let changed: Told = Arc::new(changed);
        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|it| !it.is_empty()) {
            return Self {
                manager: None,
                current: None,
                state: HotkeyState::Off,
                portal: Some(portal::Portal::new(description, pressed, changed)),
            };
        }
        let _ = (description, changed);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                pressed();
            }
        }));
        Self {
            manager: GlobalHotKeyManager::new().ok(),
            current: None,
            state: HotkeyState::Off,
            #[cfg(target_os = "linux")]
            portal: None,
        }
    }

    /// Replaces the combination. `None` turns it off.
    pub fn set(&mut self, keys: Option<&str>) {
        #[cfg(target_os = "linux")]
        if let Some(portal) = &mut self.portal {
            return portal.set(keys);
        }
        let Some(manager) = &self.manager else {
            self.state = HotkeyState::Unsupported;
            return;
        };
        if let Some(old) = self.current.take() {
            let _ = manager.unregister(old);
        }
        self.state = match keys {
            None => HotkeyState::Off,
            Some(keys) => {
                let key = HotKey::from_str(keys).ok();
                match key.map(|it| (it, manager.register(it))) {
                    Some((key, Ok(()))) => {
                        self.current = Some(key);
                        HotkeyState::On(keys.to_owned())
                    }
                    _ => HotkeyState::Taken(keys.to_owned()),
                }
            }
        };
    }

    #[must_use]
    pub fn state(&self) -> HotkeyState {
        #[cfg(target_os = "linux")]
        if let Some(portal) = &self.portal {
            return portal.state();
        }
        self.state.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_needs_more_than_a_letter() {
        for good in [DEFAULT_HOTKEY, "ctrl+alt+k", "super+f5", "alt+1"] {
            assert!(is_hotkey(good), "{good}");
        }
        for bad in ["k", "shift+k", "ctrl", "ctrl+", ""] {
            assert!(!is_hotkey(bad), "{bad}");
        }
    }
}
