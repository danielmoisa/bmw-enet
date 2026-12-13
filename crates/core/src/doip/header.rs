use bytes::{Buf, BufMut, BytesMut};

use crate::error::{Error, Result};

/// Size of the DoIP generic header in bytes.
pub const HEADER_LEN: usize = 8;

/// The fixed 8-byte DoIP header.
///
/// ```text
/// 0               1               2               3
/// +-------+-------+-------+-------+-------+-------+-------+-------+
/// | ver   | inv   | payload type  |        payload length         |
/// +-------+-------+-------+-------+-------+-------+-------+-------+
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub protocol_version: u8,
    pub inverse_version: u8,
    pub payload_type: u16,
    pub payload_len: u32,
}

impl Header {
    /// Build a header, deriving the inverse version byte automatically.
    pub fn new(protocol_version: u8, payload_type: u16, payload_len: u32) -> Self {
        Self {
            protocol_version,
            inverse_version: !protocol_version,
            payload_type,
            payload_len,
        }
    }

    /// Decode the header from the start of `buf`, returning the remainder.
    pub fn decode(buf: &[u8]) -> Result<(Self, &[u8])> {
        if buf.len() < HEADER_LEN {
            return Err(Error::Truncated {
                need: HEADER_LEN,
                have: buf.len(),
            });
        }

        let mut b = &buf[..HEADER_LEN];
        let protocol_version = b.get_u8();
        let inverse_version = b.get_u8();

        if protocol_version ^ inverse_version != 0xFF {
            return Err(Error::Protocol(format!(
                "version/inverse mismatch: 0x{protocol_version:02X}/0x{inverse_version:02X}"
            )));
        }

        let payload_type = b.get_u16();
        let payload_len = b.get_u32();

        Ok((
            Self {
                protocol_version,
                inverse_version,
                payload_type,
                payload_len,
            },
            &buf[HEADER_LEN..],
        ))
    }

    /// Encode the header followed by `payload`.
    pub fn encode(&self, payload: &[u8]) -> BytesMut {
        let mut out = BytesMut::with_capacity(HEADER_LEN + payload.len());
        out.put_u8(self.protocol_version);
        out.put_u8(self.inverse_version);
        out.put_u16(self.payload_type);
        out.put_u32(payload.len() as u32);
        out.put_slice(payload);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let h = Header::new(0x02, 0x0005, 11);
        let bytes = h.encode(&[0u8; 11]);
        assert_eq!(
            &bytes[..8],
            &[0x02, 0xFD, 0x00, 0x05, 0x00, 0x00, 0x00, 0x0B]
        );

        let (decoded, rest) = Header::decode(&bytes).unwrap();
        assert_eq!(decoded, h);
        assert_eq!(rest.len(), 11);
    }

    #[test]
    fn rejects_bad_inverse() {
        let bytes = [0x02, 0x00, 0x00, 0x05, 0, 0, 0, 0];
        assert!(matches!(Header::decode(&bytes), Err(Error::Protocol(_))));
    }

    #[test]
    fn rejects_short() {
        assert!(matches!(
            Header::decode(&[0x02, 0xFD]),
            Err(Error::Truncated { .. })
        ));
    }
}
