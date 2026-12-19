//! bmw-enet desktop app — a GPUI UI over the read-only diagnostics core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

use std::sync::Arc;

use bmw_enet_core::Session as DoipSession;
use bmw_enet_core::ecu::{ECU_NAMES, SCAN_TIMEOUT, ecu_name};
use bmw_enet_core::{hsfz, uds};
use rusqlite::{Connection, OpenFlags};
use tokio::{runtime::Runtime, sync::Mutex};

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{ThemeRegistry, TitleBar};
use gpui_kit::*;

const SQLITE_DB_DATA: &str = "data/dtc.sqlite";
const THEME_JSON: &str = include_str!("themes/ayu.json");
const DARK_THEME_NAME: &str = "Ayu Dark";

/// One fault as the ECU reports it: 3-byte code, status, and origin.
#[derive(Clone, Debug)]
pub struct Fault {
    pub code: u32,
    pub status: u8,
    pub description: Option<String>,
    pub ecu: String,
    pub addr: u16,
}

/// Open the fault-text DB read-only.
/// Missing file = raw codes only.
fn open_codes() -> Option<Connection> {
    let path = std::env::var("BMW_ENET_DTC").unwrap_or_else(|_| SQLITE_DB_DATA.into());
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

/// Offline detail view for one fault: flags, prose and doc links.
pub struct FaultDetails {
    pub relevance: Option<i64>,
    pub safety: bool,
    pub false_fault: Option<String>,
    pub prose: Vec<String>,
    pub docs: Vec<String>,
}

/// Offline detail view for one fault.
pub fn fault_details(target: u16, code: u32) -> Result<FaultDetails, String> {
    let addr = target & 0xFF;
    let db =
        open_codes().ok_or_else(|| format!("fault database not found ({})", SQLITE_DB_DATA))?;

    let (relevance, safety, false_fault) = db
        .query_row(
            "SELECT relevance, safety, scheinfehler FROM dtc WHERE addr=?1 AND code=?2",
            (i64::from(addr), i64::from(code)),
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<i64>>(1)?.unwrap_or(0) != 0,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .map_err(|_| format!("no entry for {code:06X} at address {addr:#04X}"))?;

    let docs = {
        let mut stmt = db
            .prepare("SELECT docnumber FROM dtc_doc WHERE addr=?1 AND code=?2 ORDER BY docnumber")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map((i64::from(addr), i64::from(code)), |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };

    // One FKB text per ECU variant — near-identical wording; show one.
    // `dtc_doc.body_id` points at the deduplicated row in `dtc_prose`.
    let prose = {
        let mut stmt = db
            .prepare(
                "SELECT p.body FROM dtc_doc d \
                 JOIN dtc_prose p ON p.content = d.body_id \
                 WHERE d.addr=?1 AND d.code=?2 ORDER BY d.docnumber LIMIT 1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map((i64::from(addr), i64::from(code)), |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };

    Ok(FaultDetails {
        relevance,
        safety,
        false_fault,
        prose,
        docs,
    })
}

/// A live connection to the car, held between connect and disconnect.
pub enum DiagSession {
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

/// Everything the UI shares with the tokio-side diagnostic tasks.
pub struct Shared {
    /// The one active session (Fake Car allows a single tester at a time).
    pub session: Mutex<Option<DiagSession>>,
    /// Runs the core's tokio-based I/O — GPUI's executor cannot poll it.
    pub rt: Runtime,
}

/// Vehicle identity derived from the VIN (ISO 3779 positions).
#[derive(Debug, Default)]
pub struct VehicleInfo {
    pub vin: Option<String>,
    /// Model year decoded from VIN position 10 (A = 2010 … Y = 2030).
    pub year: Option<u16>,
    /// Gateway MAC from the HSFZ ident string, when present.
    pub mac: Option<String>,
}

impl VehicleInfo {
    fn from_vin(vin: Option<String>) -> Self {
        let year = vin
            .as_deref()
            .filter(|v| v.len() == 17 && v.is_ascii())
            .and_then(|v| decode_vin_year(v.as_bytes()[9]));
        Self {
            vin,
            year,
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
    let val: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (!val.is_empty()).then_some(val)
}

/// Connect and identify the gateway; the session stays open until disconnect.
/// Returns the vehicle identity (VIN decoded from the gateway ident / DID 0xF190).
pub async fn op_connect(
    shared: Arc<Shared>,
    host: String,
    protocol: &'static str,
    target: u16,
) -> Result<VehicleInfo, String> {
    let mut session = DiagSession::open(&host, protocol, target).await?;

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
    if let DiagSession::Doip(s) = &mut session
        && let Ok(msg) = s.request(&uds::uds_read_did(0xF190)).await
    {
        info = VehicleInfo::from_vin(uds::parse_did_ascii(&msg.data, 0xF190));
    }

    *shared.session.lock().await = Some(session);
    Ok(info)
}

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
/// reported it.
pub async fn op_read_faults(shared: Arc<Shared>) -> Result<Vec<Fault>, String> {
    let mut guard = shared.session.lock().await;
    let session = guard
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
                    continue;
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
pub async fn op_disconnect(shared: Arc<Shared>) {
    shared.session.lock().await.take();
}

/// Parse a hex target like `0x12` or `12` (range 0–0xFFFF).
pub fn parse_target(value: &str) -> Result<u16, String> {
    let text = value.trim();
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u16::from_str_radix(hex, 16).map_err(|_| format!("bad target: \"{value}\" (hex like 0x12)"))
}

/// Six uppercase hex digits, e.g. `101410`.
pub fn code_hex(code: u32) -> String {
    format!("{code:06X}")
}

/// Human-readable UDS status: the set bits joined, or the raw byte.
pub fn status_label(status: u8) -> String {
    let mut bits = Vec::new();
    if status & 0x01 != 0 {
        bits.push("present");
    }
    if status & 0x04 != 0 {
        bits.push("pending");
    }
    if status & 0x08 != 0 {
        bits.push("stored");
    }
    if bits.is_empty() {
        format!("0x{status:02x}")
    } else {
        bits.join(" + ")
    }
}

fn main() {
    let shared = Arc::new(Shared {
        session: Mutex::new(None),
        rt: Runtime::new().expect("tokio runtime"),
    });

    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        ThemeRegistry::global_mut(cx)
            .load_themes_from_str(THEME_JSON)
            .expect("bundled theme");
        if let Some(theme) = ThemeRegistry::global(cx)
            .themes()
            .get(DARK_THEME_NAME)
            .cloned()
        {
            Theme::update(cx, |current| current.apply_config(&theme));
        } else {
            Theme::change(ThemeMode::Dark, None, cx);
        }

        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("bmw-enet".into()),
                ..TitleBar::title_bar_options()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1040.), px(720.)),
                cx,
            ))),
            window_decorations: Some(WindowDecorations::Client),
            ..TitleBar::window_options()
        };
        open_window(options, cx, {
            let shared = shared.clone();
            move |window, cx| cx.new(|cx| ui::AppModel::new(shared.clone(), window, cx))
        })
        .detach_and_log_err(cx);
    });
}
