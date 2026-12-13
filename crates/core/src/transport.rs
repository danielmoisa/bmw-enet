use bytes::{BytesMut, Buf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::doip::codec::{try_decode, Frame};
use crate::error::{Error, Result};

/// Framed DoIP transport over a TCP stream.
///
/// Reads are buffered so a single `recv_frame` returns exactly one frame,
/// regardless of how the bytes were split by the network.
pub struct TcpTransport {
    stream: TcpStream,
    buf: BytesMut,
}

impl TcpTransport {
    /// Connect to a DoIP entity (e.g. `169.254.0.1:13400`).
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
            payload_type = %format!("0x{:04X}", frame.header.payload_type),
            len = bytes.len(),
            "tx"
        );
        self.stream.write_all(&bytes).await?;
        self.stream.flush().await?;
        Ok(())
    }

    /// Receive exactly one frame, blocking until it is fully available.
    pub async fn recv_frame(&mut self) -> Result<Frame> {
        loop {
            if let Some(frame) = try_decode(&mut self.buf)? {
                tracing::trace!(
                    payload_type = %format!("0x{:04X}", frame.header.payload_type),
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

    /// Read the next frame, or `None` if the peer sent an empty payload frame.
    pub fn buffered_len(&self) -> usize {
        self.buf.remaining()
    }
}
