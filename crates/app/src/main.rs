#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bmw_enet_core::Session as DoipSession;
use bmw_enet_core::hsfz;
use bmw_enet_core::uds;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use tauri::State;
use tokio::sync::Mutex;

/// One fault as the ECU reports it: 3-byte code, status, and origin.
#[derive(Debug, Serialize)]
struct Fault {
    /// Raw code as three bytes, e.g. `0x101410`.
    code: u32,
    /// UDS status byte: bit0 = present now, bit3 = stored, bit2 = pending.
    status: u8,
    /// Fault text for this code at this ECU, when `data/dtc.sqlite` exists.
    description: Option<String>,
    /// ECU that reported the fault (short name), e.g. `DME`.
    ecu: String,
    /// Diagnostic address of that ECU — used to look up fault details.
    addr: u16,
}

/// Open the fault-text DB read-only (`data/dtc.sqlite`).
/// Missing file = raw codes only.
fn open_codes() -> Option<Connection> {
    let path = std::env::var("BMW_ENET_DTC").unwrap_or_else(|_| "data/dtc.sqlite".into());
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
}

/// Fault text for (diagnostic address, code), via the primary-key index.
fn describe(db: &Connection, addr: u16, code: u32) -> Option<String> {
    db.query_row(
        "SELECT title_en FROM dtc WHERE addr=?1 AND code=?2",
        (i64::from(addr), i64::from(code)),
        |row| row.get(0),
    )
    .ok()
}

/// A live connection to the car, held between `connect` and `disconnect`.
enum DiagSession {
    Doip(DoipSession),
    Hsfz(hsfz::Session),
}

impl DiagSession {
    async fn open(host: &str, protocol: &str, target: u16) -> Result<Self, String> {
        match protocol {
            "hsfz" => {
                if target > 0xFF {
                    return Err(format!("hsfz targets are one byte, got 0x{target:04X}"));
                }
                hsfz::Session::connect(host, 0xF4, target as u8)
                    .await
                    .map(Self::Hsfz)
                    .map_err(|e| e.to_string())
            }
            "doip" => DoipSession::connect(host, 0x0E00, target)
                .await
                .map(Self::Doip)
                .map_err(|e| e.to_string()),
            other => Err(format!("unknown protocol: {other}")),
        }
    }
}

/// The one active session (Fake Car allows a single tester at a time).
#[derive(Default)]
struct SessionState {
    session: Option<DiagSession>,
}

#[derive(Default)]
struct AppState {
    conn: Mutex<SessionState>,
}

/// Vehicle identity derived from the VIN (ISO 3779 positions).
#[derive(Debug, Default, Serialize)]
struct VehicleInfo {
    vin: Option<String>,
    /// World manufacturer identifier, positions 1-3 (e.g. `WBA`).
    wmi: Option<String>,
    /// Vehicle descriptor section, positions 4-9.
    vds: Option<String>,
    /// Model year decoded from position 10 (A = 2010 … Y = 2030).
    year: Option<u16>,
    /// Assembly plant code, position 11.
    plant: Option<String>,
    /// Serial number, positions 12-17.
    serial: Option<String>,
    /// Gateway MAC from the HSFZ ident string, when present.
    mac: Option<String>,
}

impl VehicleInfo {
    fn from_vin(vin: Option<String>) -> Self {
        let (wmi, vds, year, plant, serial) = match vin.as_deref() {
            Some(v) if v.len() == 17 && v.is_ascii() => (
                Some(v[0..3].to_string()),
                Some(v[3..9].to_string()),
                decode_vin_year(v.as_bytes()[9]),
                Some(v[10..11].to_string()),
                Some(v[11..17].to_string()),
            ),
            _ => (None, None, None, None, None),
        };
        Self {
            vin,
            wmi,
            vds,
            year,
            plant,
            serial,
            mac: None,
        }
    }
}

/// ISO 3779 year codes: A = 2010 … Y = 2030 (I, O, Q, U, Z unused).
fn decode_vin_year(code: u8) -> Option<u16> {
    const YEARS: &[u8] = b"ABCDEFGHJKLMNPRSTVWXY";
    let idx = YEARS.iter().position(|&c| c == code)?;
    Some(2010 + idx as u16)
}

