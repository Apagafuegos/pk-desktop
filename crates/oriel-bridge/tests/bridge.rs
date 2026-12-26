//! The bridge against an extension that the test plays, over the real endpoint.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oriel_bridge::{Bridge, BridgeState, Desk, Pairing, PairingProblem, Show};
use oriel_crypto::{SessionMetadata, UserKey};
use oriel_endpoint::{Hello, Stream, connect, read_message, write_message};
use oriel_ipc_proto::{
    BridgeIdentity, IpcEnvelope, IpcMessage, NoiseTransport, PeerIdentityPublic, UnlockKey,
    decode_envelope, encode_envelope, initiator_finish, initiator_start, seal_unlock_session,
};
use tokio::time::timeout;

const SOON: Duration = Duration::from_secs(5);

struct App {
    key: UserKey,
    is_open: AtomicBool,
    asked: AtomicUsize,
    shown: AtomicUsize,
}
impl Desk for App {
    fn seal(&self, response_key: &[u8]) -> Option<(String, Vec<u8>)> {
        let metadata = SessionMetadata {
            account_id: "jane".into(),
            created_at_unix: 100,
            expires_at_unix: 200,
            auth_epoch: 1,
        };
        let is_open = self.is_open.load(Ordering::SeqCst);
        is_open.then(|| {
            let sealed = seal_unlock_session(response_key, &self.key, &metadata).unwrap();
            ("jane".into(), sealed)
        })
    }
    fn lock(&self) {
        self.is_open.store(false, Ordering::SeqCst);
    }
    fn changed(&self) {}
    fn asked(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
    }
    fn show(&self, _: Show) {
        self.shown.fetch_add(1, Ordering::SeqCst);
    }
}

