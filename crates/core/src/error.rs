use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("buffer too short: need {need} bytes, have {have}")]
    Truncated { need: usize, have: usize },

    #[error("unexpected payload type 0x{0:04X}")]
    UnexpectedPayload(u16),

    #[error("routing activation refused (response code 0x{0:02X})")]
    RoutingRefused(u8),

    #[error("connection closed by peer")]
    ConnectionClosed,

    #[error("timed out waiting for a response")]
    Timeout,
}

pub type Result<T> = std::result::Result<T, Error>;
