//! What all connections share: the paired browsers, the pairing that is going on, and the browser
//! that waits for the user.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use oriel_endpoint::{EndpointError, Hello, Listener, Show, Stream, read_message};
use oriel_ipc_proto::{BridgeIdentity, IpcMessage};
use tokio::sync::{Notify, mpsc};
use uuid::Uuid;

use crate::connection;
use crate::pairings::{Browser, Pairings};
use crate::{BridgeError, manifests};

/// How long the user has to start the pairing in the browser, and then to compare the words.
const PAIRING: Duration = Duration::from_secs(2 * 60);
/// The extension gives up after two minutes.
const ANSWER: Duration = Duration::from_secs(115);
const REQUESTS: usize = 3;
const REQUESTS_IN: Duration = Duration::from_secs(60);
/// How long a browser has for opening the page of a login.
const OPEN_FOR: i64 = 60;
const LAST_WORDS: Duration = Duration::from_millis(500);

/// The rest of the app, as the browsers need it.
pub trait Desk: Send + Sync + 'static {
    /// The open vault, sealed to the key of a request, and the ID of its account. `None` while it
    /// is locked.
    fn seal(&self, response_key: &[u8]) -> Option<(String, Vec<u8>)>;
    /// A browser was locked, and this app with it.
    fn lock(&self);
    /// The state is another one.
    fn changed(&self);
    /// A browser wants to be unlocked, and the user has to say whether it may.
    fn asked(&self);
    /// The user has started the app a second time.
    fn show(&self, what: Show);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingProblem {
    /// Nobody did anything for two minutes.
    Expired,
    /// The connection broke, or somebody else tried to use it.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    /// For the user to start it in the browser.
    Waiting,
    /// The user has to compare these with the ones in the browser.
    Comparing {
        words: [&'static str; 5],
        browser: String,
        /// Here. The other yes is still missing.
        is_confirmed: bool,
    },
    Ended(PairingProblem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    pub id: String,
    pub browser: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BridgeState {
    /// Why no browser can connect.
    pub problem: Option<EndpointError>,
    /// The one used last comes first.
    pub browsers: Vec<Browser>,
    pub pairing: Option<Pairing>,
    /// The browser that wants to be unlocked.
    pub asking: Option<Asking>,
}

/// What a connection is told to do.
pub(crate) enum Order {
    Send(IpcMessage),
    /// The user says that the words are the same.
    Confirm,
    Close,
}

struct Connection {
    browser: Option<String>,
    orders: mpsc::UnboundedSender<Order>,
    active_at: Instant,
}

struct Question {
    id: String,
    connection: u64,
    browser: String,
    request_id: String,
    response_key: Vec<u8>,
}

#[derive(Default)]
enum Step {
    #[default]
    None,
    Waiting,
    /// A connection shakes hands. Only one may, because every try is a guess at the words.
    Taken(u64),
    Comparing {
        connection: u64,
        words: [&'static str; 5],
        browser: String,
        is_confirmed: bool,
    },
    Ended(PairingProblem),
}

struct State {
    problem: Option<EndpointError>,
    pairings: Pairings,
    connections: HashMap<u64, Connection>,
    last_connection: u64,
    step: Step,
    /// Goes up with every pairing, so that the end of an older one is not taken for this one's.
    round: u64,
    question: Option<Question>,
    /// When each browser has asked.
    asked: HashMap<String, VecDeque<Instant>>,
}

pub(crate) struct Hub {
    state: Mutex<State>,
    desk: Arc<dyn Desk>,
    /// The step of the pairing has changed, or a connection has ended.
    moved: Notify,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |it| i64::try_from(it.as_secs()).unwrap_or(i64::MAX))
}

/// Whether a connection may go on after its handshake, and as whom.
pub(crate) enum Admission {
    Browser(String),
    /// The user has to compare the words.
    Pairing,
}

impl Hub {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn moved(&self) {
        self.moved.notify_waiters();
        self.desk.changed();
    }

    /// `None` while another connection has the one try of the pairing.
    fn turn(&self, connection: u64) -> Option<Option<(BridgeIdentity, bool)>> {
        let mut state = self.state();
        let has_try = match state.step {
            Step::Taken(_) => return None,
            Step::Waiting => true,
            _ => false,
        };
        if !has_try && state.pairings.all().is_empty() {
            return Some(None);
        }
        let identity = state.pairings.identity().ok();
        if has_try && identity.is_some() {
            state.step = Step::Taken(connection);
        }
        Some(identity.map(|it| (it, has_try)))
    }

    /// Before the first message of a handshake is answered. `None` if nobody could be on the other
    /// side who matters. Whether this connection is the one try of the pairing comes with the keys.
    pub async fn begin(&self, connection: u64) -> Option<(BridgeIdentity, bool)> {
        let wait = async {
            loop {
                let moved = self.moved.notified();
                tokio::pin!(moved);
                moved.as_mut().enable();
                if let Some(turn) = self.turn(connection) {
                    return turn;
                }
                // Paired browsers connect whenever they like. They have to wait, because nobody
                // knows who it is before the end of a handshake.
                moved.await;
            }
        };
        tokio::time::timeout(connection::HANDSHAKE, wait)
            .await
            .ok()?
    }

    /// After a handshake that has proved these keys.
    pub fn admit(
        self: &Arc<Self>,
        connection: u64,
        peer: &[u8],
        words: [&'static str; 5],
        name: &str,
    ) -> Option<Admission> {
        let mut state = self.state();
        let has_try = matches!(state.step, Step::Taken(it) if it == connection);
        let known = state.pairings.whose(peer).map(|it| it.id.clone());
        let admission = match known {
            Some(id) => {
                if has_try {
                    state.step = Step::Waiting;
                }
                Some(Admission::Browser(id))
            }
            None if has_try => {
                state.step = Step::Comparing {
                    connection,
                    words,
                    browser: name.to_owned(),
                    is_confirmed: false,
                };
                state.round += 1;
                self.expire(state.round);
                Some(Admission::Pairing)
            }
            None => None,
        };
        drop(state);
        self.moved();
        admission
    }

    /// Both users have said yes.
    pub fn pair(&self, connection: u64, peer: &[u8]) -> Option<String> {
        let mut state = self.state();
        let Step::Comparing {
            connection: owner,
            browser,
            is_confirmed: true,
            ..
        } = &state.step
        else {
            return None;
        };
        if *owner != connection {
            return None;
        }
        let name = browser.clone();
        let added = state.pairings.add(&name, peer, now());
        state.step = match added {
            Ok(_) => Step::None,
            Err(_) => Step::Ended(PairingProblem::Failed),
        };
        added.ok()
    }

    /// Both sides have said hello.
    pub fn opened(&self, connection: u64, browser: &str) {
        let mut state = self.state();
        if let Some(it) = state.connections.get_mut(&connection) {
            it.browser = Some(browser.to_owned());
            it.active_at = Instant::now();
        }
        let _ = state.pairings.used(browser, now());
        drop(state);
        self.moved();
    }

    fn ended(&self, connection: u64) {
        let mut state = self.state();
        state.connections.remove(&connection);
        let is_pairing = match &state.step {
            Step::Taken(it) | Step::Comparing { connection: it, .. } => *it == connection,
            _ => false,
        };
        if is_pairing {
            state.step = Step::Ended(PairingProblem::Failed);
        }
        state.question.take_if(|it| it.connection == connection);
        drop(state);
        self.moved();
    }

    /// Whatever step this pairing is in then, it has taken too long.
    fn expire(self: &Arc<Self>, round: u64) {
        let hub = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(PAIRING).await;
            let mut state = hub.state();
            if state.round != round {
                return;
            }
            let connection = match &state.step {
                Step::Waiting => None,
                Step::Taken(it) | Step::Comparing { connection: it, .. } => Some(*it),
                Step::None | Step::Ended(_) => return,
            };
            state.step = Step::Ended(PairingProblem::Expired);
            state.close(connection);
            drop(state);
            hub.moved();
        });
    }

    /// Answers at once, or asks the user first.
    pub fn unlock(self: &Arc<Self>, connection: u64, request_id: String, response_key: Vec<u8>) {
        let mut state = self.state();
        let Some(browser) = state.active(connection) else {
            return;
        };
        let paired = state.pairings.find(&browser);
        let paired = paired.map(|it| (it.name.clone(), it.is_trusted));
        let Some((name, is_trusted)) = paired else {
            return;
        };
        let is_too_much = state.is_too_much(&browser);
        if is_too_much || state.question.is_some() {
            return state.refuse(connection, request_id);
        }
        if is_trusted && let Some(session) = self.desk.seal(&response_key) {
            return state.open(connection, request_id, session);
        }
        let id = Uuid::new_v4().to_string();
        state.question = Some(Question {
            id: id.clone(),
            connection,
            browser: name,
            request_id,
            response_key,
        });
        drop(state);
        self.desk.asked();
        self.moved();
        let hub = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ANSWER).await;
            let _ = hub.answer(&id, false);
        });
    }

    fn answer(&self, id: &str, is_allowed: bool) -> Result<String, BridgeError> {
        let mut state = self.state();
        let question = state.question.as_ref().filter(|it| it.id == id);
        let question = question.ok_or(BridgeError::NotFound)?;
        let session = is_allowed.then(|| self.desk.seal(&question.response_key));
        // Still locked, so the user can try again.
        if session.as_ref().is_some_and(Option::is_none) {
            return Err(BridgeError::NotFound);
        }
        let question = state.question.take().ok_or(BridgeError::NotFound)?;
        let browser = state.active(question.connection).unwrap_or_default();
        match session.flatten() {
            Some(session) => state.open(question.connection, question.request_id, session),
            None => state.refuse(question.connection, question.request_id),
        }
        drop(state);
        self.moved();
        Ok(browser)
    }

    /// A browser says that it has locked.
    pub fn locked_by(&self, connection: u64) {
        self.state().active(connection);
        self.desk.lock();
    }
}