/// Pull an alphanumeric field out of an HSFZ ident string (`BMWVIN…`, `BMWMAC…`).
fn ident_field(ident: &str, marker: &str) -> Option<String> {
    let i = ident.find(marker)?;
    let rest = &ident[i + marker.len()..];
    let val: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    (!val.is_empty()).then_some(val)
}

/// Connect and identify the gateway; the session stays open until `disconnect`.
/// Returns the vehicle identity (VIN decoded from the gateway ident / DID 0xF190).
#[tauri::command]
async fn connect(
    state: State<'_, AppState>,
    host: String,
    protocol: String,
    target: u16,
) -> Result<VehicleInfo, String> {
    let mut session = DiagSession::open(&host, &protocol, target).await?;

    let mut info = match &mut session {
        DiagSession::Hsfz(s) => {
            let ident = s.ident().await.map_err(|e| e.to_string())?;
            let mut info = VehicleInfo::from_vin(ident_field(&ident, "BMWVIN"));
            info.mac = ident_field(&ident, "BMWMAC").or_else(|| ident_field(&ident, "MAC"));
            info
        }
        DiagSession::Doip(_) => VehicleInfo::from_vin(None),
    };

    // DoIP: read the standard VIN DID (0xF190) after routing activation.
    if let DiagSession::Doip(s) = &mut session {
        if let Ok(msg) = s.request(&uds::uds_read_did(0xF190)).await {
            info = VehicleInfo::from_vin(uds::parse_did_ascii(&msg.data, 0xF190));
        }
    }

    let mut guard = state.conn.lock().await;
    guard.session = Some(session);
    Ok(info)
}

/// Diagnostic addresses of the ECUs we scan, with their short names.
///
/// Drives both the scan and the "ECU" column. An address that isn't populated
/// on the car simply stays silent and is skipped.
const ECU_NAMES: &[(u8, &str)] = &[
    (0x00, "JBBF"), (0x01, "ACSM"), (0x02, "SZL"), (0x06, "TRSVC"),
    (0x0E, "SVT"), (0x10, "ZGW"), (0x12, "DME"), (0x13, "DME2"),
    (0x17, "EKPM"), (0x18, "EGS"), (0x19, "LMV"), (0x1C, "ICM"),
    (0x20, "RDC"), (0x21, "FRR"), (0x29, "DSC"), (0x2A, "EMF"),
    (0x35, "TBC"), (0x37, "AMP"), (0x3D, "HUD"), (0x40, "CAS"),
    (0x41, "TMS-L"), (0x42, "TMS-R"), (0x43, "LHM-L"), (0x44, "LHM-R"),
    (0x56, "FZD"), (0x5D, "KAFAS"), (0x5E, "GWS"), (0x60, "KOMBI"),
    (0x63, "HU"), (0x64, "PDC"), (0x67, "ZBE"), (0x6D, "SM-FA"),
    (0x6E, "SM-BF"), (0x72, "FRM"), (0x78, "IHKA"),
];

/// Short name for a diagnostic address, falling back to the address itself.
fn ecu_name(addr: u8) -> String {
    ECU_NAMES
        .iter()
        .find(|(a, _)| *a == addr)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| format!("0x{addr:02X}"))
}

/// How long to wait for one ECU before treating it as absent.
const SCAN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

/// Turn one module's raw DTC reply into [`Fault`]s.
fn parse_faults(addr: u8, data: &[u8], codes: Option<&Connection>) -> Vec<Fault> {
    uds::parse_dtc_records(data)
        .into_iter()
        .map(|d| Fault {
            code: d.code,
            status: d.status,
            description: codes.and_then(|db| describe(db, u16::from(addr), d.code)),
            ecu: ecu_name(addr),
            addr: u16::from(addr),
        })
        .collect()
}

