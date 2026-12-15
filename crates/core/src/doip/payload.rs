use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::doip::codec::Frame;
use crate::error::{Error, Result};

/// DoIP payload type identifiers (ISO 13400-2).
pub mod payload_type {
    pub const GENERIC_NEGATIVE_ACK: u16 = 0x0000;
    pub const VEHICLE_IDENTIFICATION_REQUEST: u16 = 0x0001;
    pub const VEHICLE_ANNOUNCEMENT: u16 = 0x0004;
    pub const ROUTING_ACTIVATION_REQUEST: u16 = 0x0005;
    pub const ROUTING_ACTIVATION_RESPONSE: u16 = 0x0006;
    pub const ALIVE_CHECK_REQUEST: u16 = 0x0007;
    pub const ALIVE_CHECK_RESPONSE: u16 = 0x0008;
    pub const DIAGNOSTIC_MESSAGE: u16 = 0x4001;
    pub const DIAGNOSTIC_MESSAGE_POSITIVE_ACK: u16 = 0x4002;
    pub const DIAGNOSTIC_MESSAGE_NEGATIVE_ACK: u16 = 0x4003;
}

/// Default activation type for a routing activation request.
pub const ACTIVATION_TYPE_DEFAULT: u8 = 0x00;
/// Success response code for a routing activation response.
pub const ROUTING_ACTIVATION_SUCCESS: u8 = 0x10;

/// Routing activation request payload (11 bytes with OEM extension, else 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingActivationRequest {
    pub source_address: u16,
    pub activation_type: u8,
    pub oem: Option<[u8; 4]>,
}

impl RoutingActivationRequest {
    pub fn new(source_address: u16) -> Self {
        Self {
            source_address,
            activation_type: ACTIVATION_TYPE_DEFAULT,
            oem: None,
        }
    }

    pub fn encode(&self) -> Bytes {
        let mut b = BytesMut::new();
        b.put_u16(self.source_address);
        b.put_u8(self.activation_type);
        b.put_slice(&[0u8; 4]); // reserved
        if let Some(oem) = self.oem {
            b.put_slice(&oem);
        }
        b.freeze()
    }

    pub fn frame(&self, protocol_version: u8) -> Frame {
        Frame::new(
            protocol_version,
            payload_type::ROUTING_ACTIVATION_REQUEST,
            self.encode(),
        )
    }
}

/// Routing activation response payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingActivationResponse {
    pub tester_address: u16,
    pub entity_address: u16,
    pub response_code: u8,
    pub oem: Option<[u8; 4]>,
}

impl RoutingActivationResponse {
    pub fn decode(payload: &[u8]) -> Result<Self> {
        if payload.len() < 9 {
            return Err(Error::Truncated {
                need: 9,
                have: payload.len(),
            });
        }

        let mut b = payload;
        let tester_address = b.get_u16();
        let entity_address = b.get_u16();
        let response_code = b.get_u8();
        b.advance(4); // reserved
        let oem = if b.len() >= 4 {
            Some([b[0], b[1], b[2], b[3]])
        } else {
            None
        };

        Ok(Self {
            tester_address,
            entity_address,
            response_code,
            oem,
        })
    }

    pub fn is_success(&self) -> bool {
        self.response_code == ROUTING_ACTIVATION_SUCCESS
    }

    pub fn frame(&self, protocol_version: u8) -> Frame {
        let mut b = BytesMut::new();
        b.put_u16(self.tester_address);
        b.put_u16(self.entity_address);
        b.put_u8(self.response_code);
        b.put_slice(&[0u8; 4]);
        if let Some(oem) = self.oem {
            b.put_slice(&oem);
        }
        Frame::new(
            protocol_version,
            payload_type::ROUTING_ACTIVATION_RESPONSE,
            b.freeze(),
        )
    }
}

/// Diagnostic message payload: source + target logical address, then UDS data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticMessage {
    pub source_address: u16,
    pub target_address: u16,
    pub data: Bytes,
}

impl DiagnosticMessage {
    pub fn new(source_address: u16, target_address: u16, data: impl Into<Bytes>) -> Self {
        Self {
            source_address,
            target_address,
            data: data.into(),
        }
    }

