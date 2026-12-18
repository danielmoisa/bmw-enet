# bmw-enet

BMW - OBD/UDS diagnostics over Ethernet for BMW F/G-series cars.

> **⚠️ Disclaimer**
> Development in progress. **Do not use against a real car** — it can damage the ECU.
> Test against a simulator such as [kdrcoding/fake-car](https://github.com/kdrcoding/fake-car) instead.

## Protocols

BMW used its own protocol before the industry standardized on ISO 13400, so the
protocol depends on the car's era:

| Era | Series | Protocol | Port |
| --- | --- | --- | --- |
| Older (~2008–2016) | E-series late, F-series (F10, F30, F80, F15, MINI F56…) | HSFZ (`--protocol hsfz`) | TCP 6801 |
| Newer (~2016+) | G/i-series (G20, G30, G80, G05…) | DoIP (`--protocol doip`) | TCP 13400 |

Older cars only speak HSFZ, newer cars speak the ISO standard, and cars in the
transition period may support both. The dealer tooling doesn't make you choose —
it searches both ports and connects to whatever answers.

- `--protocol doip` (default) — ISO 13400: routing activation, 2-byte addresses, port 13400
- `--protocol hsfz` — HSFZ: connect and go, 1-byte addresses, port 6801

## Build

```bash
cargo build --workspace
cargo test --workspace
```

The UI app is pure Rust (GPUI). On Debian/Ubuntu
it needs a few system libraries to build:

```bash
sudo apt install libxkbcommon-x11-dev libx11-xcb-dev libudev-dev libasound2-dev
```

## Usage

```bash
# Identify the gateway (HSFZ)
cargo run -p bmw-enet-cli -- routing --protocol hsfz --host 172.25.224.1:6801

# Poll live OBD-II PIDs
cargo run -p bmw-enet-cli -- live --protocol hsfz --host 172.25.224.1:6801

# Read diagnostic trouble codes from every module on the bus
cargo run -p bmw-enet-cli -- read-dtc --protocol hsfz --host 172.25.224.1:6801

# ISO 13400 DoIP (default protocol, port 13400)
cargo run -p bmw-enet-cli -- routing --host 127.0.0.1:13400
```

`--host` defaults to `127.0.0.1:13400` for `doip` and `127.0.0.1:6801` for `hsfz`. 

## Run the UI app

```bash
cargo run -q -p bmw-enet-app
```

### Commands

| Command | Description |
| --- | --- |
| `routing` | Connect and identify the gateway (DoIP: routing activation; HSFZ: ident request) |
| `live` | Poll an OBD-II PID (`--pid 0x0C` = RPM, `--count`, `--interval-ms`) |
| `read-dtc` | Read DTCs (UDS `0x19 0x02`) — HSFZ scans every known ECU |

Global flags: `--verbose` (debug logging, or set `RUST_LOG`), `--protocol doip|hsfz`,
`--host`. Tester/target addresses are picked automatically from the protocol.
