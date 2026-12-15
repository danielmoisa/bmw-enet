//! Core library for a read-only OBD/UDS diagnostics tool over DoIP
//! (ISO 13400), aimed at BMW F/G-series style ENET adapters.
//!
//! Layers, bottom-up:
//! - [`doip`]: ISO 13400 frame header + payload encoding/decoding (pure, unit-tested)
//! - [`transport`]: ISO 13400 framing over `TcpStream`
//! - [`session`]: routing activation + diagnostic request/response (ISO 13400)
//! - [`hsfz`]: BMW gateway framing for TCP 6801 (E-Sys "gateway URL", Fake Car)
//! - [`uds`]: OBD-II and UDS request builders and response parsers

pub mod doip;
pub mod ecu;
pub mod error;
pub mod hsfz;
pub mod session;
pub mod transport;
pub mod uds;

pub use error::{Error, Result};
pub use session::Session;
