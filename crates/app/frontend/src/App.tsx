import {
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";

/** One fault as reported by `read_faults`. */
interface Fault {
  /** Raw 3-byte code, e.g. 0x101410. */
  code: number;
  /** UDS status byte: bit0 present, bit2 pending, bit3 stored. */
  status: number;
  /** ISTA fault text, null when data/dtc.sqlite is absent. */
  description: string | null;
}

type Invoke = <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;

interface TauriWindow {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  startDragging(): Promise<void>;
}

const tauri = (
  window as unknown as {
    __TAURI__: {
      core: { invoke: Invoke };
      window: { getCurrentWindow(): TauriWindow };
    };
  }
).__TAURI__;

const invoke = tauri.core.invoke;
const appWindow = tauri.window.getCurrentWindow();

const DEFAULT_STATUS = "enter connection details and press Connect";

function parseTarget(value: string): number {
  const text = value.trim();
  const n = text.toLowerCase().startsWith("0x")
    ? parseInt(text.slice(2), 16)
    : parseInt(text, 16);
  if (Number.isNaN(n) || n < 0 || n > 0xffff) {
    throw new Error(`bad target: "${value}" (hex like 0x12)`);
  }
  return n;
}

function codeHex(code: number): string {
  return code.toString(16).toUpperCase().padStart(6, "0");
}

function statusLabel(status: number): string {
  const bits: string[] = [];
  if (status & 0x01) bits.push("present");
  if (status & 0x04) bits.push("pending");
  if (status & 0x08) bits.push("stored");
  return bits.length
    ? bits.join(" + ")
    : `0x${status.toString(16).padStart(2, "0")}`;
}

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export default function App() {
  // Screen 1: connect · Screen 2: faults (descriptions from data/dtc.sqlite).
  // The only way back to screen 1 is Disconnect — the session must end first.
  const [screen, setScreen] = useState<"connect" | "faults">("connect");
  const [host, setHost] = useState("172.25.224.1:6801");
  const [protocol, setProtocol] = useState("hsfz");
  const [target, setTarget] = useState("0x12");
  const [status, setStatus] = useState(DEFAULT_STATUS);
  const [isError, setIsError] = useState(false);
  const [busy, setBusy] = useState(false);
  const [faults, setFaults] = useState<Fault[]>([]);

  async function connect(): Promise<void> {
    setBusy(true);
    setIsError(false);
    try {
      const targetNum = parseTarget(target);
      const info = await invoke<string>("connect", {
        host: host.trim(),
        protocol,
        target: targetNum,
      });
      setStatus(info);
      setScreen("faults");
      await loadFaults();
    } catch (e) {
      setStatus(`error: ${errText(e)}`);
      setIsError(true);
    } finally {
      setBusy(false);
    }
  }

  async function loadFaults(): Promise<void> {
    setBusy(true);
    setIsError(false);
    try {
      const list = await invoke<Fault[]>("read_faults");
      setFaults(list);
      setStatus(
        list.length === 0
          ? "no DTCs reported by this module"
          : `${list.length} fault(s) from target ${target.toUpperCase()}`,
      );
    } catch (e) {
      setStatus(`error: ${errText(e)}`);
      setIsError(true);
    } finally {
      setBusy(false);
    }
  }

  async function disconnect(): Promise<void> {
    await invoke("disconnect");
    // Leave no data from the session behind on the connect screen.
    setFaults([]);
    setStatus(DEFAULT_STATUS);
    setIsError(false);
    setScreen("connect");
  }

  function titlebarDown(e: ReactPointerEvent<HTMLDivElement>): void {
    if (e.button !== 0 || (e.target as HTMLElement).closest("button")) return;
    void appWindow.startDragging();
  }

  function titlebarDouble(e: ReactMouseEvent<HTMLDivElement>): void {
    if ((e.target as HTMLElement).closest("button")) return;
    void appWindow.toggleMaximize();
  }

  const statusEl = (
    <p
      className={[
        "status",
        isError ? "error" : "",
        screen === "connect" ? "center" : "",
      ]
        .filter(Boolean)
        .join(" ")}
    >
      {status}
    </p>
  );

  return (
    <div>
      <div
        className="titlebar"
        onPointerDown={titlebarDown}
        onDoubleClick={titlebarDouble}
      >
        <span className="titlebar-title">
          bmw-enet — read-only OBD/UDS diagnostics
        </span>
        <button
          className="tb"
          aria-label="Minimize"
          onClick={() => void appWindow.minimize()}
        >
          ─
        </button>
        <button
          className="tb"
          aria-label="Maximize"
          onClick={() => void appWindow.toggleMaximize()}
        >
          ▢
        </button>
        <button
          className="tb close"
          aria-label="Close"
          onClick={() => void appWindow.close()}
        >
          ✕
        </button>
      </div>

      {screen === "connect" ? (
        <section className="connect">
          <div className="controls">
            <label>
              Host
              <input
                value={host}
                onChange={(e) => setHost(e.target.value)}
                spellCheck={false}
              />
            </label>
            <label>
              Protocol
              <select
                value={protocol}
                onChange={(e) => setProtocol(e.target.value)}
              >
                <option value="hsfz">hsfz (TCP 6801, F-series)</option>
                <option value="doip">doip (TCP 13400, G-series)</option>
              </select>
            </label>
            <label>
              Target
              <input
                value={target}
                onChange={(e) => setTarget(e.target.value)}
                spellCheck={false}
              />
            </label>
            <button onClick={connect} disabled={busy}>
              {busy ? "connecting…" : "Connect"}
            </button>
          </div>
          {statusEl}
        </section>
      ) : (
        <div>
          <section className="controls">
            <span className="conn-summary">
              {protocol} · {host} · target {target}
            </span>
            <div className="spacer" />
            <button
              className="secondary"
              onClick={() => void disconnect()}
              disabled={busy}
            >
              Disconnect
            </button>
            <button onClick={() => void loadFaults()} disabled={busy}>
              {busy ? "reading…" : "↻ Read faults"}
            </button>
          </section>
          {statusEl}
          {faults.length > 0 && (
            <table>
              <thead>
                <tr>
                  <th>Code</th>
                  <th>Description</th>
                  <th>Status</th>
                  <th>Raw</th>
                </tr>
              </thead>
              <tbody>
                {faults.map((fault) => {
                  const present = (fault.status & 0x01) !== 0;
                  return (
                    <tr key={fault.code}>
                      <td className={present ? "fault-present" : "fault-stored"}>
                        {codeHex(fault.code)}
                      </td>
                      <td className={fault.description ? undefined : "muted"}>
                        {fault.description || "—"}
                      </td>
                      <td>{statusLabel(fault.status)}</td>
                      <td className="muted">
                        0x{fault.status.toString(16).padStart(2, "0")}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      )}
    </div>
  );
}
