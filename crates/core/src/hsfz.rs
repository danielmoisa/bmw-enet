use bytes::{Bytes, BytesMut};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Duration, timeout};

use crate::error::{Error, Result};

/// Frame header size: 4-byte payload length + 2-byte control code.
pub const HEADER_LEN: usize = 6;
/// Largest payload we accept; the gateway enforces the same limit.
pub const MAX_PAYLOAD: usize = 1_000_000;
/// How long to wait for the next frame before giving up.
const RECV_TIMEOUT: Duration = Duration::from_secs(5);

/// Control codes of the gateway protocol.
pub mod control {
    /// Diagnostic message: `[source][target][UDS...]`.
    pub const DIAG: u16 = 0x0001;
    /// Acknowledgement of a diagnostic message (echo of its first bytes).
    pub const ACK: u16 = 0x0002;
    /// Identification request / response (`DIAGADR..BMWVIN..`).
    pub const IDENT: u16 = 0x0011;
    /// Alive check: the gateway asks whether the tester is still there.
    pub const ALIVE: u16 = 0x0012;
    /// Alive check answer.
    pub const ALIVE_ANSWER: u16 = 0x0013;
}

/// Functional (broadcast) target: every module hears the request.
pub const FUNCTIONAL_TARGET: u8 = 0xDF;

/// A complete gateway frame: control code plus raw payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub control: u16,
    pub payload: Bytes,
}

impl Frame {
    pub fn new(control: u16, payload: impl Into<Bytes>) -> Self {
        Self {
            control,
            payload: payload.into(),
        }
    }

