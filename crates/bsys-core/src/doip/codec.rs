use bytes::{Bytes, BytesMut};

use crate::doip::header::{HEADER_LEN, Header};
use crate::error::{Error, Result};

/// A complete DoIP frame: header plus raw payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub header: Header,
    pub payload: Bytes,
}

impl Frame {
    pub fn new(protocol_version: u8, payload_type: u16, payload: impl Into<Bytes>) -> Self {
        let payload = payload.into();
        Self {
            header: Header::new(protocol_version, payload_type, payload.len() as u32),
            payload,
        }
    }

    /// Serialize the frame into a contiguous buffer.
    pub fn encode(&self) -> BytesMut {
        self.header.encode(&self.payload)
    }

    /// Parse a single frame from `buf`, returning it plus bytes consumed.
    pub fn decode(buf: &[u8]) -> Result<(Self, usize)> {
        let (header, rest) = Header::decode(buf)?;
        let len = header.payload_len as usize;

        if rest.len() < len {
            return Err(Error::Truncated {
                need: HEADER_LEN + len,
                have: buf.len(),
            });
        }

        let payload = Bytes::copy_from_slice(&rest[..len]);
        Ok((Self { header, payload }, HEADER_LEN + len))
    }
}

/// Try to pull one frame off the front of a streaming buffer.
///
/// Returns `Ok(None)` when more bytes are needed. This is the correct way to
/// read from a TCP stream: a single `read()` may contain a partial frame, one
/// frame, or several frames.
pub fn try_decode(buf: &mut BytesMut) -> Result<Option<Frame>> {
    if buf.len() < HEADER_LEN {
        return Ok(None);
    }

    // Peek only the header to learn the payload length.
    let (header, _) = Header::decode(&buf[..HEADER_LEN])?;
    let total = HEADER_LEN + header.payload_len as usize;

    if buf.len() < total {
        return Ok(None);
    }

    let mut frame_bytes = buf.split_to(total);
    let payload = frame_bytes.split_off(HEADER_LEN).freeze();
    let (header, _) = Header::decode(&frame_bytes)?;

    Ok(Some(Frame { header, payload }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doip::payload_type;

    #[test]
    fn frame_roundtrip() {
        let frame = Frame::new(0x02, payload_type::DIAGNOSTIC_MESSAGE, vec![1, 2, 3, 4]);
        let bytes = frame.encode();
        let (decoded, consumed) = Frame::decode(&bytes).unwrap();
        assert_eq!(decoded, frame);
        assert_eq!(consumed, bytes.len());
    }

    #[test]
    fn streaming_partial_then_complete() {
        let frame = Frame::new(0x02, payload_type::ALIVE_CHECK_REQUEST, vec![0x0E, 0x00]);
        let bytes = frame.encode();

        let mut buf = BytesMut::new();
        buf.extend_from_slice(&bytes[..5]);
        assert!(try_decode(&mut buf).unwrap().is_none());

        buf.extend_from_slice(&bytes[5..]);
        let out = try_decode(&mut buf).unwrap().unwrap();
        assert_eq!(out, frame);
        assert!(buf.is_empty());
    }

    #[test]
    fn streaming_multiple_frames() {
        let a = Frame::new(0x02, payload_type::ALIVE_CHECK_REQUEST, vec![0x0E, 0x00]);
        let b = Frame::new(0x02, payload_type::ALIVE_CHECK_RESPONSE, vec![0x00, 0x01]);

        let mut buf = BytesMut::new();
        buf.extend_from_slice(&a.encode());
        buf.extend_from_slice(&b.encode());

        assert_eq!(try_decode(&mut buf).unwrap().unwrap(), a);
        assert_eq!(try_decode(&mut buf).unwrap().unwrap(), b);
        assert!(try_decode(&mut buf).unwrap().is_none());
    }
}
