use std::io::{Error, ErrorKind, Result};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The largest message in either direction. The content of one is at most 1 MiB, in base64.
pub const MAX_MESSAGE: usize = 1_500_000;

/// Reads one message as browsers pack them: its length in the order of the processor, then JSON.
/// `None` once the other side has closed.
pub async fn read_message(from: &mut (impl AsyncRead + Unpin)) -> Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    match from.read_exact(&mut length).await {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        read => read?,
    };
    let length = usize::try_from(u32::from_ne_bytes(length)).unwrap_or(usize::MAX);
    if length > MAX_MESSAGE {
        return Err(Error::from(ErrorKind::InvalidData));
    }
    let mut message = vec![0; length];
    from.read_exact(&mut message).await?;
    Ok(Some(message))
}

pub async fn write_message(to: &mut (impl AsyncWrite + Unpin), message: &[u8]) -> Result<()> {
    let length = u32::try_from(message.len()).ok();
    let length = length.filter(|_| message.len() <= MAX_MESSAGE);
    let length = length.ok_or(Error::from(ErrorKind::InvalidData))?;
    // In one piece, because a pipe of Windows would otherwise carry two.
    let mut all = Vec::with_capacity(message.len() + 4);
    all.extend(length.to_ne_bytes());
    all.extend(message);
    to.write_all(&all).await?;
    to.flush().await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn messages_arrive_whole_and_not_too_large() {
        let mut wire = Vec::new();
        write_message(&mut wire, b"{}").await.unwrap();
        write_message(&mut wire, b"[1]").await.unwrap();
        let mut from = wire.as_slice();
        assert_eq!(read_message(&mut from).await.unwrap().unwrap(), b"{}");
        assert_eq!(read_message(&mut from).await.unwrap().unwrap(), b"[1]");
        assert!(read_message(&mut from).await.unwrap().is_none());

        assert!(
            write_message(&mut wire, &vec![0; MAX_MESSAGE + 1])
                .await
                .is_err()
        );
        let mut huge = u32::MAX.to_ne_bytes().as_slice().to_vec();
        huge.push(0);
        assert!(read_message(&mut huge.as_slice()).await.is_err());
        // Ends in the middle.
        assert!(read_message(&mut [9, 0, 0, 0, 1].as_slice()).await.is_err());
    }
}
