use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::crypto::{self, CryptoError, TunnelKey};

/// Bounds a single frame's length - defends both sides against a peer
/// claiming an enormous frame and driving the reader to allocate unbounded
/// memory before any content has even arrived. Generous for a JSON header
/// frame or one sealed body chunk (see `BODY_CHUNK_BYTES`), far below what a
/// legitimate frame would ever need.
pub const MAX_FRAME_BYTES: u32 = 1024 * 1024;

/// Body bytes are sealed in fixed-size chunks rather than one AEAD
/// operation over an unbounded stream - GCM needs a bounded plaintext per
/// (key, nonce) pair, and chunking also bounds how much a receiver must
/// buffer to decrypt one unit. 16 KiB matches a typical TCP/TLS record
/// size, a reasonable balance between per-chunk overhead (12-byte nonce +
/// 16-byte tag + 4-byte length prefix = 32 bytes) and latency.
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

/// Writes `bytes` as one frame: a 4-byte big-endian length prefix followed
/// by the bytes themselves. The base primitive every helper below builds on.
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

/// Reads back one frame written by `write_frame`. Rejects an oversized
/// length prefix before allocating a buffer for it.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>, FrameError> {
    let mut len_bytes = [0u8; 4];
    reader.read_exact(&mut len_bytes).await?;
    let len = u32::from_be_bytes(len_bytes);
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(len));
    }
    let mut buf = vec![0u8; len as usize];
    reader.read_exact(&mut buf).await?;
    Ok(buf)
}

/// Writes `value` as a plaintext JSON frame - only for the handshake, where
/// no AEAD key is known yet (it's derived *from* the token this frame
/// carries). Everything after the handshake uses the `*_sealed_*` helpers.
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

/// Writes `value` as an AEAD-sealed JSON header frame (a `RequestHeader`,
/// `ResponseHeader`, etc.) - the per-stream-frame envelope described in the
/// wire-protocol design doc, kept as defense-in-depth on top of QUIC's own
/// TLS 1.3.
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

/// Writes one AEAD-sealed body chunk (raw bytes, not JSON) - callers should
/// split a request/response body into `BODY_CHUNK_BYTES`-sized pieces and
/// call this once per piece, so a body streams instead of being buffered in
/// full before anything is sent.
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
        // A malicious/corrupt peer claims a frame bigger than the limit -
        // must fail on the length prefix alone, never try to read that many
        // bytes.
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
}
