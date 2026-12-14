#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bmw_enet_core::Session as DoipSession;
use bmw_enet_core::hsfz;
use bmw_enet_core::uds;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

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

/// Connect and identify the gateway: HSFZ ident string or DoIP routing activation.
#[tauri::command]
async fn connect(host: String, protocol: String, target: u16) -> Result<String, String> {
    match protocol.as_str() {
        "hsfz" => {
            if target > 0xFF {
                return Err(format!("hsfz targets are one byte, got 0x{target:04X}"));
            }
            let mut session = hsfz::Session::connect(&host, 0xF4, target as u8)
                .await
                .map_err(|e| e.to_string())?;
            let ident = session.ident().await.map_err(|e| e.to_string())?;
            Ok(format!("gateway: {ident}"))
        }
        "doip" => {
            let session = DoipSession::connect(&host, 0x0E00, target)
                .await
                .map_err(|e| e.to_string())?;
            Ok(format!(
                "routing activated: tester=0x{:04X} target=0x{:04X}",
                session.tester_address(),
                session.target_address()
            ))
        }
        other => Err(format!("unknown protocol: {other}")),
    }
}

/// Read DTCs from one module (UDS `0x19 0x02`).
#[tauri::command]
async fn read_faults(host: String, protocol: String, target: u16) -> Result<Vec<Fault>, String> {
    let request = uds::uds_report_dtcs();
    // Low byte of the target = ECU diagnostic address (0x12 = DME, …).
    let addr = target & 0xFF;
    let codes = open_codes();

    let data = match protocol.as_str() {
        "hsfz" => {
            if target > 0xFF {
                return Err(format!("hsfz targets are one byte, got 0x{target:04X}"));
            }
            let mut session = hsfz::Session::connect(&host, 0xF4, target as u8)
                .await
                .map_err(|e| e.to_string())?;
            session.request(&request).await.map_err(|e| e.to_string())?
        }
        "doip" => {
            let mut session = DoipSession::connect(&host, 0x0E00, target)
                .await
                .map_err(|e| e.to_string())?;
            session
                .request(&request)
                .await
                .map_err(|e| e.to_string())?
                .data
        }
        other => return Err(format!("unknown protocol: {other}")),
    };

    Ok(uds::parse_dtc_records(&data)
        .into_iter()
        .map(|d| Fault {
            code: d.code,
            status: d.status,
            description: codes.as_ref().and_then(|db| describe(db, addr, d.code)),
        })
        .collect())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![connect, read_faults])
        .run(tauri::generate_context!())
        .expect("error while running bmw-enet-app");
}
