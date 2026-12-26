//! One connection. Any message that is not exactly the next one ends it.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oriel_endpoint::{Stream, read_message, write_message};
use oriel_ipc_proto::{
    IpcEnvelope, IpcMessage, NoiseTransport, decode_envelope, encode_envelope, responder_finish,
    responder_step,
};
use serde::{Deserialize, Serialize};
use tokio::io::{ReadHalf, WriteHalf};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::time::timeout;

use crate::hub::{Admission, Hub, Order};

pub const HANDSHAKE: Duration = Duration::from_secs(10);

/// What the relay carries. It can read this much and nothing else.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    v: u8,
    data: String,
}

struct Reader(ReadHalf<Stream>);
impl Reader {
    async fn next(&mut self) -> Option<Vec<u8>> {
        let message = read_message(&mut self.0).await.ok()??;
        let frame: Frame = serde_json::from_slice(&message).ok()?;
        (frame.v == 1).then(|| STANDARD.decode(frame.data).ok())?
    }
}

struct Writer(WriteHalf<Stream>);
impl Writer {
    async fn send(&mut self, content: &[u8]) -> Option<()> {
        let data = STANDARD.encode(content);
        let frame = serde_json::to_vec(&Frame { v: 1, data }).ok()?;
        // Somebody who never reads must not keep the connection open for ever.
        let sent = timeout(HANDSHAKE, write_message(&mut self.0, &frame));
        sent.await.ok()?.ok()
    }
}

/// The encrypted channel after a handshake.
struct Channel {
    transport: NoiseTransport,
    /// Read on their own, because giving up in the middle of one would lose its beginning.
    frames: mpsc::Receiver<Vec<u8>>,
    writer: Writer,
}
impl Channel {
    async fn send(&mut self, message: IpcMessage) -> Option<()> {
        let plain = encode_envelope(&IpcEnvelope::v1(message)).ok()?;
        let sealed = self.transport.seal(&plain).ok()?;
        self.writer.send(&sealed).await
    }

    async fn hello(&mut self) -> Option<()> {
        self.send(IpcMessage::BridgeHello {
            client_name: "oriel-desktop".to_owned(),
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
        })
        .await
    }

    fn read(&mut self, frame: &[u8]) -> Option<IpcMessage> {
        let plain = self.transport.open(frame).ok()?;
        decode_envelope(&plain).ok().map(|it| it.message)
    }
}

/// Until either side ends it.
pub async fn run(
    hub: &Arc<Hub>,
    id: u64,
    name: &str,
    stream: Stream,
    mut orders: UnboundedReceiver<Order>,
) {
    let (from, to) = tokio::io::split(stream);
    let (mut reader, mut writer) = (Reader(from), Writer(to));
    let handshake = shake_hands(hub, id, name, &mut reader, &mut writer);
    let done = tokio::select! {
        done = handshake => done,
        // There is nothing else to be told yet.
        _ = orders.recv() => None,
    };
    let Some((transport, admission)) = done else {
        return;
    };
    let (sender, frames) = mpsc::channel(4);
    let reading = tokio::spawn(async move {
        while let Some(frame) = reader.next().await {
            if sender.send(frame).await.is_err() {
                return;
            }
        }
    });
    let mut channel = Channel {
        transport,
        frames,
        writer,
    };
    talk(hub, id, admission, &mut channel, &mut orders).await;
    reading.abort();
}

async fn shake_hands(
    hub: &Arc<Hub>,
    id: u64,
    name: &str,
    reader: &mut Reader,
    writer: &mut Writer,
) -> Option<(NoiseTransport, Admission)> {
    let first = timeout(HANDSHAKE, reader.next()).await.ok()??;
    let (identity, has_try) = hub.begin(id).await?;
    let (state, second) = responder_step(&identity, &first).ok()?;
    writer.send(&second).await?;
    let third = timeout(HANDSHAKE, reader.next()).await.ok()??;
    // Whose keys these are is checked right after.
    let transport = responder_finish(state, &identity, &third, None).ok()?;
    let peer = transport.peer_id().to_bytes().ok()?;
    let admission = hub.admit(id, &peer, transport.fingerprint(), name)?;
    debug_assert!(has_try || matches!(admission, Admission::Browser(_)));
    Some((transport, admission))
}

async fn talk(
    hub: &Arc<Hub>,
    id: u64,
    admission: Admission,
    channel: &mut Channel,
    orders: &mut UnboundedReceiver<Order>,
) -> Option<()> {
    let browser = match admission {
        Admission::Browser(browser) => {
            channel.hello().await?;
            let first = timeout(HANDSHAKE, channel.frames.recv()).await.ok()??;
            is_hello(&channel.read(&first)?).then_some(browser)?
        }
        Admission::Pairing => compare(hub, id, channel, orders).await?,
    };
    hub.opened(id, &browser);
    loop {
        tokio::select! {
            // What was asked for before the end is still sent.
            biased;
            order = orders.recv() => match order? {
                Order::Send(message) => channel.send(message).await?,
                Order::Confirm => {}
                Order::Close => return None,
            },
            frame = channel.frames.recv() => match channel.read(&frame?)? {
                IpcMessage::UnlockRequest { request_id, response_key, .. } => {
                    hub.unlock(id, request_id, response_key);
                }
                IpcMessage::LockBroadcast { .. } => hub.locked_by(id),
                // Agents cannot ask this app for anything yet, so nobody waits for it.
                IpcMessage::AgentFillResult(_) => {}
                _ => return None,
            },
        }
    }
}

fn is_hello(message: &IpcMessage) -> bool {
    matches!(message, IpcMessage::BridgeHello { .. })
}

/// Waits until both users have said that the words are the same. Returns the new browser. The hub
/// closes the connection when it takes too long.
async fn compare(
    hub: &Arc<Hub>,
    id: u64,
    channel: &mut Channel,
    orders: &mut UnboundedReceiver<Order>,
) -> Option<String> {
    let (mut is_confirmed, mut has_hello) = (false, false);
    while !(is_confirmed && has_hello) {
        tokio::select! {
            biased;
            order = orders.recv() => match order? {
                Order::Confirm if !is_confirmed => {
                    is_confirmed = true;
                    channel.hello().await?;
                }
                _ => return None,
            },
            frame = channel.frames.recv() => {
                if has_hello || !is_hello(&channel.read(&frame?)?) {
                    return None;
                }
                has_hello = true;
            }
        }
    }
    let peer = channel.transport.peer_id().to_bytes().ok()?;
    hub.pair(id, &peer)
}