    /// Serialize the frame into a contiguous buffer.
    pub fn encode(&self) -> BytesMut {
        let mut out = BytesMut::with_capacity(HEADER_LEN + self.payload.len());
        out.extend_from_slice(&(self.payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.control.to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    /// Parse a single frame from `buf`, returning it plus bytes consumed.
    pub fn decode(buf: &[u8]) -> Result<(Self, usize)> {
        if buf.len() < HEADER_LEN {
            return Err(Error::Truncated {
                need: HEADER_LEN,
                have: buf.len(),
            });
        }

        let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        check_len(len)?;
        let control = u16::from_be_bytes([buf[4], buf[5]]);

        if buf.len() < HEADER_LEN + len {
            return Err(Error::Truncated {
                need: HEADER_LEN + len,
                have: buf.len(),
            });
        }

        let payload = Bytes::copy_from_slice(&buf[HEADER_LEN..HEADER_LEN + len]);
        Ok((Self { control, payload }, HEADER_LEN + len))
    }
}

fn check_len(len: usize) -> Result<()> {
    if len > MAX_PAYLOAD {
        return Err(Error::Protocol(format!(
            "frame length {len} exceeds the {MAX_PAYLOAD} byte limit"
        )));
    }
    Ok(())
}

/// Try to pull one frame off the front of a streaming buffer.
///
/// Returns `Ok(None)` when more bytes are needed.
pub fn try_decode(buf: &mut BytesMut) -> Result<Option<Frame>> {
    if buf.len() < HEADER_LEN {
        return Ok(None);
    }

    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    check_len(len)?;
    let total = HEADER_LEN + len;

    if buf.len() < total {
        return Ok(None);
    }

    let mut frame_bytes = buf.split_to(total);
    let control = u16::from_be_bytes([frame_bytes[4], frame_bytes[5]]);
    let payload = frame_bytes.split_off(HEADER_LEN).freeze();

    Ok(Some(Frame { control, payload }))
}

/// Framed gateway transport over a TCP stream.
pub struct Transport {
    stream: TcpStream,
    buf: BytesMut,
}

impl Transport {
    pub async fn connect(addr: &str) -> Result<Self> {
        let stream = TcpStream::connect(addr).await?;
        tracing::debug!(%addr, "tcp connected");
        Ok(Self::from_stream(stream))
    }

    /// Wrap an already-connected stream (useful for tests / accepted sockets).
    pub fn from_stream(stream: TcpStream) -> Self {
        Self {
            stream,
            buf: BytesMut::with_capacity(4096),
        }
    }

    /// Serialize and send a single frame.
    pub async fn send_frame(&mut self, frame: &Frame) -> Result<()> {
        let bytes = frame.encode();
        tracing::trace!(
            control = %format!("0x{:04X}", frame.control),
            len = bytes.len(),
            "tx"
        );
        self.stream.write_all(&bytes).await?;
        self.stream.flush().await?;
        Ok(())
    }

    /// Receive exactly one frame, with a timeout.
    pub async fn recv_frame(&mut self) -> Result<Frame> {
        match timeout(RECV_TIMEOUT, self.recv_frame_inner()).await {
            Ok(res) => res,
            Err(_) => Err(Error::Timeout),
        }
    }

    async fn recv_frame_inner(&mut self) -> Result<Frame> {
        loop {
            if let Some(frame) = try_decode(&mut self.buf)? {
                tracing::trace!(
                    control = %format!("0x{:04X}", frame.control),
                    len = frame.payload.len(),
                    "rx"
                );
                return Ok(frame);
            }

            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk).await?;
            if n == 0 {
                return Err(Error::ConnectionClosed);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

/// A diagnostic session over the gateway protocol: connect, optionally read
/// the identification, then exchange UDS requests. No routing activation.
pub struct Session {
    transport: Transport,
    source: u8,
    target: u8,
}

impl Session {
    /// Connect to the gateway. There is no handshake: the first frame we send
    /// can be a diagnostic request.
    pub async fn connect(addr: &str, source: u8, target: u8) -> Result<Self> {
        Ok(Self {
            transport: Transport::connect(addr).await?,
            source,
            target,
        })
    }

    /// Ask the gateway who it is; returns the raw identification string
    /// (`DIAGADDRXBMMAC..BMWVIN..`).
    pub async fn ident(&mut self) -> Result<String> {
        self.transport
            .send_frame(&Frame::new(control::IDENT, Bytes::new()))
            .await?;

        loop {
            let frame = self.recv_ignoring_noise().await?;
            if frame.control == control::IDENT {
                return Ok(String::from_utf8_lossy(&frame.payload).into_owned());
            }
            tracing::debug!(
                control = %format!("0x{:04X}", frame.control),
                "ignoring frame while waiting for identification"
            );
        }
    }

    /// Send a UDS request to the session's target and wait for the answer.
    ///
    /// Gateway acks and alive checks are handled transparently; the UDS
    /// payload of the first diagnostic reply is returned.
    pub async fn request(&mut self, uds: &[u8]) -> Result<Bytes> {
        self.request_to(self.target, uds).await
    }

    /// Send a UDS request to an explicit target address.
    ///
    /// Replies from a *different* module (a late answer left over from an
    /// earlier scan step) are skipped, so one timed-out request can never be
    /// mistaken for the next module's answer.
    pub async fn request_to(&mut self, target: u8, uds: &[u8]) -> Result<Bytes> {
        let mut payload = BytesMut::with_capacity(2 + uds.len());
        payload.extend_from_slice(&[self.source, target]);
        payload.extend_from_slice(uds);
        self.transport
            .send_frame(&Frame::new(control::DIAG, payload.freeze()))
            .await?;

        loop {
            let frame = self.recv_ignoring_noise().await?;
            match frame.control {
                control::DIAG => {
                    // Payload: [ecu address][tester address][UDS response...]
                    if frame.payload.len() < 3 {
                        return Err(Error::Truncated {
                            need: 3,
                            have: frame.payload.len(),
                        });
                    }
                    if target != FUNCTIONAL_TARGET && frame.payload[0] != target {
                        tracing::debug!(
                            from = %format!("0x{:02X}", frame.payload[0]),
                            want = %format!("0x{target:02X}"),
                            "ignoring reply from another module"
                        );
                        continue;
                    }
                    return Ok(frame.payload.slice(2..));
                }
                control::ACK => {
                    tracing::debug!("diagnostic ack");
                }
                other => {
                    tracing::warn!(
                        control = %format!("0x{other:04X}"),
                        "ignoring unexpected frame"
                    );
                }
            }
        }
    }

    /// [`request_to`](Self::request_to) with a deadline.
    ///
    /// `Ok(None)` means the module stayed silent — the usual case for an
    /// address that isn't populated on this car.
    pub async fn request_to_timeout(
        &mut self,
        target: u8,
        uds: &[u8],
        wait: Duration,
    ) -> Result<Option<Bytes>> {
        match timeout(wait, self.request_to(target, uds)).await {
            Ok(res) => res.map(Some),
            Err(_) => Ok(None),
        }
    }

    /// The source address this session puts into diagnostic requests.
    pub fn source_address(&self) -> u8 {
        self.source
    }

    /// The target address requests are sent to.
    pub fn target_address(&self) -> u8 {
        self.target
    }

    /// Receive the next frame, answering alive checks as they come.
    async fn recv_ignoring_noise(&mut self) -> Result<Frame> {
        loop {
            let frame = self.transport.recv_frame().await?;
            if frame.control == control::ALIVE {
                self.transport
                    .send_frame(&Frame::new(control::ALIVE_ANSWER, Bytes::new()))
                    .await?;
                tracing::debug!("alive check answered");
                continue;
            }
            return Ok(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let frame = Frame::new(control::DIAG, vec![0x00, 0x12, 0x01, 0x0C]);
        let bytes = frame.encode();
        assert_eq!(
            &bytes[..],
            &[0x00, 0x00, 0x00, 0x04, 0x00, 0x01, 0x00, 0x12, 0x01, 0x0C]
        );

        let (decoded, consumed) = Frame::decode(&bytes).unwrap();
        assert_eq!(decoded, frame);
        assert_eq!(consumed, bytes.len());
    }

    #[test]
    fn ident_frame_is_empty_payload() {
        let bytes = Frame::new(control::IDENT, Bytes::new()).encode();
        assert_eq!(&bytes[..], &[0x00, 0x00, 0x00, 0x00, 0x00, 0x11]);
    }

    #[test]
    fn streaming_partial_then_complete() {
        let frame = Frame::new(control::ACK, vec![1, 2, 3]);
        let bytes = frame.encode();

        let mut buf = BytesMut::new();
        buf.extend_from_slice(&bytes[..4]);
        assert!(try_decode(&mut buf).unwrap().is_none());

        buf.extend_from_slice(&bytes[4..]);
        assert_eq!(try_decode(&mut buf).unwrap().unwrap(), frame);
        assert!(buf.is_empty());
    }

    #[test]
    fn streaming_multiple_frames() {
        let a = Frame::new(control::DIAG, vec![0x00, 0x60, 0x59, 0x02]);
        let b = Frame::new(
            control::IDENT,
            Bytes::from_static(b"DIAGADR00BMWVINWBA00000000000001"),
        );

        let mut buf = BytesMut::new();
        buf.extend_from_slice(&a.encode());
        buf.extend_from_slice(&b.encode());

        assert_eq!(try_decode(&mut buf).unwrap().unwrap(), a);
        assert_eq!(try_decode(&mut buf).unwrap().unwrap(), b);
        assert!(try_decode(&mut buf).unwrap().is_none());
    }

    #[test]
    fn rejects_oversized_length() {
        let mut buf = BytesMut::from(&b"\xff\xff\xff\xff\x00\x01\x00\x00"[..]);
        assert!(matches!(try_decode(&mut buf), Err(Error::Protocol(_))));
    }

    /// End to end against a fake gateway: ident, ack + answer, and an
    /// unsolicited alive check that the session must answer.
    #[tokio::test]
    async fn session_against_mock_gateway() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut t = Transport::from_stream(stream);

            // identification
            let req = t.recv_frame().await.unwrap();
            assert_eq!(req.control, control::IDENT);
            t.send_frame(&Frame::new(
                control::IDENT,
                Bytes::from_static(b"DIAGADR00BMWVINTESTVIN00000001"),
            ))
            .await
            .unwrap();

            // diagnostic request: ack first, then the real answer
            let req = t.recv_frame().await.unwrap();
            assert_eq!(req.control, control::DIAG);
            assert_eq!(&req.payload[..], &[0x00, 0x12, 0x01, 0x0C]);
            t.send_frame(&Frame::new(control::ACK, req.payload.slice(..3)))
                .await
                .unwrap();
            t.send_frame(&Frame::new(
                control::DIAG,
                vec![0x12, 0x00, 0x41, 0x0C, 0x1A, 0xF8],
            ))
            .await
            .unwrap();

            // before the next request, the gateway asks whether we are alive.
            // The tester may have sent its next request before it noticed the
            // alive check, so both orders of arrival are fine.
            t.send_frame(&Frame::new(control::ALIVE, Bytes::new()))
                .await
                .unwrap();
            let mut answered = false;
            let mut req = None;
            while !answered || req.is_none() {
                let frame = t.recv_frame().await.unwrap();
                match frame.control {
                    control::ALIVE_ANSWER => answered = true,
                    control::DIAG => req = Some(frame),
                    other => panic!("unexpected control 0x{other:04X}"),
                }
            }
            assert!(answered, "session answered the alive check");
            let req = req.unwrap();
            assert_eq!(&req.payload[..], &[0x00, 0x12, 0x01, 0x0D]);
            t.send_frame(&Frame::new(
                control::DIAG,
                vec![0x12, 0x00, 0x41, 0x0D, 0x00, 0x64],
            ))
            .await
            .unwrap();
        });

        let mut session = Session::connect(&addr.to_string(), 0x00, 0x12)
            .await
            .unwrap();

        let ident = session.ident().await.unwrap();
        assert!(ident.contains("TESTVIN"));

        let rpm = session.request(&[0x01, 0x0C]).await.unwrap();
        assert_eq!(&rpm[..], &[0x41, 0x0C, 0x1A, 0xF8]);

        let speed = session.request(&[0x01, 0x0D]).await.unwrap();
        assert_eq!(&speed[..], &[0x41, 0x0D, 0x00, 0x64]);

        server.await.unwrap();
    }
}