/// Read DTCs (UDS `0x19 0x02`), tagging each fault with the ECU that
/// reported it. On HSFZ every known module is scanned in turn; addresses that
/// don't answer are skipped.
#[tauri::command]
async fn read_faults(state: State<'_, AppState>) -> Result<Vec<Fault>, String> {
    let mut guard = state.conn.lock().await;
    let session = guard
        .session
        .as_mut()
        .ok_or_else(|| "not connected — press Connect first".to_string())?;
    let codes = open_codes();
    let req = uds::uds_report_dtcs();

    match session {
        DiagSession::Hsfz(s) => {
            let mut faults = Vec::new();
            for &(addr, _) in ECU_NAMES {
                let Some(data) = s
                    .request_to_timeout(addr, &req, SCAN_TIMEOUT)
                    .await
                    .map_err(|e| e.to_string())?
                else {
                    continue; // nobody home at this address
                };
                faults.extend(parse_faults(addr, &data, codes.as_ref()));
            }
            Ok(faults)
        }
        // DoIP routing activation binds us to the single target we activated.
        DiagSession::Doip(s) => {
            let reply = s.request(&req).await.map_err(|e| e.to_string())?;
            let addr = (s.target_address() & 0xFF) as u8;
            Ok(parse_faults(addr, &reply.data, codes.as_ref()))
        }
    }
}

/// Close the session; only then can the UI return to the connect screen.
#[tauri::command]
async fn disconnect(state: State<'_, AppState>) -> Result<(), String> {
    state.conn.lock().await.session = None;
    Ok(())
}

#[derive(Serialize)]
struct FaultDocInfo {
    docnumber: Option<String>,
    infotype: Option<String>,
}

#[derive(Serialize)]
struct FaultDetails {
    title_en: String,
    /// Relevance of the fault (1 = relevant).
    relevance: Option<i64>,
    /// Safety-relevant flag.
    safety: bool,
    /// False-fault (Scheinfehler) marker, if set.
    false_fault: Option<String>,
    /// FKB fault-description texts (one per ECU variant, plain text).
    prose: Vec<String>,
    /// Documents linked to this fault (doc number + kind).
    docs: Vec<FaultDocInfo>,
}

/// Offline detail view for one fault: titles, flags, prose and doc links.
/// Works without a car — only needs `data/dtc.sqlite`.
#[tauri::command]
fn fault_details(target: u16, code: u32) -> Result<FaultDetails, String> {
    let addr = target & 0xFF;
    let db =
        open_codes().ok_or_else(|| "fault database not found (data/dtc.sqlite)".to_string())?;

    let (title_en, relevance, safety, false_fault) = db
        .query_row(
            "SELECT title_en, relevance, safety, scheinfehler \
             FROM dtc WHERE addr=?1 AND code=?2",
            (i64::from(addr), i64::from(code)),
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0) != 0,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .map_err(|_| format!("no entry for {code:06X} at address {addr:#04X}"))?;

    let docs = {
        let mut stmt = db
            .prepare(
                "SELECT docnumber, infotype FROM dtc_doc \
                 WHERE addr=?1 AND code=?2 ORDER BY docnumber",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map((i64::from(addr), i64::from(code)), |r| {
                Ok(FaultDocInfo {
                    docnumber: r.get(0)?,
                    infotype: r.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
    };

    let prose = {
        // One FKB text per ECU variant — near-identical wording.
        // Show a single representative; the doc chips list the variants.
        // `dtc_doc.body_id` points at the deduplicated row in `dtc_prose`.
        let mut stmt = db
            .prepare(
                "SELECT p.body FROM dtc_doc d \
                 JOIN dtc_prose p ON p.content = d.body_id \
                 WHERE d.addr=?1 AND d.code=?2 ORDER BY d.docnumber LIMIT 1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map((i64::from(addr), i64::from(code)), |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
    };

    Ok(FaultDetails {
        title_en,
        relevance,
        safety,
        false_fault,
        prose,
        docs,
    })
}

fn main() {
    tauri::Builder::default()
        .manage(AppState::default())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            connect,
            read_faults,
            disconnect,
            fault_details
        ])
        .run(tauri::generate_context!())
        .expect("error while running bmw-enet-app");
}