    pub fn encode(&self) -> Bytes {
        let mut b = BytesMut::with_capacity(4 + self.data.len());
        b.put_u16(self.source_address);
        b.put_u16(self.target_address);
        b.put_slice(&self.data);
        b.freeze()
    }

    pub fn decode(payload: &[u8]) -> Result<Self> {
        if payload.len() < 4 {
            return Err(Error::Truncated {
                need: 4,
                have: payload.len(),
            });
        }

        let mut b = payload;
        let source_address = b.get_u16();
        let target_address = b.get_u16();

        Ok(Self {
            source_address,
            target_address,
            data: Bytes::copy_from_slice(b),
        })
    }

    pub fn frame(&self, protocol_version: u8) -> Frame {
        Frame::new(
            protocol_version,
            payload_type::DIAGNOSTIC_MESSAGE,
            self.encode(),
        )
    }
}

/// Alive check request payload (2-byte source address).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliveCheckRequest {
    pub source_address: u16,
}

impl AliveCheckRequest {
    pub fn decode(payload: &[u8]) -> Result<Self> {
        if payload.len() < 2 {
            return Err(Error::Truncated {
                need: 2,
                have: payload.len(),
            });
        }
        let mut b = payload;
        Ok(Self {
            source_address: b.get_u16(),
        })
    }

    pub fn frame(&self, protocol_version: u8) -> Frame {
        let mut b = BytesMut::with_capacity(2);
        b.put_u16(self.source_address);
        Frame::new(
            protocol_version,
            payload_type::ALIVE_CHECK_REQUEST,
            b.freeze(),
        )
    }
}

/// Alive check response payload (2-byte source address).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliveCheckResponse {
    pub source_address: u16,
}

impl AliveCheckResponse {
    pub fn decode(payload: &[u8]) -> Result<Self> {
        if payload.len() < 2 {
            return Err(Error::Truncated {
                need: 2,
                have: payload.len(),
            });
        }
        let mut b = payload;
        Ok(Self {
            source_address: b.get_u16(),
        })
    }

    pub fn frame(&self, protocol_version: u8) -> Frame {
        let mut b = BytesMut::with_capacity(2);
        b.put_u16(self.source_address);
        Frame::new(
            protocol_version,
            payload_type::ALIVE_CHECK_RESPONSE,
            b.freeze(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_activation_request_bytes() {
        let req = RoutingActivationRequest::new(0x0E00);
        assert_eq!(
            &req.encode()[..],
            &[0x0E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn routing_activation_with_oem() {
        let mut req = RoutingActivationRequest::new(0x0E00);
        req.oem = Some([0xAA, 0xBB, 0xCC, 0xDD]);
        assert_eq!(req.encode().len(), 11);
    }

    #[test]
    fn routing_activation_response_success() {
        let payload = [0x0E, 0x00, 0x00, 0x01, 0x10, 0, 0, 0, 0];
        let resp = RoutingActivationResponse::decode(&payload).unwrap();
        assert_eq!(resp.tester_address, 0x0E00);
        assert_eq!(resp.entity_address, 0x0001);
        assert!(resp.is_success());
    }

    #[test]
    fn diagnostic_message_roundtrip() {
        let msg = DiagnosticMessage::new(0x0E00, 0x0001, vec![0x01, 0x0C]);
        let decoded = DiagnosticMessage::decode(&msg.encode()).unwrap();
        assert_eq!(decoded, msg);
        assert_eq!(&decoded.data[..], &[0x01, 0x0C]);
    }

    #[test]
    fn alive_check_roundtrip() {
        let decoded = AliveCheckRequest::decode(&[0x0E, 0x00]).unwrap();
        assert_eq!(decoded.source_address, 0x0E00);

        let resp = AliveCheckResponse {
            source_address: 0x0001,
        };
        let frame = resp.frame(0x02);
        assert_eq!(
            frame.header.payload_type,
            payload_type::ALIVE_CHECK_RESPONSE
        );
        assert_eq!(&frame.payload[..], &[0x00, 0x01]);
    }
}
