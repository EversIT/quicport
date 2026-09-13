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
    read_frame_or_eof(reader)
        .await?
        .ok_or_else(|| FrameError::Io(std::io::ErrorKind::UnexpectedEof.into()))
}

/// Like `read_frame`, but a clean end-of-stream exactly at a frame boundary
/// (no bytes at all read for the next length prefix) returns `Ok(None)`
/// instead of an error - the signal a body-chunk stream uses for "no more
/// chunks", since closing the send half of a QUIC stream is how a sender
/// says "that's the whole body" rather than a dedicated end-of-body frame.
/// An EOF *mid*-frame (after the length prefix, or partway through the
/// payload) is still a real error - the peer went away mid-write, not at a
/// clean boundary.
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

/// Reads one sealed body chunk, or `Ok(None)` once the sender has closed
/// its send half - the terminator for a streamed body (see
/// `read_frame_or_eof`), so callers can `while let Some(chunk) =
/// read_sealed_chunk_or_eof(...).await?` instead of needing an explicit
/// end-of-body frame.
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

    #[tokio::test]
    async fn read_frame_or_eof_returns_none_at_a_clean_boundary() {
        let mut cursor = Cursor::new(Vec::<u8>::new());
        let result = read_frame_or_eof(&mut cursor).await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn read_frame_or_eof_errors_on_a_truncated_length_prefix() {
        let mut cursor = Cursor::new(vec![0u8, 0u8]); // only 2 of 4 length bytes
        let err = read_frame_or_eof(&mut cursor).await.unwrap_err();
        assert!(matches!(err, FrameError::Io(_)));
    }

    #[tokio::test]
    async fn read_frame_or_eof_errors_on_a_truncated_payload() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"hello").await.unwrap();
        buf.truncate(buf.len() - 2); // cut off mid-payload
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
