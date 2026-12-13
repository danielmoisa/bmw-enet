//! DoIP (ISO 13400) wire format.
//!
//! An 8-byte header is followed by a payload whose layout depends on the
//! payload type. See [`header`], [`payload`] and [`codec`].

pub mod codec;
pub mod header;
pub mod payload;

pub use codec::{Frame, try_decode};
pub use header::{HEADER_LEN, Header};
pub use payload::{
    AliveCheckRequest, AliveCheckResponse, DiagnosticMessage, RoutingActivationRequest,
    RoutingActivationResponse, payload_type,
};

/// Default DoIP TCP/UDP port.
pub const PORT: u16 = 13400;

/// Protocol version we advertise by default (ISO 13400-2:2012).
pub const PROTOCOL_VERSION_2012: u8 = 0x02;
/// Protocol version for ISO 13400-2:2019.
pub const PROTOCOL_VERSION_2019: u8 = 0x03;
