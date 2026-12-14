use anyhow::{Context, bail};
use bmw_enet_core::Session;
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
    /// Tester address in hex (default 0x0E00 for doip, 0xF4 for bmw).
    #[arg(long, value_parser = parse_hex_u16)]
    tester: Option<u16>,
    /// Target address in hex (default 0x0001 for doip, 0xDF = broadcast for bmw).
    #[arg(long, value_parser = parse_hex_u16)]
    target: Option<u16>,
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
    fn resolve(&self) -> anyhow::Result<Resolved> {
        match self.protocol {
            Protocol::Doip => Ok(Resolved {
                host: self
                    .host
                    .clone()
                    .unwrap_or_else(|| "127.0.0.1:13400".to_string()),
                tester: self.tester.unwrap_or(0x0E00),
                target: self.target.unwrap_or(0x0001),
            }),
            Protocol::Hsfz => {
                let tester = self.tester.unwrap_or(0x00F4);
                let target = self.target.unwrap_or(hsfz::FUNCTIONAL_TARGET as u16);
                if tester > 0xFF || target > 0xFF {
                    bail!(
                        "--protocol hsfz uses 1-byte addresses (0x00-0xFF), got \
                         tester=0x{tester:04X} target=0x{target:04X}"
                    );
                }
                Ok(Resolved {
                    host: self
                        .host
                        .clone()
                        .unwrap_or_else(|| "127.0.0.1:6801".to_string()),
                    tester,
                    target,
                })
            }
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
        let r = conn.resolve()?;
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
    // Low byte of the target = ECU diagnostic address (0x12 = DME, …).
    let addr = conn.resolve()?.target & 0xFF;
    let codes = open_codes();

    let mut session = DiagSession::open(&conn).await?;
    let response = session.request(&uds::uds_report_dtcs()).await?;

    let records = uds::parse_dtc_records(&response);
    if records.is_empty() {
        println!("no DTCs reported");
        return Ok(());
    }

    for r in records {
        let hex = format!("{:06X}", r.code);
        let title = codes.as_ref().and_then(|c| {
            c.query_row(
                "SELECT title_en FROM dtc WHERE addr=?1 AND code=?2",
                (i64::from(addr), i64::from(r.code)),
                |row| row.get::<_, String>(0),
            )
            .ok()
        });
        match title {
            Some(t) => println!("{hex} ({}) — {t}", status_label(r.status)),
            None => println!("{hex} ({})", status_label(r.status)),
        }
    }
    Ok(())
}

/// Fault texts from a local ISTA extract (`data/dtc.sqlite`, see
/// `scripts/build-dtc-db.sh`). Missing file = raw codes only.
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

fn parse_hex_u16(s: &str) -> Result<u16, std::num::ParseIntError> {
    u16::from_str_radix(strip_hex_prefix(s), 16)
}

fn parse_hex_u8(s: &str) -> Result<u8, std::num::ParseIntError> {
    u8::from_str_radix(strip_hex_prefix(s), 16)
}
