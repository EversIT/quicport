//! Ports `handleTcpOpen`/the TCP-forwarding half of
//! `apps/tunnel-client/src/main.ts`: dials the local target and pipes
//! bytes bidirectionally between it and the QUIC stream, sealing/opening
//! each direction's chunks.

use quinn::{RecvStream, SendStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tunnel_protocol_rs::framing::{read_sealed_chunk_or_eof, write_sealed_chunk};
use tunnel_protocol_rs::{TcpOpen, TunnelKey, BODY_CHUNK_BYTES};

pub async fn handle(
    open: TcpOpen,
    mut send: SendStream,
    mut recv: RecvStream,
    key: TunnelKey,
) -> anyhow::Result<()> {
    let stream = TcpStream::connect(&open.local_target).await?;
    let (mut read_half, mut write_half) = stream.into_split();

    let upload = async move {
        let mut buf = vec![0u8; BODY_CHUNK_BYTES];
        loop {
            let n = read_half.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            write_sealed_chunk(&mut send, &key, &buf[..n]).await?;
        }
        send.finish().ok();
        Ok::<(), anyhow::Error>(())
    };

    let download = async move {
        while let Some(chunk) = read_sealed_chunk_or_eof(&mut recv, &key).await? {
            write_half.write_all(&chunk).await?;
        }
        Ok::<(), anyhow::Error>(())
    };

    let (upload_result, download_result) = tokio::join!(upload, download);
    upload_result?;
    download_result?;
    Ok(())
}
