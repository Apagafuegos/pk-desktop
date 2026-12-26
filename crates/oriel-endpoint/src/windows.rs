use std::ffi::OsString;
use std::io::{Error, ErrorKind};
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};

use crate::EndpointError;

/// `ERROR_PIPE_BUSY`: the app has not made the next instance yet.
const BUSY: i32 = 231;

pub enum Stream {
    App(NamedPipeServer),
    Relay(NamedPipeClient),
}

macro_rules! either {
    ($self:ident, $it:ident => $run:expr) => {
        match $self.get_mut() {
            Stream::App($it) => $run,
            Stream::Relay($it) => $run,
        }
    };
}
impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        to: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        either!(self, it => Pin::new(it).poll_read(cx, to))
    }
}
impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        from: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        either!(self, it => Pin::new(it).poll_write(cx, from))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        either!(self, it => Pin::new(it).poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        either!(self, it => Pin::new(it).poll_shutdown(cx))
    }
}

pub struct Listener {
    name: OsString,
    next: NamedPipeServer,
}

/// Pipes have no folders, but every folder has a pipe of its own.
fn name_of(folder: &Path) -> OsString {
    let name: String = folder
        .to_string_lossy()
        .chars()
        .map(|it| if it.is_alphanumeric() { it } else { '-' })
        .collect();
    let mut all = OsString::from(r"\\.\pipe\com.oriel.desktop.");
    all.push(name.chars().rev().take(200).collect::<String>());
    all
}

impl Listener {
    /// Without a descriptor of our own, only this user, administrators and the system may write to
    /// the pipe. Whoever cannot write cannot shake hands either.
    pub async fn bind(folder: &Path) -> Result<Self, EndpointError> {
        let name = name_of(folder);
        let first = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&name);
        match first {
            Ok(next) => Ok(Self { name, next }),
            // Somebody has the name. If they let us in, it is an Oriel of this user.
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                Err(match connect(folder).await {
                    Ok(_) => EndpointError::InUse,
                    Err(_) => EndpointError::Unsafe,
                })
            }
            Err(_) => Err(EndpointError::System),
        }
    }

    pub async fn accept(&mut self) -> std::io::Result<Stream> {
        self.next.connect().await?;
        let next = ServerOptions::new()
            .reject_remote_clients(true)
            .create(&self.name)?;
        Ok(Stream::App(std::mem::replace(&mut self.next, next)))
    }
}

pub async fn connect(folder: &Path) -> std::io::Result<Stream> {
    let name = name_of(folder);
    for _ in 0..20 {
        match ClientOptions::new().open(&name) {
            Err(error) if error.raw_os_error() == Some(BUSY) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            opened => return opened.map(Stream::Relay),
        }
    }
    Err(Error::from(ErrorKind::TimedOut))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{read_message, write_message};

    #[tokio::test]
    async fn endpoint_is_used_once_and_carries_both_ways() {
        let base = tempfile::tempdir().unwrap();
        let mut listener = Listener::bind(base.path()).await.unwrap();
        let (client, server) = tokio::join!(connect(base.path()), listener.accept());
        let (mut client, mut server) = (client.unwrap(), server.unwrap());
        write_message(&mut client, b"{}").await.unwrap();
        assert_eq!(read_message(&mut server).await.unwrap().unwrap(), b"{}");
        write_message(&mut server, b"[]").await.unwrap();
        assert_eq!(read_message(&mut client).await.unwrap().unwrap(), b"[]");
        assert!(matches!(
            Listener::bind(base.path()).await,
            Err(EndpointError::InUse)
        ));
    }
}
