//! The real program between a browser and an app that the test plays.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use oriel_endpoint::{CHROMIUM_ORIGIN, Hello, Listener, read_message, write_message};
use tokio::process::{Child, Command};
use tokio::time::timeout;

fn start(folder: &Path, origin: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_oriel-nm-host"))
        .arg(origin)
        .env("ORIEL_RUNTIME_DIR", folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

async fn ends(child: &mut Child) {
    timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn relay_carries_messages_until_one_side_ends() {
    let base = tempfile::tempdir().unwrap();
    let folder = base.path().join("run");
    let mut listener = Listener::bind(&folder).await.unwrap();
    for is_browser_first in [true, false] {
        let mut child = start(&folder, CHROMIUM_ORIGIN);
        let (mut input, mut output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let mut app = listener.accept().await.unwrap();
        let hello = read_message(&mut app).await.unwrap().unwrap();
        assert!(matches!(
            serde_json::from_slice(&hello).unwrap(),
            Hello::Browser { .. }
        ));
        write_message(&mut input, b"{\"v\":1}").await.unwrap();
        assert_eq!(read_message(&mut app).await.unwrap().unwrap(), b"{\"v\":1}");
        write_message(&mut app, b"{\"v\":2}").await.unwrap();
        assert_eq!(
            read_message(&mut output).await.unwrap().unwrap(),
            b"{\"v\":2}"
        );
        if is_browser_first {
            drop(input);
            ends(&mut child).await;
            assert!(read_message(&mut app).await.unwrap().is_none());
        } else {
            drop(app);
            ends(&mut child).await;
        }
    }
}

#[tokio::test]
async fn relay_says_that_the_app_is_not_running() {
    let base = tempfile::tempdir().unwrap();
    let mut child = start(base.path(), CHROMIUM_ORIGIN);
    let mut output = child.stdout.take().unwrap();
    let message = read_message(&mut output).await.unwrap().unwrap();
    assert_eq!(message, br#"{"v":1,"error":"desktop-not-running"}"#);
    ends(&mut child).await;
}

#[tokio::test]
async fn relay_does_nothing_for_other_extensions() {
    let base = tempfile::tempdir().unwrap();
    let folder = base.path().join("run");
    let mut listener = Listener::bind(&folder).await.unwrap();
    let mut child = start(
        &folder,
        "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/",
    );
    let mut output = child.stdout.take().unwrap();
    assert!(read_message(&mut output).await.unwrap().is_none());
    ends(&mut child).await;
    let nobody = timeout(Duration::from_millis(100), listener.accept()).await;
    assert!(nobody.is_err());
}
