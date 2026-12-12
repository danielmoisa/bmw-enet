//! Small helpers for building OBD-II / UDS requests and parsing responses.
//!
//! This is intentionally minimal: enough to read live PIDs and DTCs.

use bytes::Bytes;

/// OBD-II service: show current data.
pub const OBD_SERVICE_CURRENT_DATA: u8 = 0x01;
/// UDS service: read DTC information.
pub const UDS_SERVICE_READ_DTC: u8 = 0x19;
/// Sub-function: report DTCs by status mask.
pub const UDS_REPORT_DTC_BY_STATUS_MASK: u8 = 0x02;
/// Report all supported DTCs.
pub const DTC_STATUS_MASK_ALL: u8 = 0xFF;

/// Build an OBD-II "read PID" request (service 0x01).
pub fn obd_read_pid(pid: u8) -> Bytes {
    Bytes::from(vec![OBD_SERVICE_CURRENT_DATA, pid])
}

/// Build a UDS "report DTCs by status mask" request (service 0x19, sub 0x02).
pub fn uds_report_dtcs() -> Bytes {
    Bytes::from(vec![
        UDS_SERVICE_READ_DTC,
        UDS_REPORT_DTC_BY_STATUS_MASK,
        DTC_STATUS_MASK_ALL,
    ])
}

/// Decode engine RPM (PID 0x0C) from a raw OBD response.
///
/// Response layout: `0x41, 0x0C, A, B`; formula `((A * 256) + B) / 4`.
pub fn parse_rpm(response: &[u8]) -> Option<f32> {
    if response.len() >= 4
        && response[0] == OBD_SERVICE_CURRENT_DATA + 0x40
        && response[1] == 0x0C
    {
        let raw = (response[2] as u16) << 8 | response[3] as u16;
        Some(raw as f32 / 4.0)
    } else {
        None
    }
}

/// Generic OBD reply: echo of service+0x40, PID, then data bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObdResponse {
    pub pid: u8,
    pub data: Bytes,
}

impl ObdResponse {
    /// Parse a positive OBD response to `service 0x01`.
    pub fn decode(response: &[u8]) -> Option<Self> {
        if response.len() >= 3 && response[0] == OBD_SERVICE_CURRENT_DATA + 0x40 {
            Some(Self {
                pid: response[1],
                data: Bytes::copy_from_slice(&response[2..]),
            })
        } else {
            None
        }
    }
}

/// A decoded diagnostic trouble code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dtc {
    /// Formatted code, e.g. `P0301`.
    pub code: String,
    pub status: u8,
}

/// Parse the payload of a UDS `0x19 0x02` response into DTCs.
///
/// Layout: `0x59, 0x02, status_availability_mask, [DTC(3), status(1)]...`.
pub fn parse_dtcs(response: &[u8]) -> Vec<Dtc> {
    if response.len() < 3
        || response[0] != UDS_SERVICE_READ_DTC + 0x40
        || response[1] != UDS_REPORT_DTC_BY_STATUS_MASK
    {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut rest = &response[3..];
    while rest.len() >= 4 {
        let a = rest[0];
        let b = rest[1];
        let status = rest[3];

        let letter = match a >> 6 {
            0 => 'P',
            1 => 'C',
            2 => 'B',
            _ => 'U',
        };
        let number = (((a & 0x3F) as u16) << 8) | b as u16;
        out.push(Dtc {
            code: format!("{letter}{number:04X}"),
            status,
        });

        rest = &rest[4..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rpm() {
        // ((0x1A * 256) + 0xF8) / 4 = 1726.0
        assert_eq!(parse_rpm(&[0x41, 0x0C, 0x1A, 0xF8]), Some(1726.0));
        assert_eq!(parse_rpm(&[0x41, 0x0D, 0x00, 0x00]), None);
    }

    #[test]
    fn parses_dtc_p0301() {
        let resp = [0x59, 0x02, 0xFF, 0x03, 0x01, 0x04, 0x2F];
        let dtcs = parse_dtcs(&resp);
        assert_eq!(dtcs.len(), 1);
        assert_eq!(dtcs[0].code, "P0301");
        assert_eq!(dtcs[0].status, 0x2F);
    }
}
