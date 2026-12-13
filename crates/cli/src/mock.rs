//! A tiny local DoIP entity for development without a car.
//!
//! It answers routing activation, a few OBD PIDs, and DTC reads. Point the
//! CLI at it, e.g. `cargo run -p bmw-enet-cli -- mock-server` in one shell and
//! `cargo run -p bmw-enet-cli -- live --pid 0x0C` in another.

use bmw_enet_core::transport::TcpTransport;
use bmw_enet_core::doip::{DiagnosticMessage, RoutingActivationResponse, payload_type};
use tokio::net::TcpListener;

pub async fn run(bind: &str, tester: u16, target: u16) -> anyhow::Result<()> {
    let listener = TcpListener::bind(bind).await?;
    tracing::info!(addr = %listener.local_addr()?, "mock DoIP server listening");

    loop {
        let (stream, peer) = listener.accept().await?;
        tracing::info!(%peer, "client connected");

        let mut transport = TcpTransport::from_stream(stream);
        match serve(&mut transport, tester, target).await {
            Ok(()) => tracing::info!("client disconnected"),
            Err(err) => tracing::warn!(%err, "session error"),
        }
    }
}

async fn serve(transport: &mut TcpTransport, tester: u16, target: u16) -> anyhow::Result<()> {
    loop {
        let frame = match transport.recv_frame().await {
            Ok(frame) => frame,
            Err(bmw_enet_core::Error::ConnectionClosed) => return Ok(()),
            Err(err) => return Err(err.into()),
        };

        let version = frame.header.protocol_version;

        match frame.header.payload_type {
            payload_type::ROUTING_ACTIVATION_REQUEST => {
                let resp = RoutingActivationResponse {
                    tester_address: tester,
                    entity_address: target,
                    response_code: 0x10,
                    oem: None,
                };
                transport.send_frame(&resp.frame(version)).await?;
                tracing::info!("routing activated");
            }
            payload_type::DIAGNOSTIC_MESSAGE => {
                let msg = DiagnosticMessage::decode(&frame.payload)?;
                let uds_reply = mock_uds_response(&msg.data);
                let reply =
                    DiagnosticMessage::new(msg.target_address, msg.source_address, uds_reply);
                transport.send_frame(&reply.frame(version)).await?;
                tracing::debug!(request = ?msg.data, "answered diagnostic request");
            }
            payload_type::ALIVE_CHECK_RESPONSE => {
                tracing::debug!("alive check acknowledged");
            }
            other => {
                tracing::debug!(payload_type = %format!("0x{other:04X}"), "mock: ignoring frame");
            }
        }
    }
}

fn mock_uds_response(uds: &[u8]) -> Vec<u8> {
    match uds {
        [0x01, 0x0C] => vec![0x41, 0x0C, 0x1A, 0xF8], // engine RPM = 1726
        [0x01, 0x0D] => vec![0x41, 0x0D, 0x50],       // vehicle speed = 80 km/h
        [0x01, 0x05] => vec![0x41, 0x05, 0x5A],       // coolant temp = 50 C
        [0x19, 0x02, _] => vec![0x59, 0x02, 0xFF, 0x03, 0x01, 0x04, 0x2F], // P0301
        _ => vec![0x7F, uds.first().copied().unwrap_or(0x00), 0x11], // serviceNotSupported
    }
}
