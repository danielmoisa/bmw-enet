#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bmw_enet_core::Session as DoipSession;
use bmw_enet_core::hsfz;
use bmw_enet_core::uds;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use tauri::State;
use tokio::sync::Mutex;

/// One fault as the module reports it: 3-byte code plus status byte.
#[derive(Debug, Serialize)]
struct Fault {
    /// Raw code as three bytes, e.g. `0x101410`.
    code: u32,
    /// UDS status byte: bit0 = present now, bit3 = stored, bit2 = pending.
    status: u8,
    /// ISTA fault text for this code at this ECU, when `data/dtc.sqlite` exists.
    description: Option<String>,
}

/// Open the fault-text DB read-only (`data/dtc.sqlite`, see
/// `scripts/build-dtc-db.sh`). Missing file = raw codes only.
fn open_codes() -> Option<Connection> {
    let path = std::env::var("BMW_ENET_DTC").unwrap_or_else(|_| "data/dtc.sqlite".into());
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
}

/// ISTA fault text for (diagnostic address, code), via the primary-key index.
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

    async fn request(&mut self, request: &[u8]) -> Result<Vec<u8>, String> {
        match self {
            Self::Doip(s) => s
                .request(request)
                .await
                .map(|m| m.data.to_vec())
                .map_err(|e| e.to_string()),
            Self::Hsfz(s) => s
                .request(request)
                .await
                .map(|b| b.to_vec())
                .map_err(|e| e.to_string()),
        }
    }
}

/// The one active session (Fake Car allows a single tester at a time).
#[derive(Default)]
struct SessionState {
    session: Option<DiagSession>,
    /// ECU diagnostic address of the connected target (low byte), for lookups.
    addr: u16,
}

#[derive(Default)]
struct AppState {
    conn: Mutex<SessionState>,
}

/// Connect and identify the gateway; the session stays open until `disconnect`.
#[tauri::command]
async fn connect(
    state: State<'_, AppState>,
    host: String,
    protocol: String,
    target: u16,
) -> Result<String, String> {
    let mut session = DiagSession::open(&host, &protocol, target).await?;
    let info = match &mut session {
        DiagSession::Doip(s) => format!(
            "routing activated: tester=0x{:04X} target=0x{:04X}",
            s.tester_address(),
            s.target_address()
        ),
        DiagSession::Hsfz(s) => {
            let ident = s.ident().await.map_err(|e| e.to_string())?;
            format!("gateway: {ident}")
        }
    };

    let mut guard = state.conn.lock().await;
    guard.session = Some(session);
    guard.addr = target & 0xFF;
    Ok(info)
}

/// Read DTCs from the connected module (UDS `0x19 0x02`).
#[tauri::command]
async fn read_faults(state: State<'_, AppState>) -> Result<Vec<Fault>, String> {
    let mut guard = state.conn.lock().await;
    let addr = guard.addr;
    let session = guard
        .session
        .as_mut()
        .ok_or_else(|| "not connected — press Connect first".to_string())?;
    let codes = open_codes();

    let data = session.request(&uds::uds_report_dtcs()).await?;

    Ok(uds::parse_dtc_records(&data)
        .into_iter()
        .map(|d| Fault {
            code: d.code,
            status: d.status,
            description: codes.as_ref().and_then(|db| describe(db, addr, d.code)),
        })
        .collect())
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
    title_de: Option<String>,
    /// ISTA relevance of the fault (1 = relevant).
    relevance: Option<i64>,
    /// Safety-relevant flag from ISTA.
    safety: bool,
    /// ISTA false-fault (Scheinfehler) marker, if set.
    false_fault: Option<String>,
    /// ISTA FKB fault-description texts (one per ECU variant, plain text).
    prose: Vec<String>,
    /// ISTA documents linked to this fault (doc number + kind).
    docs: Vec<FaultDocInfo>,
}

/// Offline detail view for one fault: titles, flags, ISTA prose and doc links.
/// Works without a car — only needs `data/dtc.sqlite`.
#[tauri::command]
fn fault_details(target: u16, code: u32) -> Result<FaultDetails, String> {
    let addr = target & 0xFF;
    let db =
        open_codes().ok_or_else(|| "fault database not found (data/dtc.sqlite)".to_string())?;

    let (title_en, title_de, relevance, safety, false_fault) = db
        .query_row(
            "SELECT title_en, title_de, relevance, safety, scheinfehler \
             FROM dtc WHERE addr=?1 AND code=?2",
            (i64::from(addr), i64::from(code)),
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0,
                    r.get::<_, Option<String>>(4)?,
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
        // ISTA stores one FKB text per ECU variant — near-identical wording.
        // Show a single representative; the doc chips list the variants.
        let mut stmt = db
            .prepare(
                "SELECT p.body FROM dtc_doc d \
                 JOIN dtc_prose p ON p.content = d.content \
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
        title_de,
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
