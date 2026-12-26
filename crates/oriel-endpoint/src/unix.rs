use std::fs::{self, DirBuilder, Metadata, Permissions};
use std::io::{Error, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::process::geteuid;
use tokio::net::{UnixListener, UnixStream};

use crate::EndpointError;

pub type Stream = UnixStream;

pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
}

impl From<Error> for EndpointError {
    fn from(_: Error) -> Self {
        Self::System
    }
}

fn is_private(it: &Metadata) -> bool {
    it.uid() == geteuid().as_raw() && it.mode() & 0o077 == 0
}

fn is_ours(stream: &UnixStream) -> bool {
    stream
        .peer_cred()
        .is_ok_and(|it| it.uid() == geteuid().as_raw())
}

/// Creates the folder, or checks the one that is there. Links are not followed.
fn check_folder(folder: &Path) -> Result<(), EndpointError> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(folder) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error.into()),
        _ => {}
    }
    let it = fs::symlink_metadata(folder)?;
    if it.is_dir() && is_private(&it) {
        Ok(())
    } else {
        Err(EndpointError::Unsafe)
    }
}

impl Listener {
    pub async fn bind(folder: &Path) -> Result<Self, EndpointError> {
        check_folder(folder)?;
        let path = folder.join("bridge.sock");
        match fs::symlink_metadata(&path) {
            Ok(it) if !it.file_type().is_socket() || !is_private(&it) => {
                return Err(EndpointError::Unsafe);
            }
            // Either somebody answers, or it is left from an app that has crashed.
            Ok(_) if UnixStream::connect(&path).await.is_ok() => return Err(EndpointError::InUse),
            Ok(_) => fs::remove_file(&path)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        Ok(Self { listener, path })
    }

    /// The next connection of this user. Others cannot reach the folder, and are turned away here
    /// too.
    pub async fn accept(&mut self) -> std::io::Result<Stream> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            if is_ours(&stream) {
                return Ok(stream);
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub async fn connect(folder: &Path) -> std::io::Result<Stream> {
    let stream = UnixStream::connect(folder.join("bridge.sock")).await?;
    if is_ours(&stream) {
        Ok(stream)
    } else {
        Err(ErrorKind::PermissionDenied.into())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[tokio::test]
    async fn endpoint_is_private_and_used_once() {
        let base = tempfile::tempdir().unwrap();
        let folder = base.path().join("oriel");
        let mut listener = Listener::bind(&folder).await.unwrap();
        assert_eq!(
            fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let socket = folder.join("bridge.sock");
        assert_eq!(
            fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let (client, server) = tokio::join!(connect(&folder), listener.accept());
        client.unwrap();
        server.unwrap();
        assert_eq!(
            Listener::bind(&folder).await.err(),
            Some(EndpointError::InUse)
        );
        drop(listener);
        assert!(!socket.exists());
    }

    #[tokio::test]
    async fn endpoint_left_by_a_crash_is_replaced() {
        let base = tempfile::tempdir().unwrap();
        let folder = base.path().join("oriel");
        drop(Listener::bind(&folder).await.unwrap());
        let socket = folder.join("bridge.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        fs::set_permissions(&socket, Permissions::from_mode(0o600)).unwrap();
        assert!(Listener::bind(&folder).await.is_ok());
    }

    #[tokio::test]
    async fn endpoint_made_by_somebody_else_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let refused = async |folder: &Path| Listener::bind(folder).await.err();

        let open = base.path().join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, Permissions::from_mode(0o755)).unwrap();
        assert_eq!(refused(&open).await, Some(EndpointError::Unsafe));

        let own = base.path().join("own");
        DirBuilder::new().mode(0o700).create(&own).unwrap();
        let link = base.path().join("link");
        symlink(&own, &link).unwrap();
        assert_eq!(refused(&link).await, Some(EndpointError::Unsafe));

        fs::write(own.join("bridge.sock"), "").unwrap();
        assert_eq!(refused(&own).await, Some(EndpointError::Unsafe));
        assert!(own.join("bridge.sock").exists());
    }
}
