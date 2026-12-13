//! Core library for a read-only OBD/UDS diagnostics tool over DoIP
//! (ISO 13400), aimed at BMW F/G-series style ENET adapters.
//!
//! Layers, bottom-up:
//! - [`doip`]: frame header + payload encoding/decoding (pure, unit-tested)
//! - [`transport`]: framing over `TcpStream`
//! - [`session`]: routing activation + diagnostic request/response
//! - [`uds`]: OBD-II and UDS request builders and response parsers

pub mod doip;
pub mod error;
pub mod session;
pub mod transport;
pub mod uds;

pub use error::{Error, Result};
pub use session::Session;
