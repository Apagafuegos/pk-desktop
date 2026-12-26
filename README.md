# Oriel for the desktop

The desktop app of Oriel, a password manager for your own server. It is written in Rust with [GPUI](https://gpui.rs) and runs on Linux, macOS and Windows.

## Install

Each [release](https://github.com/Apagafuegos/oriel-desktop/releases) has a `.deb` for Debian and Ubuntu, a `.dmg` for macOS and an installer for Windows. The programs are not signed by Apple or Microsoft, so these systems ask before they open them for the first time.

## Connect a browser

The browser needs the [Oriel extension](https://github.com/Apagafuegos/oriel-extension).

1. In Oriel, open Settings and choose “Connect a browser”.
2. In the settings of the extension, choose “Connect the desktop app”.
3. Compare the five words that both of them show, and confirm them on both sides.

From then on, the desktop app unlocks and locks the browser, and “Open and fill” opens the website of a login with the form already filled in. Browsers from Snap or Flatpak are kept apart from other programs, so use the ones from the website of the browser.

## Quick search

`Ctrl+Shift+Space` (`⌘⇧Space` on macOS) opens a search over every other window. `Enter` opens the login in the browser and fills it in. The keys can be changed in Settings. On a desktop that lets no program choose keys, make a shortcut there that runs `oriel-desktop --launcher`.

Oriel keeps running for this when its window is closed. Settings has a switch for it.

## Run it from source

```bash
cargo build -p oriel-nm-host   # what browsers start to reach the app
cargo run -p oriel-app
```

On Debian or Ubuntu, building needs `libfontconfig-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev`, and running needs a Vulkan driver.

| Variable | What it does |
|---|---|
| `ORIEL_DATA_DIR` | Keeps the files in this folder, for a second account or a test |
| `ORIEL_RUNTIME_DIR` | Keeps the socket for browsers in this folder. Its path has to be short |
| `ORIEL_LANG` | Uses this language, such as `de` |
| `ORIEL_APPEARANCE` | `light`, `dark` or `contrast` instead of what the system says |

## Fingerprint on Linux

Unlocking with a fingerprint needs a reader with an enrolled finger (`fprintd`), a keyring such as GNOME Keyring or KDE Wallet, and the question that Oriel lets polkit ask. When running from source, install the question first:

```bash
sudo install -m644 packaging/linux/com.oriel.desktop.policy /usr/share/polkit-1/actions/
```

## Packages

```bash
scripts/package.sh
```

This puts the package for the system it runs on into `dist`. A tag such as `v0.1.0` builds all of them and publishes a release.

## Shortcuts

| Keys (⌘ on macOS) | What they do |
|---|---|
| `Ctrl+F` | Search |
| `↑` `↓` `Enter` | Choose and open an item, also while typing in the search |
| `Ctrl+U` `Ctrl+P` `Ctrl+T` | Copy the user name, the password, the one-time code |
| `Ctrl+N` `Ctrl+E` `Ctrl+S` | Add an item, edit the one that is open, save it |
| `Ctrl+L` | Lock |
| `Esc` | Go back, or clear the search |

## Crates

| Crate | What is in it |
|---|---|
| `oriel-app` | The window and its views |
| `oriel-ui` | The look, the controls and the shortcuts. The only crate that depends on GPUI |
| `oriel-services` | Account, vault, search and synchronization, on threads of their own |
| `oriel-bridge` | The other end of the extension: pairing, unlocking together, open and fill |
| `oriel-nm-host` | The small program that browsers start, which passes messages between the extension and the app |
| `oriel-endpoint` | The socket or pipe between that program and the app |
| `oriel-platform` | What differs between the systems: clipboard, crash dumps, folders, fingerprint, the keys for quick search |

Cryptography and the encrypted store come from [oriel-core](https://github.com/Apagafuegos/oriel-core), the look from [oriel-design](https://github.com/Apagafuegos/oriel-design).

The logos of websites come with the app, so that no server learns which sites are in a vault. `crates/oriel-ui/assets/logos.tsv` is the same file as in [oriel-mobile-android](https://github.com/Apagafuegos/oriel-mobile-android), whose `scripts/logos.py` makes it from [Simple Icons](https://simpleicons.org) (CC0).

What to keep in mind when changing something:

- The interface asks the services with a `Request` and never waits for the answer. Nothing blocks its thread.
- A view never holds a secret that nobody has asked to see. Locking drops the whole vault view.
- Text comes from `locales/`, which has the same keys in every language, or from `oriel-theme`.

## Tests

```bash
export ORIEL_SERVER_BIN=../oriel-server/target/debug/oriel-server
cargo test --workspace
```

Without `ORIEL_SERVER_BIN`, the tests that need a server do nothing. On Linux, the test of the fingerprint needs `dbus-run-session` and `gnome-keyring-daemon`; it uses a bus and a keyring of its own.

A server with a filled vault to look at, which prints how to sign in:

```bash
cargo test -p oriel-services --test demo -- --ignored --nocapture
```