struct Setup {
    folder: tempfile::TempDir,
    app: Arc<App>,
    bridge: Bridge,
}
impl Setup {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let app = Arc::new(App {
            key: UserKey::random().unwrap(),
            is_open: AtomicBool::new(true),
            asked: AtomicUsize::new(0),
            shown: AtomicUsize::new(0),
        });
        let endpoint = folder.path().join("run");
        let bridge = Bridge::start(folder.path(), endpoint.clone(), app.clone());
        while connect(&endpoint).await.is_err() {
            tokio::task::yield_now().await;
        }
        Self {
            folder,
            app,
            bridge,
        }
    }
    fn endpoint(&self) -> PathBuf {
        self.folder.path().join("run")
    }
    async fn until(&self, is_so: impl Fn(&BridgeState) -> bool) -> BridgeState {
        timeout(SOON, async {
            loop {
                let state = self.bridge.state();
                if is_so(&state) {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }
}

/// The extension.
struct Extension {
    identity: BridgeIdentity,
    desktop: Option<PeerIdentityPublic>,
}
struct Channel {
    stream: Stream,
    transport: NoiseTransport,
}

async fn send(stream: &mut Stream, content: &[u8]) {
    let frame = format!(r#"{{"v":1,"data":"{}"}}"#, STANDARD.encode(content));
    // The app may have closed already, which the next read finds.
    let _ = write_message(stream, frame.as_bytes()).await;
}
async fn receive(stream: &mut Stream) -> Option<Vec<u8>> {
    let message = timeout(SOON, read_message(stream)).await.unwrap().ok()??;
    let frame: serde_json::Value = serde_json::from_slice(&message).unwrap();
    Some(STANDARD.decode(frame["data"].as_str().unwrap()).unwrap())
}
async fn dial(setup: &Setup) -> Stream {
    let mut stream = connect(&setup.endpoint()).await.unwrap();
    let hello = Hello::Browser {
        name: "Firefox".into(),
    };
    write_message(&mut stream, &serde_json::to_vec(&hello).unwrap())
        .await
        .unwrap();
    stream
}

impl Extension {
    fn new() -> Self {
        Self {
            identity: BridgeIdentity::generate().unwrap(),
            desktop: None,
        }
    }
    async fn connect(&self, setup: &Setup) -> Option<Channel> {
        let mut stream = dial(setup).await;
        let (state, first) = initiator_start(&self.identity).unwrap();
        send(&mut stream, &first).await;
        let second = receive(&mut stream).await?;
        let (transport, third) =
            initiator_finish(state, &self.identity, &second, self.desktop.as_ref()).unwrap();
        send(&mut stream, &third).await;
        Some(Channel { stream, transport })
    }
    /// Pairs, and both users say yes.
    async fn pair(&mut self, setup: &Setup) -> Channel {
        setup.bridge.start_pairing();
        let mut channel = self.connect(setup).await.unwrap();
        let words = channel.transport.fingerprint();
        let shown = Pairing::Comparing {
            words,
            browser: "Firefox".into(),
            is_confirmed: false,
        };
        setup.until(|it| it.pairing.as_ref() == Some(&shown)).await;
        channel.hello().await;
        setup.bridge.confirm_pairing();
        assert!(channel.is_greeted().await);
        self.desktop = Some(channel.transport.peer_id().clone());
        setup
            .until(|it| it.pairing.is_none() && it.browsers.iter().any(|it| it.is_connected))
            .await;
        channel
    }
    /// Connects after the pairing.
    async fn meet(&self, setup: &Setup) -> Channel {
        let mut channel = self.connect(setup).await.unwrap();
        channel.hello().await;
        assert!(channel.is_greeted().await);
        setup
            .until(|it| it.browsers.iter().any(|it| it.is_connected))
            .await;
        channel
    }
}

impl Channel {
    async fn say(&mut self, message: IpcMessage) {
        let plain = encode_envelope(&IpcEnvelope::v1(message)).unwrap();
        let sealed = self.transport.seal(&plain).unwrap();
        send(&mut self.stream, &sealed).await;
    }
    async fn hello(&mut self) {
        self.say(IpcMessage::BridgeHello {
            client_name: "oriel-extension".into(),
            client_version: "0".into(),
        })
        .await;
    }
    async fn hear(&mut self) -> Option<IpcMessage> {
        let frame = receive(&mut self.stream).await?;
        let plain = self.transport.open(&frame).unwrap();
        Some(decode_envelope(&plain).unwrap().message)
    }
    async fn is_greeted(&mut self) -> bool {
        matches!(self.hear().await, Some(IpcMessage::BridgeHello { .. }))
    }
    async fn ask(&mut self, id: &str) -> UnlockKey {
        let key = UnlockKey::generate().unwrap();
        self.say(IpcMessage::UnlockRequest {
            request_id: id.into(),
            reason: "unlock".into(),
            response_key: key.public_key(),
        })
        .await;
        key
    }
    async fn answer(&mut self) -> (String, Option<Vec<u8>>) {
        match self.hear().await.unwrap() {
            IpcMessage::UnlockResponse {
                request_id,
                sealed_session_blob,
                ..
            } => (request_id, sealed_session_blob),
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn pairing_is_remembered_and_nobody_else_gets_in() {
    let setup = Setup::new().await;
    let mut extension = Extension::new();
    drop(extension.pair(&setup).await);
    let gone = setup.until(|it| !it.browsers[0].is_connected).await;
    assert_eq!(gone.browsers[0].name, "Firefox");
    extension.meet(&setup).await;

    let mut stranger = Extension::new().connect(&setup).await.unwrap();
    stranger.hello().await;
    assert!(stranger.hear().await.is_none());
}

#[tokio::test]
async fn pairing_needs_the_user_to_start_it() {
    let setup = Setup::new().await;
    // Without any browser, not even a handshake is answered.
    assert!(Extension::new().connect(&setup).await.is_none());
    assert_eq!(setup.bridge.state().pairing, None);
}

#[tokio::test]
async fn pairing_allows_one_try() {
    let setup = Setup::new().await;
    let mut known = Extension::new();
    drop(known.pair(&setup).await);

    // Gives up when it has seen the second message, as somebody who guesses would.
    setup.bridge.start_pairing();
    let mut stream = dial(&setup).await;
    let (_, first) = initiator_start(&Extension::new().identity).unwrap();
    send(&mut stream, &first).await;
    receive(&mut stream).await.unwrap();
    drop(stream);
    let failed = Some(Pairing::Ended(PairingProblem::Failed));
    setup.until(|it| it.pairing == failed).await;
    let mut late = Extension::new().connect(&setup).await.unwrap();
    assert!(late.hear().await.is_none());

    // A browser that is paired already does not take the try away.
    setup.bridge.start_pairing();
    let _known = known.meet(&setup).await;
    assert_eq!(setup.bridge.state().pairing, Some(Pairing::Waiting));

    // While the user compares, a second one changes nothing.
    let _first = Extension::new().connect(&setup).await.unwrap();
    let comparing = |it: &BridgeState| matches!(it.pairing, Some(Pairing::Comparing { .. }));
    let before = setup.until(comparing).await.pairing;
    let mut second = Extension::new().connect(&setup).await.unwrap();
    assert!(second.hear().await.is_none());
    assert_eq!(setup.bridge.state().pairing, before);
}

#[tokio::test]
async fn pairing_ends_if_the_browser_does_not_wait() {
    let setup = Setup::new().await;
    setup.bridge.start_pairing();
    let mut eager = Extension::new().connect(&setup).await.unwrap();
    eager.ask("1").await;
    assert!(eager.hear().await.is_none());
    let failed = Some(Pairing::Ended(PairingProblem::Failed));
    setup.until(|it| it.pairing == failed).await;
    assert!(setup.bridge.state().browsers.is_empty());
    assert_eq!(setup.app.asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn pairing_needs_a_yes_here_too() {
    let setup = Setup::new().await;
    setup.bridge.start_pairing();
    let mut extension = Extension::new().connect(&setup).await.unwrap();
    extension.hello().await;
    setup
        .until(|it| matches!(it.pairing, Some(Pairing::Comparing { .. })))
        .await;
    setup.bridge.cancel_pairing();
    assert!(extension.hear().await.is_none());
    assert_eq!(setup.bridge.state(), BridgeState::default());
}

#[tokio::test]
async fn unlock_only_after_a_yes_and_only_for_the_request() {
    let setup = Setup::new().await;
    let mut channel = Extension::new().pair(&setup).await;
    let key = channel.ask("1").await;
    let asking = setup.until(|it| it.asking.is_some()).await.asking.unwrap();
    assert_eq!(asking.browser, "Firefox");
    // One question at a time.
    channel.ask("2").await;
    assert_eq!(channel.answer().await, ("2".into(), None));

    // While the vault is locked, a yes opens nothing, and the question stays.
    setup.app.is_open.store(false, Ordering::SeqCst);
    assert!(setup.bridge.answer(&asking.id, true).is_err());
    setup.app.is_open.store(true, Ordering::SeqCst);
    let browser = setup.bridge.answer(&asking.id, true).unwrap();
    let (id, sealed) = channel.answer().await;
    assert_eq!(id, "1");
    let (opened, _) = key.open(&sealed.unwrap(), "jane", 150).unwrap();
    assert!(opened == setup.app.key);
    assert!(setup.bridge.answer(&asking.id, true).is_err());

    setup.bridge.trust(&browser, true).unwrap();
    channel.ask("3").await;
    assert!(channel.answer().await.1.is_some());
    // The fourth within a minute.
    channel.ask("4").await;
    assert_eq!(channel.answer().await, ("4".into(), None));
    assert_eq!(setup.app.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unlock_question_goes_with_the_browser_that_asked() {
    let setup = Setup::new().await;
    let mut channel = Extension::new().pair(&setup).await;
    channel.ask("1").await;
    setup.until(|it| it.asking.is_some()).await;
    drop(channel);
    setup.until(|it| it.asking.is_none()).await;
}

#[tokio::test]
async fn lock_goes_both_ways_and_with_the_app() {
    let setup = Setup::new().await;
    let mut channel = Extension::new().pair(&setup).await;
    channel
        .say(IpcMessage::LockBroadcast {
            reason: "user".into(),
        })
        .await;
    timeout(SOON, async {
        while setup.app.is_open.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    setup.bridge.locked("quit");
    setup.bridge.stop().await;
    assert!(matches!(
        channel.hear().await,
        Some(IpcMessage::LockBroadcast { .. })
    ));
    assert!(channel.hear().await.is_none());
}

#[tokio::test]
async fn a_removed_browser_is_cut_off_at_once() {
    let setup = Setup::new().await;
    let mut extension = Extension::new();
    let mut channel = extension.pair(&setup).await;
    let id = setup.bridge.state().browsers[0].id.clone();
    setup.bridge.remove(&id).unwrap();
    assert!(channel.hear().await.is_none());
    assert!(extension.connect(&setup).await.is_none());
    assert!(setup.bridge.state().browsers.is_empty());
}

#[tokio::test]
async fn a_login_opens_in_the_browser_used_last() {
    let setup = Setup::new().await;
    assert_eq!(setup.bridge.open_and_fill("item", "example.com"), None);
    let mut first = Extension::new().pair(&setup).await;
    let mut second = Extension::new().pair(&setup).await;
    let name = setup.bridge.open_and_fill("item", "example.com");
    assert_eq!(name.as_deref(), Some("Firefox 2"));
    let Some(IpcMessage::FillOpen { item_id, uri, .. }) = second.hear().await else {
        panic!("no message");
    };
    assert_eq!((item_id.as_str(), uri.as_str()), ("item", "example.com"));
    // Asking counts as use.
    first.ask("1").await;
    setup.until(|it| it.asking.is_some()).await;
    let name = setup.bridge.open_and_fill("item", "example.com");
    assert_eq!(name.as_deref(), Some("Firefox"));
}

#[tokio::test]
async fn starting_the_app_again_shows_the_one_that_runs() {
    let setup = Setup::new().await;
    let mut stream = connect(&setup.endpoint()).await.unwrap();
    let hello = serde_json::to_vec(&Hello::Show(Show::Launcher)).unwrap();
    write_message(&mut stream, &hello).await.unwrap();
    assert!(read_message(&mut stream).await.unwrap().is_none());
    assert_eq!(setup.app.shown.load(Ordering::SeqCst), 1);
}
