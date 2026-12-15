use anyhow::Context;
use bmw_enet_core::Session;
use bmw_enet_core::ecu::{ECU_NAMES, SCAN_TIMEOUT, ecu_name};
use bmw_enet_core::hsfz;
use bmw_enet_core::uds;
use bytes::Bytes;
use clap::{Args, Parser, Subcommand, ValueEnum};
use tokio::time::{Duration, sleep};

#[derive(Parser)]
#[command(
    name = "cli",
    about = "BMW - OBD/UDS diagnostics over DoIP/HSFZ (ENET)"
)]
struct Cli {
    /// Enable debug logging (or set RUST_LOG).
    #[arg(long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Connect and perform routing activation, then print the result.
    Routing(Conn),
    /// Poll a live OBD-II PID.
    Live(LiveArgs),
    /// Read diagnostic trouble codes (UDS 0x19).
    ReadDtc(Conn),
}

/// Connection options shared by diagnostic commands.
#[derive(Args, Clone)]
struct Conn {
    /// Entity address as host:port (default 127.0.0.1:13400, or :6801 with --protocol).
    #[arg(long)]
    host: Option<String>,
    /// Wire protocol to speak.
    #[arg(long, value_enum, default_value = "doip")]
    protocol: Protocol,
}

/// The wire protocol spoken to the entity.
#[derive(Clone, Copy, ValueEnum)]
enum Protocol {
    /// ISO 13400 DoIP: routing activation, 2-byte addresses.
    Doip,
    /// Gateway framing on TCP 6801:  1-byte addresses.
    Hsfz,
}

/// Resolved connection options for one protocol.
struct Resolved {
    host: String,
    tester: u16,
    target: u16,
}

impl Conn {
    /// Addresses and defaults are picked by the protocol — there is nothing
    /// to configure per-protocol in normal use.
    fn resolve(&self) -> Resolved {
        match self.protocol {
            Protocol::Doip => Resolved {
                host: self
                    .host
                    .clone()
                    .unwrap_or_else(|| "127.0.0.1:13400".to_string()),
                tester: 0x0E00,
                target: 0x0001,
            },
            Protocol::Hsfz => Resolved {
                host: self
                    .host
                    .clone()
                    .unwrap_or_else(|| "127.0.0.1:6801".to_string()),
                tester: 0x00F4,
                target: hsfz::FUNCTIONAL_TARGET as u16,
            },
        }
    }
}

/// A connected session, in whichever protocol the caller asked for.
enum DiagSession {
    Doip(Session),
    Hsfz(hsfz::Session),
}

impl DiagSession {
    async fn open(conn: &Conn) -> anyhow::Result<Self> {
        let r = conn.resolve();
        match conn.protocol {
            Protocol::Doip => {
                let session = Session::connect(&r.host, r.tester, r.target)
                    .await
                    .with_context(|| format!("connecting to {}", r.host))?;
                Ok(Self::Doip(session))
            }
            Protocol::Hsfz => {
                let session = hsfz::Session::connect(&r.host, r.tester as u8, r.target as u8)
                    .await
                    .with_context(|| format!("connecting to {}", r.host))?;
                Ok(Self::Hsfz(session))
            }
        }
    }

    /// Send a UDS request and return the UDS payload of the response.
    async fn request(&mut self, uds: &[u8]) -> anyhow::Result<Bytes> {
        match self {
            Self::Doip(session) => Ok(session.request(uds).await?.data),
            Self::Hsfz(session) => Ok(session.request(uds).await?),
        }
    }
}

#[derive(Args)]
struct LiveArgs {
    #[command(flatten)]
    conn: Conn,
    /// PID to poll in hex (default 0x0C = engine RPM).
    #[arg(long, default_value = "0x0C", value_parser = parse_hex_u8)]
    pid: u8,
    /// Number of samples to take.
    #[arg(long, default_value_t = 10)]
    count: u32,
    /// Delay between samples, in milliseconds.
    #[arg(long, default_value_t = 500)]
    interval_ms: u64,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_tracing(cli.verbose);

    match cli.command {
        Command::Routing(conn) => run_routing(conn).await,
        Command::Live(args) => run_live(args).await,
        Command::ReadDtc(conn) => run_read_dtc(conn).await,
    }
}

