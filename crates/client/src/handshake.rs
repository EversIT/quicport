use tunnel_protocol_rs::framing::{read_json_frame, write_json_frame};
use tunnel_protocol_rs::{HandshakeAck, HandshakeError, HandshakeMessage, HandshakeResult};
#[derive(Debug, thiserror::Error)]
pub enum HandshakeIoError {
    #[error(transparent)]
    Connection(#[from] quinn::ConnectionError),
    #[error(transparent)]
    Framing(#[from] tunnel_protocol_rs::FrameError),
}
pub struct ReplicaInfo {
    pub id: String,
    pub hostname: String,
    pub platform: String,
    pub arch: String,
}
pub async fn perform_handshake(
    connection: &quinn::Connection,
    token: &str,
    replica: &ReplicaInfo,
) -> Result<Result<HandshakeAck, HandshakeError>, HandshakeIoError> {
    let (mut send, mut recv) = connection.open_bi().await?;
    let message = HandshakeMessage {
        token: token.to_string(),
        replica_id: replica.id.clone(),
        replica_hostname: replica.hostname.clone(),
        replica_platform: replica.platform.clone(),
        replica_arch: replica.arch.clone(),
    };
    write_json_frame(&mut send, &message).await?;
    send.finish().ok();
    let result: HandshakeResult = read_json_frame(&mut recv).await?;
    Ok(match result {
        HandshakeResult::Ack(ack) => Ok(ack),
        HandshakeResult::Error(error) => Err(error),
    })
}
