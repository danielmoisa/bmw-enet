use bytes::Bytes;

use crate::doip::payload::{AliveCheckRequest, AliveCheckResponse, payload_type};
use crate::doip::{DiagnosticMessage, RoutingActivationRequest, RoutingActivationResponse};
use crate::error::{Error, Result};
use crate::transport::TcpTransport;

/// A diagnostic session: performs routing activation, then exchanges UDS
/// requests with a target logical address.
pub struct Session {
    transport: TcpTransport,
    protocol_version: u8,
    tester_address: u16,
    target_address: u16,
}

impl Session {
    /// Connect and perform routing activation.
    pub async fn connect(addr: &str, tester_address: u16, target_address: u16) -> Result<Self> {
        Self::connect_with_version(
            addr,
            tester_address,
            target_address,
            crate::doip::PROTOCOL_VERSION_2012,
        )
        .await
    }

    /// Like [`connect`](Self::connect) but lets you pin the DoIP protocol version.
    pub async fn connect_with_version(
        addr: &str,
        tester_address: u16,
        target_address: u16,
        protocol_version: u8,
    ) -> Result<Self> {
        let mut transport = TcpTransport::connect(addr).await?;

        let req = RoutingActivationRequest::new(tester_address);
        transport.send_frame(&req.frame(protocol_version)).await?;

        let resp = transport.recv_frame().await?;
        if resp.header.payload_type != payload_type::ROUTING_ACTIVATION_RESPONSE {
            return Err(Error::UnexpectedPayload(resp.header.payload_type));
        }

        let activation = RoutingActivationResponse::decode(&resp.payload)?;
        if !activation.is_success() {
            return Err(Error::RoutingRefused(activation.response_code));
        }

        tracing::info!(
            entity = %format!("0x{:04X}", activation.entity_address),
            "routing activated"
        );

        Ok(Self {
            transport,
            protocol_version,
            tester_address,
            target_address,
        })
    }

    /// Send a UDS request and wait for the matching diagnostic response.
    ///
    /// Alive-check requests from the entity are answered transparently.
    pub async fn request(&mut self, uds: &[u8]) -> Result<DiagnosticMessage> {
        self.request_to(self.target_address, uds).await
    }

    /// Send a UDS request to an explicit target logical address.
    ///
    /// Replies from a *different* entity (a late answer left over from an
    /// earlier scan step) are skipped so they can't be mistaken for this
    /// request's answer.
    pub async fn request_to(&mut self, target: u16, uds: &[u8]) -> Result<DiagnosticMessage> {
        let msg = DiagnosticMessage::new(self.tester_address, target, Bytes::copy_from_slice(uds));
        self.transport
            .send_frame(&msg.frame(self.protocol_version))
            .await?;

        loop {
            let frame = self.transport.recv_frame().await?;

            match frame.header.payload_type {
                payload_type::DIAGNOSTIC_MESSAGE => {
                    let reply = DiagnosticMessage::decode(&frame.payload)?;
                    if reply.source_address != target {
                        tracing::debug!(
                            from = %format!("0x{:04X}", reply.source_address),
                            want = %format!("0x{target:04X}"),
                            "ignoring reply from another entity"
                        );
                        continue;
                    }
                    return Ok(reply);
                }
                payload_type::DIAGNOSTIC_MESSAGE_POSITIVE_ACK
                | payload_type::DIAGNOSTIC_MESSAGE_NEGATIVE_ACK => {
                    // Ack frames carry no UDS data; keep waiting for the reply.
                    tracing::debug!(
                        payload_type = %format!("0x{:04X}", frame.header.payload_type),
                        "diagnostic ack"
                    );
                }
                payload_type::ALIVE_CHECK_REQUEST => {
                    let req = AliveCheckRequest::decode(&frame.payload)?;
                    let resp = AliveCheckResponse {
                        source_address: req.source_address,
                    };
                    self.transport
                        .send_frame(&resp.frame(self.protocol_version))
                        .await?;
                    tracing::debug!("alive check answered");
                }
                other => {
                    tracing::warn!(
                        payload_type = %format!("0x{other:04X}"),
                        "ignoring unexpected frame"
                    );
                }
            }
        }
    }

    /// The logical address the entity assigned/confirmed for this tester.
    pub fn tester_address(&self) -> u16 {
        self.tester_address
    }

    /// The logical address we address diagnostic requests to.
    pub fn target_address(&self) -> u16 {
        self.target_address
    }
}
