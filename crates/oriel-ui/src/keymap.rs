//! What can be done with the keyboard. GPUI wants its actions in a crate that depends on it, so
//! they are here and not in the app.

use gpui::{App, KeyBinding, actions};

actions!(
    oriel,
    [
        LockVault,
        FocusSearch,
        CopyUsername,
        CopyPassword,
        CopyCode,
        SelectNext,
        SelectPrevious,
        OpenItem,
        GoBack,
        NewItem,
        EditItem,
        SaveItem,
        /// In the quick search: what most people want from the item.
        UseItem,
        ShowInVault,
        QuitApp
    ]
);

/// The shortcuts, which are those of Bitwarden where it has the same.
pub fn bind_keys(cx: &mut App) {
    let here = Some("Workspace");
    // Text fields use some of these keys as well. While the search has the focus, ours count.
    let search = Some("Workspace > Search > Input");
    let mac = cfg!(target_os = "macos");
    let either = |on_mac, elsewhere| if mac { on_mac } else { elsewhere };
    let mut keys = vec![
        KeyBinding::new(either("cmd-l", "ctrl-l"), LockVault, None),
        KeyBinding::new(either("cmd-q", "ctrl-q"), QuitApp, None),
        KeyBinding::new(either("cmd-f", "ctrl-f"), FocusSearch, here),
        KeyBinding::new("escape", GoBack, here),
        KeyBinding::new(either("cmd-n", "ctrl-n"), NewItem, here),
        KeyBinding::new(either("cmd-s", "ctrl-s"), SaveItem, here),
    ];
    for context in [here, search] {
        keys.extend([
            KeyBinding::new(either("cmd-e", "ctrl-e"), EditItem, context),
            KeyBinding::new(either("cmd-u", "ctrl-u"), CopyUsername, context),
            KeyBinding::new(either("cmd-p", "ctrl-p"), CopyPassword, context),
            KeyBinding::new(either("cmd-t", "ctrl-t"), CopyCode, context),
        ]);
    }
    for context in [Some("Workspace > List"), search] {
        keys.extend([
            KeyBinding::new("down", SelectNext, context),
            KeyBinding::new("up", SelectPrevious, context),
            KeyBinding::new("enter", OpenItem, context),
        ]);
    }
    // The quick search has a window of its own.
    let quick = Some("Launcher");
    let field = Some("Launcher > Input");
    for context in [quick, field] {
        keys.extend([
            KeyBinding::new("escape", GoBack, context),
            KeyBinding::new("down", SelectNext, context),
            KeyBinding::new("up", SelectPrevious, context),
            KeyBinding::new("enter", UseItem, context),
            KeyBinding::new(either("cmd-enter", "ctrl-enter"), ShowInVault, context),
            KeyBinding::new(either("cmd-u", "ctrl-u"), CopyUsername, context),
            KeyBinding::new(either("cmd-p", "ctrl-p"), CopyPassword, context),
            KeyBinding::new(either("cmd-t", "ctrl-t"), CopyCode, context),
        ]);
    }
    cx.bind_keys(keys);
}