impl State {
    fn send(&self, connection: u64, message: IpcMessage) {
        if let Some(it) = self.connections.get(&connection) {
            let _ = it.orders.send(Order::Send(message));
        }
    }

    fn close(&self, connection: Option<u64>) {
        let connection = connection.and_then(|it| self.connections.get(&it));
        if let Some(it) = connection {
            let _ = it.orders.send(Order::Close);
        }
    }

    /// The browser of a connection, which has just done something for its user.
    fn active(&mut self, connection: u64) -> Option<String> {
        let it = self.connections.get_mut(&connection)?;
        it.active_at = Instant::now();
        it.browser.clone()
    }

    fn is_too_much(&mut self, browser: &str) -> bool {
        let times = self.asked.entry(browser.to_owned()).or_default();
        while times.front().is_some_and(|it| it.elapsed() >= REQUESTS_IN) {
            times.pop_front();
        }
        if times.len() >= REQUESTS {
            return true;
        }
        times.push_back(Instant::now());
        false
    }

    fn refuse(&self, connection: u64, request_id: String) {
        let answer = IpcMessage::UnlockResponse {
            request_id,
            account_id: None,
            sealed_session_blob: None,
        };
        self.send(connection, answer);
    }

    fn open(&self, connection: u64, request_id: String, (account, sealed): (String, Vec<u8>)) {
        let answer = IpcMessage::UnlockResponse {
            request_id,
            account_id: Some(account),
            sealed_session_blob: Some(sealed),
        };
        self.send(connection, answer);
    }

