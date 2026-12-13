mod mock;

use anyhow::Context;
use bmw_enet_core::Session;
use bmw_enet_core::uds;
use clap::{Args, Parser, Subcommand};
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
    /// DoIP entity address as host:port.
    #[arg(long, default_value = "127.0.0.1:13400")]
    host: String,
    /// Tester logical address.
    #[arg(long, default_value = "0x0E00", value_parser = parse_hex_u16)]
    tester: u16,
    /// Target (ECU/gateway) logical address.
    #[arg(long, default_value = "0x0001", value_parser = parse_hex_u16)]
    target: u16,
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
    let session = Session::connect(&conn.host, conn.tester, conn.target)
        .await
        .with_context(|| format!("connecting to {}", conn.host))?;

    println!(
        "routing activated: tester=0x{:04X} target=0x{:04X}",
        session.tester_address(),
        session.target_address()
    );
    Ok(())
}

async fn run_live(args: LiveArgs) -> anyhow::Result<()> {
    let mut session = Session::connect(&args.conn.host, args.conn.tester, args.conn.target).await?;
    let request = uds::obd_read_pid(args.pid);

    for i in 0..args.count {
        let response = session.request(&request).await?;
        print_pid(args.pid, &response.data);

        if i + 1 < args.count {
            sleep(Duration::from_millis(args.interval_ms)).await;
        }
    }
    Ok(())
}

async fn run_read_dtc(conn: Conn) -> anyhow::Result<()> {
    let mut session = Session::connect(&conn.host, conn.tester, conn.target).await?;
    let response = session.request(&uds::uds_report_dtcs()).await?;

    let dtcs = uds::parse_dtcs(&response.data);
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
