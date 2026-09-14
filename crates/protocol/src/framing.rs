use crate::crypto::{self, CryptoError, TunnelKey};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
pub const MAX_FRAME_BYTES: u32 = 1024 * 1024;
pub const BODY_CHUNK_BYTES: usize = 16 * 1024;
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame of {0} bytes exceeds the MAX_FRAME_BYTES limit")]
    TooLarge(u32),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
) -> Result<(), FrameError> {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(len));
    }
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(bytes).await?;
    Ok(())
}
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>, FrameError> {
    read_frame_or_eof(reader)
        .await?
        .ok_or_else(|| FrameError::Io(std::io::ErrorKind::UnexpectedEof.into()))
}
pub async fn read_frame_or_eof<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut len_bytes = [0u8; 4];
    let mut read_so_far = 0;
    while read_so_far < len_bytes.len() {
        let n = reader.read(&mut len_bytes[read_so_far..]).await?;
        if n == 0 {
            if read_so_far == 0 {
                return Ok(None);
            }
            return Err(FrameError::Io(std::io::ErrorKind::UnexpectedEof.into()));
        }
        read_so_far += n;
    }
    let len = u32::from_be_bytes(len_bytes);
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(len));
    }
    let mut buf = vec![0u8; len as usize];
    reader.read_exact(&mut buf).await?;
    Ok(Some(buf))
}
pub async fn write_json_frame<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), FrameError> {
    write_frame(writer, &serde_json::to_vec(value)?).await
}
pub async fn read_json_frame<R: AsyncRead + Unpin, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<T, FrameError> {
    Ok(serde_json::from_slice(&read_frame(reader).await?)?)
}
pub async fn write_sealed_json_frame<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    key: &TunnelKey,
    value: &T,
) -> Result<(), FrameError> {
    let sealed = crypto::seal(key, &serde_json::to_vec(value)?);
    write_frame(writer, &sealed).await
}
pub async fn read_sealed_json_frame<R: AsyncRead + Unpin, T: DeserializeOwned>(
    reader: &mut R,
    key: &TunnelKey,
) -> Result<T, FrameError> {
    let plaintext = crypto::open(key, &read_frame(reader).await?)?;
    Ok(serde_json::from_slice(&plaintext)?)
}
pub async fn write_sealed_chunk<W: AsyncWrite + Unpin>(
    writer: &mut W,
    key: &TunnelKey,
    chunk: &[u8],
) -> Result<(), FrameError> {
    write_frame(writer, &crypto::seal(key, chunk)).await
}
pub async fn read_sealed_chunk<R: AsyncRead + Unpin>(
    reader: &mut R,
    key: &TunnelKey,
) -> Result<Vec<u8>, FrameError> {
    Ok(crypto::open(key, &read_frame(reader).await?)?)
}
pub async fn read_sealed_chunk_or_eof<R: AsyncRead + Unpin>(
    reader: &mut R,
    key: &TunnelKey,
) -> Result<Option<Vec<u8>>, FrameError> {
    match read_frame_or_eof(reader).await? {
        Some(sealed) => Ok(Some(crypto::open(key, &sealed)?)),
        None => Ok(None),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::derive_tunnel_key;
    use crate::message::HandshakeMessage;
    use std::io::Cursor;
    #[tokio::test]
    async fn frame_round_trips_empty_payload() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"").await.unwrap();
        let mut cursor = Cursor::new(buf);
        let read_back = read_frame(&mut cursor).await.unwrap();
        assert_eq!(read_back, Vec::<u8>::new());
    }
    #[tokio::test]
    async fn frame_round_trips_at_the_size_limit() {
        let payload = vec![0xABu8; MAX_FRAME_BYTES as usize];
        let mut buf = Vec::new();
        write_frame(&mut buf, &payload).await.unwrap();
        let mut cursor = Cursor::new(buf);
        let read_back = read_frame(&mut cursor).await.unwrap();
        assert_eq!(read_back, payload);
    }
    #[tokio::test]
    async fn write_frame_rejects_oversized_payload() {
        let payload = vec![0u8; MAX_FRAME_BYTES as usize + 1];
        let mut buf = Vec::new();
        let err = write_frame(&mut buf, &payload).await.unwrap_err();
        assert!(matches!(err, FrameError::TooLarge(_)));
    }
    #[tokio::test]
    async fn read_frame_rejects_an_oversized_length_prefix_without_buffering_it() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(MAX_FRAME_BYTES + 1).to_be_bytes());
        let mut cursor = Cursor::new(buf);
        let err = read_frame(&mut cursor).await.unwrap_err();
        assert!(matches!(err, FrameError::TooLarge(_)));
    }
    #[tokio::test]
    async fn json_frame_round_trips() {
        let handshake = HandshakeMessage {
            token: "tok_abc123".to_string(),
            replica_id: "r1".to_string(),
            replica_hostname: "host".to_string(),
            replica_platform: "linux".to_string(),
            replica_arch: "x64".to_string(),
        };
        let mut buf = Vec::new();
        write_json_frame(&mut buf, &handshake).await.unwrap();
        let mut cursor = Cursor::new(buf);
        let back: HandshakeMessage = read_json_frame(&mut cursor).await.unwrap();
        assert_eq!(handshake, back);
    }
    #[tokio::test]
    async fn sealed_json_frame_round_trips_and_rejects_wrong_key() {
        let key = derive_tunnel_key("tok_abc123");
        let wrong_key = derive_tunnel_key("tok_xyz789");
        let handshake = HandshakeMessage {
            token: "tok_abc123".to_string(),
            replica_id: "r1".to_string(),
            replica_hostname: "host".to_string(),
            replica_platform: "linux".to_string(),
            replica_arch: "x64".to_string(),
        };
        let mut buf = Vec::new();
        write_sealed_json_frame(&mut buf, &key, &handshake)
            .await
            .unwrap();
        let mut cursor = Cursor::new(buf.clone());
        let back: HandshakeMessage = read_sealed_json_frame(&mut cursor, &key).await.unwrap();
        assert_eq!(handshake, back);
        let mut cursor = Cursor::new(buf);
        let err = read_sealed_json_frame::<_, HandshakeMessage>(&mut cursor, &wrong_key)
            .await
            .unwrap_err();
        assert!(matches!(err, FrameError::Crypto(CryptoError::OpenFailed)));
    }
    #[tokio::test]
    async fn sealed_chunk_round_trips() {
        let key = derive_tunnel_key("tok_abc123");
        let chunk = vec![0x42u8; BODY_CHUNK_BYTES];
        let mut buf = Vec::new();
        write_sealed_chunk(&mut buf, &key, &chunk).await.unwrap();
        let mut cursor = Cursor::new(buf);
        let back = read_sealed_chunk(&mut cursor, &key).await.unwrap();
        assert_eq!(back, chunk);
    }
    #[tokio::test]
    async fn read_frame_or_eof_returns_none_at_a_clean_boundary() {
        let mut cursor = Cursor::new(Vec::<u8>::new());
        let result = read_frame_or_eof(&mut cursor).await.unwrap();
        assert!(result.is_none());
    }
    #[tokio::test]
    async fn read_frame_or_eof_errors_on_a_truncated_length_prefix() {
        let mut cursor = Cursor::new(vec![0u8, 0u8]);
        let err = read_frame_or_eof(&mut cursor).await.unwrap_err();
        assert!(matches!(err, FrameError::Io(_)));
    }
    #[tokio::test]
    async fn read_frame_or_eof_errors_on_a_truncated_payload() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"hello").await.unwrap();
        buf.truncate(buf.len() - 2);
        let mut cursor = Cursor::new(buf);
        let err = read_frame_or_eof(&mut cursor).await.unwrap_err();
        assert!(matches!(err, FrameError::Io(_)));
    }
    #[tokio::test]
    async fn read_frame_or_eof_reads_multiple_frames_then_eof() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"one").await.unwrap();
        write_frame(&mut buf, b"two").await.unwrap();
        let mut cursor = Cursor::new(buf);
        assert_eq!(
            read_frame_or_eof(&mut cursor).await.unwrap(),
            Some(b"one".to_vec())
        );
        assert_eq!(
            read_frame_or_eof(&mut cursor).await.unwrap(),
            Some(b"two".to_vec())
        );
        assert_eq!(read_frame_or_eof(&mut cursor).await.unwrap(), None);
    }
    #[tokio::test]
    async fn sealed_chunk_or_eof_reads_chunks_then_none() {
        let key = derive_tunnel_key("tok_abc123");
        let mut buf = Vec::new();
        write_sealed_chunk(&mut buf, &key, b"chunk-one")
            .await
            .unwrap();
        write_sealed_chunk(&mut buf, &key, b"chunk-two")
            .await
            .unwrap();
        let mut cursor = Cursor::new(buf);
        assert_eq!(
            read_sealed_chunk_or_eof(&mut cursor, &key).await.unwrap(),
            Some(b"chunk-one".to_vec())
        );
        assert_eq!(
            read_sealed_chunk_or_eof(&mut cursor, &key).await.unwrap(),
            Some(b"chunk-two".to_vec())
        );
        assert_eq!(
            read_sealed_chunk_or_eof(&mut cursor, &key).await.unwrap(),
            None
        );
    }
}