    /// The browsers that are connected, by their last use.
    fn connected(&self) -> Vec<(u64, &str)> {
        let mut all: Vec<_> = self
            .connections
            .iter()
            .filter_map(|(id, it)| Some((*id, it.browser.as_deref()?, it.active_at)))
            .collect();
        all.sort_by_key(|it| std::cmp::Reverse(it.2));
        all.into_iter().map(|it| (it.0, it.1)).collect()
    }
}

/// Runs for as long as the app. Cheap to clone.
#[derive(Clone)]
pub struct Bridge(Arc<Hub>);

impl Bridge {
    /// `folder` is where the browsers are kept, and `endpoint` where they connect. Has to be called
    /// within a runtime.
    pub fn start(folder: &Path, endpoint: PathBuf, desk: Arc<dyn Desk>) -> Self {
        let hub = Arc::new(Hub {
            state: Mutex::new(State {
                problem: None,
                pairings: Pairings::open(folder.join("browsers.json")),
                connections: HashMap::new(),
                last_connection: 0,
                step: Step::None,
                round: 0,
                question: None,
                asked: HashMap::new(),
            }),
            desk,
            moved: Notify::new(),
        });
        // The app may have moved since the browsers were told where the relay is.
        if !hub.state().pairings.all().is_empty() {
            tokio::task::spawn_blocking(manifests::repair);
        }
        let it = Self(hub);
        tokio::spawn(it.clone().listen(endpoint));
        it
    }

