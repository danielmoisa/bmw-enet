#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bmw_enet_core::Session as DoipSession;
use bmw_enet_core::hsfz;
use bmw_enet_core::uds;
use serde::Serialize;

/// One fault as the module reports it: 3-byte code plus status byte.
#[derive(Debug, Serialize)]
struct Fault {
    /// Raw code as three bytes, e.g. `0x101410`.
    code: u32,
    /// UDS status byte: bit0 = present now, bit3 = stored, bit2 = pending.
    status: u8,
}

/// Read DTCs from one module (UDS `0x19 0x02`).
#[tauri::command]
async fn read_faults(host: String, protocol: String, target: u16) -> Result<Vec<Fault>, String> {
    let request = uds::uds_report_dtcs();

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
        })
        .collect())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![read_faults])
        .run(tauri::generate_context!())
        .expect("error while running bmw-enet-app");
}
