mod mock;

use anyhow::{Context, bail};
use bmw_enet_core::Session;
use bmw_enet_core::hsfz;
use bmw_enet_core::uds;
use bytes::Bytes;
use clap::{Args, Parser, Subcommand, ValueEnum};
use tokio::time::{Duration, sleep};

#[derive(Parser)]
#[command(name = "cli", about = "Read-only OBD/UDS diagnostics over DoIP (ENET)")]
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
    /// Run a local mock DoIP server (no car required).
    MockServer(MockArgs),
}

/// Connection options shared by diagnostic commands.
#[derive(Args, Clone)]
struct Conn {
    /// Entity address as host:port (default 127.0.0.1:13400, or :6801 with --proto bmw).
    #[arg(long)]
    host: Option<String>,
    /// Wire protocol to speak.
    #[arg(long, value_enum, default_value = "doip")]
    proto: Proto,
    /// Tester address in hex (default 0x0E00 for doip, 0x00 for bmw).
    #[arg(long, value_parser = parse_hex_u16)]
    tester: Option<u16>,
    /// Target address in hex (default 0x0001 for doip, 0xDF = broadcast for bmw).
    #[arg(long, value_parser = parse_hex_u16)]
    target: Option<u16>,
}

/// The wire protocol spoken to the entity.
#[derive(Clone, Copy, ValueEnum)]
enum Proto {
    /// ISO 13400 DoIP: real ENET/ISTA gear, routing activation, 2-byte addresses.
    Doip,
    /// BMW gateway framing on TCP 6801: E-Sys "gateway URL", Fake Car, 1-byte addresses.
    Bmw,
}

/// Resolved connection options for one protocol.
struct Resolved {
    host: String,
    tester: u16,
    target: u16,
}

impl Conn {
    fn resolve(&self) -> anyhow::Result<Resolved> {
        match self.proto {
            Proto::Doip => Ok(Resolved {
                host: self
                    .host
                    .clone()
                    .unwrap_or_else(|| "127.0.0.1:13400".to_string()),
                tester: self.tester.unwrap_or(0x0E00),
                target: self.target.unwrap_or(0x0001),
            }),
            Proto::Bmw => {
                let tester = self.tester.unwrap_or(0x0000);
                let target = self.target.unwrap_or(hsfz::FUNCTIONAL_TARGET as u16);
                if tester > 0xFF || target > 0xFF {
                    bail!(
                        "--proto bmw uses 1-byte addresses (0x00-0xFF), got \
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
    Bmw(hsfz::Session),
}

impl DiagSession {
    async fn open(conn: &Conn) -> anyhow::Result<Self> {
        let r = conn.resolve()?;
        match conn.proto {
            Proto::Doip => {
                let session = Session::connect(&r.host, r.tester, r.target)
                    .await
                    .with_context(|| format!("connecting to {}", r.host))?;
                Ok(Self::Doip(session))
            }
            Proto::Bmw => {
                let session = hsfz::Session::connect(&r.host, r.tester as u8, r.target as u8)
                    .await
                    .with_context(|| format!("connecting to {}", r.host))?;
                Ok(Self::Bmw(session))
            }
        }
    }

    /// Send a UDS request and return the UDS payload of the response.
    async fn request(&mut self, uds: &[u8]) -> anyhow::Result<Bytes> {
        match self {
            Self::Doip(session) => Ok(session.request(uds).await?.data),
            Self::Bmw(session) => Ok(session.request(uds).await?),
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

#[derive(Args)]
struct MockArgs {
    /// Address to bind the mock server to.
    #[arg(long, default_value = "127.0.0.1:13400")]
    bind: String,
    /// Tester logical address to hand back on routing activation.
    #[arg(long, default_value = "0x0E00", value_parser = parse_hex_u16)]
    tester: u16,
    /// Entity logical address to advertise.
    #[arg(long, default_value = "0x0001", value_parser = parse_hex_u16)]
    target: u16,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_tracing(cli.verbose);

    match cli.command {
        Command::Routing(conn) => run_routing(conn).await,
        Command::Live(args) => run_live(args).await,
        Command::ReadDtc(conn) => run_read_dtc(conn).await,
        Command::MockServer(args) => mock::run(&args.bind, args.tester, args.target).await,
    }
}

async fn run_routing(conn: Conn) -> anyhow::Result<()> {
    match DiagSession::open(&conn).await? {
        DiagSession::Doip(session) => println!(
            "routing activated: tester=0x{:04X} target=0x{:04X}",
            session.tester_address(),
            session.target_address()
        ),
        DiagSession::Bmw(mut session) => {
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
    let mut session = DiagSession::open(&conn).await?;
    let response = session.request(&uds::uds_report_dtcs()).await?;

    let dtcs = uds::parse_dtcs(&response);
    if dtcs.is_empty() {
        println!("no DTCs reported");
    } else {
        for dtc in dtcs {
            println!("{} (status 0x{:02X})", dtc.code, dtc.status);
        }
    }
    Ok(())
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