    async fn listen(self, endpoint: PathBuf) {
        let hub = self.0;
        let mut listener = match Listener::bind(&endpoint).await {
            Ok(listener) => listener,
            Err(problem) => {
                hub.state().problem = Some(problem);
                return hub.moved();
            }
        };
        loop {
            match listener.accept().await {
                Ok(stream) => {
                    tokio::spawn(serve(hub.clone(), stream));
                }
                // Such as too many open files.
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    }

    #[must_use]
    pub fn state(&self) -> BridgeState {
        let state = self.0.state();
        let connected: Vec<_> = state.connected().into_iter().map(|it| it.1).collect();
        let browsers = state.pairings.all().iter().map(|it| Browser {
            id: it.id.clone(),
            name: it.name.clone(),
            is_connected: connected.contains(&it.id.as_str()),
            used_at: it.used_at,
            is_trusted: it.is_trusted,
        });
        let mut browsers: Vec<_> = browsers.collect();
        browsers.sort_by_key(|it| {
            let place = connected.iter().position(|id| *id == it.id);
            (place.unwrap_or(usize::MAX), std::cmp::Reverse(it.used_at))
        });
        BridgeState {
            problem: state.problem,
            browsers,
            pairing: match &state.step {
                Step::None => None,
                Step::Waiting | Step::Taken(_) => Some(Pairing::Waiting),
                Step::Comparing {
                    words,
                    browser,
                    is_confirmed,
                    ..
                } => Some(Pairing::Comparing {
                    words: *words,
                    browser: browser.clone(),
                    is_confirmed: *is_confirmed,
                }),
                Step::Ended(problem) => Some(Pairing::Ended(*problem)),
            },
            asking: state.question.as_ref().map(|it| Asking {
                id: it.id.clone(),
                browser: it.browser.clone(),
            }),
        }
    }

    /// Accepts one new browser. Only the user may cause this.
    pub fn start_pairing(&self) {
        let mut state = self.0.state();
        let connection = match &state.step {
            Step::Taken(it) | Step::Comparing { connection: it, .. } => Some(*it),
            _ => None,
        };
        state.close(connection);
        state.step = Step::Waiting;
        state.round += 1;
        self.0.expire(state.round);
        drop(state);
        self.0.moved();
    }

    /// The user says that both applications show the same words.
    pub fn confirm_pairing(&self) {
        let mut state = self.0.state();
        let connection = match &mut state.step {
            Step::Comparing {
                connection,
                is_confirmed,
                ..
            } if !*is_confirmed => {
                *is_confirmed = true;
                *connection
            }
            _ => return,
        };
        if let Some(it) = state.connections.get(&connection) {
            let _ = it.orders.send(Order::Confirm);
        }
        drop(state);
        self.0.moved();
    }

    /// Also forgets how the last pairing has ended.
    pub fn cancel_pairing(&self) {
        let mut state = self.0.state();
        let connection = match &state.step {
            Step::Taken(it) | Step::Comparing { connection: it, .. } => Some(*it),
            _ => None,
        };
        state.step = Step::None;
        state.close(connection);
        drop(state);
        self.0.moved();
    }

    /// Takes effect at once, also for a browser that is connected.
    pub fn remove(&self, browser: &str) -> Result<(), BridgeError> {
        let mut state = self.0.state();
        state.pairings.remove(browser)?;
        let theirs: Vec<_> = state
            .connections
            .iter()
            .filter(|it| it.1.browser.as_deref() == Some(browser))
            .map(|it| *it.0)
            .collect();
        state.question.take_if(|it| theirs.contains(&it.connection));
        for id in theirs {
            state.close(Some(id));
            if let Some(it) = state.connections.get_mut(&id) {
                it.browser = None;
            }
        }
        drop(state);
        self.0.moved();
        Ok(())
    }

    /// Whether this browser opens without a question while the vault is open here.
    pub fn trust(&self, browser: &str, is_trusted: bool) -> Result<(), BridgeError> {
        let done = self.0.state().pairings.trust(browser, is_trusted);
        self.0.moved();
        done
    }

    /// The user has decided about [`BridgeState::asking`]. Whoever calls this with `is_allowed` has
    /// made sure that it was the user. Returns the ID of the browser.
    pub fn answer(&self, asking: &str, is_allowed: bool) -> Result<String, BridgeError> {
        self.0.answer(asking, is_allowed)
    }

    /// Tells every browser that the vault was locked here.
    pub fn locked(&self, reason: &str) {
        let state = self.0.state();
        for (id, _) in state.connected() {
            state.send(
                id,
                IpcMessage::LockBroadcast {
                    reason: reason.to_owned(),
                },
            );
        }
    }

    /// Lets the browser used last open this address and fill the login. It checks both itself.
    /// Returns the name of the browser, or `None` if none is connected.
    #[must_use]
    pub fn open_and_fill(&self, item_id: &str, uri: &str) -> Option<String> {
        let mut state = self.0.state();
        let (connection, browser) = state
            .connected()
            .first()
            .map(|it| (it.0, it.1.to_owned()))?;
        let name = state.pairings.find(&browser)?.name.clone();
        state.active(connection);
        let request = IpcMessage::FillOpen {
            request_id: Uuid::new_v4().to_string(),
            item_id: item_id.to_owned(),
            uri: uri.to_owned(),
            expires_at: u64::try_from(now() + OPEN_FOR).unwrap_or_default(),
        };
        state.send(connection, request);
        Some(name)
    }

    /// Closes all connections, after what was said last has arrived.
    pub async fn stop(&self) {
        {
            let state = self.0.state();
            for id in state.connections.keys() {
                state.close(Some(*id));
            }
        }
        let empty = async {
            loop {
                let moved = self.0.moved.notified();
                tokio::pin!(moved);
                moved.as_mut().enable();
                if self.0.state().connections.is_empty() {
                    return;
                }
                moved.await;
            }
        };
        let _ = tokio::time::timeout(LAST_WORDS, empty).await;
    }
}

/// One connection from its first to its last message.
async fn serve(hub: Arc<Hub>, mut stream: Stream) {
    let hello = tokio::time::timeout(connection::HANDSHAKE, read_message(&mut stream)).await;
    let Ok(Ok(Some(hello))) = hello else { return };
    let name = match serde_json::from_slice(&hello) {
        Ok(Hello::Show(what)) => return hub.desk.show(what),
        Ok(Hello::Browser { name }) => name,
        Err(_) => return,
    };
    // Shown to people, so it has to be a name.
    let name: String = name
        .chars()
        .filter(|it| !it.is_control())
        .take(40)
        .collect();
    let (orders, inbox) = mpsc::unbounded_channel();
    let id = {
        let mut state = hub.state();
        state.last_connection += 1;
        let id = state.last_connection;
        let connection = Connection {
            browser: None,
            orders,
            active_at: Instant::now(),
        };
        state.connections.insert(id, connection);
        id
    };
    connection::run(&hub, id, &name, stream, inbox).await;
    hub.ended(id);
}
