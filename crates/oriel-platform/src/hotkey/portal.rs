//! Wayland lets no application see the keys of others. The desktop environment asks the user
//! instead, and tells when the keys are pressed.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use ashpd::AppID;
use ashpd::desktop::CreateSessionOptions;
use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
use futures_util::{FutureExt, StreamExt, pin_mut, select};

use super::{HotkeyState, Told};

const APP: &str = "com.oriel.desktop";
const LAUNCHER: &str = "launcher";

pub struct Portal {
    description: String,
    pressed: Told,
    changed: Told,
    state: Arc<Mutex<HotkeyState>>,
    /// Ends the session of the portal, once dropped.
    running: Option<futures_util::future::AbortHandle>,
}

impl Portal {
    pub fn new(description: &str, pressed: Told, changed: Told) -> Self {
        Self {
            description: description.to_owned(),
            pressed,
            changed,
            state: Arc::new(Mutex::new(HotkeyState::Off)),
            running: None,
        }
    }

    pub fn state(&self) -> HotkeyState {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.clone()
    }

    pub fn set(&mut self, keys: Option<&str>) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
        let Some(keys) = keys else {
            *self.state.lock().unwrap_or_else(PoisonError::into_inner) = HotkeyState::Off;
            return;
        };
        let shortcut = NewShortcut::new(LAUNCHER, self.description.clone());
        let shortcut = shortcut.preferred_trigger(trigger(keys).as_str());
        let (state, changed) = (self.state.clone(), self.changed.clone());
        let tell = move |it: HotkeyState| {
            *state.lock().unwrap_or_else(PoisonError::into_inner) = it;
            changed();
        };
        let pressed = self.pressed.clone();
        let (work, handle) = futures_util::future::abortable(async move {
            if serve(shortcut, &pressed, &tell).await.is_err() {
                tell(HotkeyState::Unsupported);
            }
        });
        self.running = Some(handle);
        thread::spawn(move || {
            let _ = zbus::block_on(work);
        });
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        self.set(None);
    }
}

/// As the shortcuts specification of freedesktop.org writes them, such as `CTRL+SHIFT+space`.
fn trigger(keys: &str) -> String {
    let parts = keys.split('+').map(|it| match it {
        "cmdorctrl" | "ctrl" => "CTRL".to_owned(),
        "shift" => "SHIFT".to_owned(),
        "alt" => "ALT".to_owned(),
        "super" => "LOGO".to_owned(),
        key => key.to_owned(),
    });
    parts.collect::<Vec<_>>().join("+")
}

async fn serve(
    shortcut: NewShortcut,
    pressed: &Told,
    tell: &impl Fn(HotkeyState),
) -> ashpd::Result<()> {
    // Older portals do not know this, and find out who asks in another way.
    if let Ok(id) = AppID::try_from(APP) {
        let _ = ashpd::register_host_app(id).await;
    }
    let portal = GlobalShortcuts::new().await?;
    let session = portal
        .create_session(CreateSessionOptions::default())
        .await?;
    let activated = portal.receive_activated().await?.fuse();
    let changes = portal.receive_shortcuts_changed().await?.fuse();
    let bound = portal
        .bind_shortcuts(&session, &[shortcut], None, BindShortcutsOptions::default())
        .await?
        .response()?;
    let name = |all: &[ashpd::desktop::global_shortcuts::Shortcut]| {
        let ours = all.iter().find(|it| it.id() == LAUNCHER);
        HotkeyState::BySystem(ours.map_or_else(String::new, |it| it.trigger_description().into()))
    };
    tell(name(bound.shortcuts()));
    pin_mut!(activated, changes);
    loop {
        select! {
            it = activated.next().fuse() => match it {
                Some(it) if it.shortcut_id() == LAUNCHER => pressed(),
                Some(_) => {}
                None => return Ok(()),
            },
            it = changes.next().fuse() => match it {
                Some(it) => tell(name(it.shortcuts())),
                None => return Ok(()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_is_written_for_the_portal() {
        assert_eq!(trigger("cmdorctrl+shift+space"), "CTRL+SHIFT+space");
        assert_eq!(trigger("super+alt+k"), "LOGO+ALT+k");
    }
}