async fn run_routing(conn: Conn) -> anyhow::Result<()> {
    match DiagSession::open(&conn).await? {
        DiagSession::Doip(session) => println!(
            "routing activated: tester=0x{:04X} target=0x{:04X}",
            session.tester_address(),
            session.target_address()
        ),
        DiagSession::Hsfz(mut session) => {
            let ident = session.ident().await?;
            println!(
                "gateway: {ident} (tester=0x{:02X} target=0x{:02X})",
                session.source_address(),
                session.target_address()
            );
        }
    }
    Ok(())
}

async fn run_live(args: LiveArgs) -> anyhow::Result<()> {
    let mut session = DiagSession::open(&args.conn).await?;
    let request = uds::obd_read_pid(args.pid);

    for i in 0..args.count {
        let response = session.request(&request).await?;
        print_pid(args.pid, &response);

        if i + 1 < args.count {
            sleep(Duration::from_millis(args.interval_ms)).await;
        }
    }
    Ok(())
}

async fn run_read_dtc(conn: Conn) -> anyhow::Result<()> {
    let codes = open_codes();
    let req = uds::uds_report_dtcs();
    let mut printed = 0;

    match DiagSession::open(&conn).await? {
        // DoIP routing activation binds us to the single target we activated.
        DiagSession::Doip(mut session) => {
            let response = session.request(&req).await?;
            let addr = (session.target_address() & 0xFF) as u8;
            printed += print_dtcs(addr, &response.data, codes.as_ref());
        }
        // HSFZ: ask every known ECU in turn; absent ones stay silent.
        DiagSession::Hsfz(mut session) => {
            for &(addr, _) in ECU_NAMES {
                let Some(response) = session.request_to_timeout(addr, &req, SCAN_TIMEOUT).await?
                else {
                    continue; // nobody home at this address
                };
                printed += print_dtcs(addr, &response, codes.as_ref());
            }
        }
    }

    if printed == 0 {
        println!("no DTCs reported");
    }
    Ok(())
}

/// Print one module's DTC records, tagged with its ECU name. Returns how
/// many were printed.
fn print_dtcs(addr: u8, response: &[u8], codes: Option<&rusqlite::Connection>) -> usize {
    let records = uds::parse_dtc_records(response);
    let ecu = ecu_name(addr);
    for r in &records {
        let hex = format!("{:06X}", r.code);
        let title = codes.and_then(|db| {
            db.query_row(
                "SELECT title_en FROM dtc WHERE addr=?1 AND code=?2",
                (i64::from(addr), i64::from(r.code)),
                |row| row.get::<_, String>(0),
            )
            .ok()
        });
        match title {
            Some(t) => println!("{ecu} {hex} ({}) — {t}", status_label(r.status)),
            None => println!("{ecu} {hex} ({})", status_label(r.status)),
        }
    }
    records.len()
}

/// Fault texts from a local extract (`data/dtc.sqlite`).
/// Missing file = raw codes only.
fn open_codes() -> Option<rusqlite::Connection> {
    let path = std::env::var("BMW_ENET_DTC").unwrap_or_else(|_| "data/dtc.sqlite".into());
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
}

/// UDS status byte as human flags: `present` = bit0, `pending` = bit2, `stored` = bit3.
fn status_label(status: u8) -> String {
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
        format!("0x{status:02X}")
    } else {
        format!("{}, 0x{status:02X}", bits.join("+"))
    }
}

fn print_pid(pid: u8, data: &[u8]) {
    if pid == 0x0C {
        if let Some(rpm) = uds::parse_rpm(data) {
            println!("RPM: {rpm:.0}");
            return;
        }
    }
    println!("PID 0x{pid:02X}: {data:02X?}");
}

fn init_tracing(verbose: bool) {
    let default = if verbose { "debug" } else { "info" };
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| default.to_string());
    let env_filter = tracing_subscriber::EnvFilter::new(filter);
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(false)
        .init();
}

fn strip_hex_prefix(s: &str) -> &str {
    s.strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s)
}

fn parse_hex_u8(s: &str) -> Result<u8, std::num::ParseIntError> {
    u8::from_str_radix(strip_hex_prefix(s), 16)
}
