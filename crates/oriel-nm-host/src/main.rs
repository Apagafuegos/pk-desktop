//! Browsers start this program and talk to it over its input and output. It carries the messages
//! to the desktop app and back. It has no keys, cannot read what it carries, and writes no files.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::{ExitCode, exit};

use oriel_endpoint::{
    CHROMIUM_ORIGIN, FIREFOX_ID, Hello, connect, folder, read_message, write_message,
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::io::{AsyncRead, AsyncWrite};

/// The only answer that this program gives itself.
const NOT_RUNNING: &[u8] = br#"{"v":1,"error":"desktop-not-running"}"#;

/// Chromium names the page that asks, Firefox a file and then the extension.
fn is_ours(arguments: &[String]) -> bool {
    match arguments {
        [origin, ..] if origin.starts_with("chrome-extension:") => origin == CHROMIUM_ORIGIN,
        [_, id, ..] => id == FIREFOX_ID,
        _ => false,
    }
}

fn name_in(program: &str) -> Option<&'static str> {
    let program = program.to_lowercase();
    let names = [
        ("brave", "Brave"),
        ("vivaldi", "Vivaldi"),
        ("edge", "Microsoft Edge"),
        ("chromium", "Chromium"),
        ("chrome", "Google Chrome"),
        ("firefox", "Firefox"),
    ];
    let mut names = names.into_iter();
    names.find(|it| program.contains(it.0)).map(|it| it.1)
}

/// The browser that has started this program. Windows puts a shell in between.
fn browser(is_firefox: bool) -> &'static str {
    let mut system = System::new().ok();
    let mut id = sysinfo::get_current_pid().ok();
    for _ in 0..4 {
        let (Some(now), Some(system)) = (id, system.as_mut()) else {
            break;
        };
        let parent = refresh(system, now).and_then(|it| it.parent());
        let program = parent.and_then(|it| {
            let path = refresh(system, it)?.exe()?;
            name_in(&path.to_string_lossy())
        });
        if let Some(name) = program {
            return name;
        }
        id = parent;
    }
    if is_firefox {
        "Firefox"
    } else {
        "Google Chrome"
    }
}

fn refresh(system: &mut System, id: Pid) -> Option<&sysinfo::Process> {
    let what = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[id]), false, what);
    system.process(id)
}

/// Until one side ends.
async fn carry(mut from: impl AsyncRead + Unpin, mut to: impl AsyncWrite + Unpin) {
    while let Ok(Some(message)) = read_message(&mut from).await {
        if write_message(&mut to, &message).await.is_err() {
            return;
        }
    }
}

async fn run(name: &str) -> ExitCode {
    let (input, mut output) = (tokio::io::stdin(), tokio::io::stdout());
    let hello = Hello::Browser { name: name.into() };
    let hello = serde_json::to_vec(&hello).unwrap_or_default();
    let mut app = match connect(&folder()).await {
        Ok(app) => app,
        Err(_) => {
            let _ = write_message(&mut output, NOT_RUNNING).await;
            return ExitCode::FAILURE;
        }
    };
    if write_message(&mut app, &hello).await.is_err() {
        return ExitCode::FAILURE;
    }
    let (from_app, to_app) = tokio::io::split(app);
    tokio::select! {
        () = carry(input, to_app) => {}
        () = carry(from_app, output) => {}
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if !is_ours(&arguments) {
        return ExitCode::FAILURE;
    }
    let is_firefox = arguments.get(1).is_some_and(|it| it == FIREFOX_ID);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        return ExitCode::FAILURE;
    };
    let code = runtime.block_on(run(browser(is_firefox)));
    // A thread may still wait for the browser to say something.
    exit(i32::from(code != ExitCode::SUCCESS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_extension_gets_through() {
        let is_ours =
            |all: &[&str]| is_ours(&all.iter().map(|it| (*it).into()).collect::<Vec<_>>());
        assert!(is_ours(&[CHROMIUM_ORIGIN]));
        assert!(is_ours(&[CHROMIUM_ORIGIN, "--parent-window=0"]));
        assert!(is_ours(&["/home/jane/com.oriel.bridge.json", FIREFOX_ID]));
        assert!(!is_ours(&[]));
        assert!(!is_ours(&[
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
        ]));
        assert!(!is_ours(&[
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/",
            FIREFOX_ID
        ]));
        assert!(!is_ours(&[
            "/home/jane/com.oriel.bridge.json",
            "other@example.com"
        ]));
    }

    #[test]
    fn browsers_are_known_by_their_programs() {
        assert_eq!(name_in("/opt/google/chrome/chrome"), Some("Google Chrome"));
        assert_eq!(name_in("/opt/brave.com/brave/brave"), Some("Brave"));
        assert_eq!(name_in("/usr/lib/chromium/chromium"), Some("Chromium"));
        assert_eq!(
            name_in(r"C:\Program Files\Microsoft\Edge\msedge.exe"),
            Some("Microsoft Edge")
        );
        assert_eq!(name_in("/usr/bin/bash"), None);
    }
}
