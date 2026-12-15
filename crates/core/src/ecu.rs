//! Diagnostic addresses of the ECUs we know about, with their short names.
//!
//! Drives multi-ECU scans (CLI `read-dtc`, the app's "Read faults") and the
//! "ECU" column. An address that isn't populated on the car simply stays
//! silent and is skipped.

/// How long to wait for one ECU before treating it as absent.
pub const SCAN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

/// Diagnostic addresses of the ECUs we scan, with their short names.
pub const ECU_NAMES: &[(u8, &str)] = &[
    (0x00, "JBBF"),
    (0x01, "ACSM"),
    (0x02, "SZL"),
    (0x06, "TRSVC"),
    (0x0E, "SVT"),
    (0x10, "ZGW"),
    (0x12, "DME"),
    (0x13, "DME2"),
    (0x17, "EKPM"),
    (0x18, "EGS"),
    (0x19, "LMV"),
    (0x1C, "ICM"),
    (0x20, "RDC"),
    (0x21, "FRR"),
    (0x29, "DSC"),
    (0x2A, "EMF"),
    (0x35, "TBC"),
    (0x37, "AMP"),
    (0x3D, "HUD"),
    (0x40, "CAS"),
    (0x41, "TMS-L"),
    (0x42, "TMS-R"),
    (0x43, "LHM-L"),
    (0x44, "LHM-R"),
    (0x56, "FZD"),
    (0x5D, "KAFAS"),
    (0x5E, "GWS"),
    (0x60, "KOMBI"),
    (0x63, "HU"),
    (0x64, "PDC"),
    (0x67, "ZBE"),
    (0x6D, "SM-FA"),
    (0x6E, "SM-BF"),
    (0x72, "FRM"),
    (0x78, "IHKA"),
];

/// Short name for a diagnostic address, falling back to the address itself.
pub fn ecu_name(addr: u8) -> String {
    ECU_NAMES
        .iter()
        .find(|(a, _)| *a == addr)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| format!("0x{addr:02X}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cover_the_address() {
        assert_eq!(ecu_name(0x12), "DME");
        assert_eq!(ecu_name(0x60), "KOMBI");
        assert_eq!(ecu_name(0x99), "0x99");
    }

    #[test]
    fn table_is_sorted_and_unique() {
        assert!(ECU_NAMES.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
