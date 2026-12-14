import {
  Fragment,
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl } from "@tauri-apps/plugin-opener";

/** One fault as reported by `read_faults`. */
interface Fault {
  /** Raw 3-byte code, e.g. 0x101410. */
  code: number;
  /** UDS status byte: bit0 present, bit2 pending, bit3 stored. */
  status: number;
  /** Fault text, null when data/dtc.sqlite is absent. */
  description: string | null;
  /** Module (ECU group), e.g. `g_motor`. */
  module: string | null;
  /** Sub-ECU variants, comma-separated, e.g. `mevd172,s63tu_r0`. */
  sub_ecus: string | null;
}

/** Vehicle identity decoded from the gateway ident / DID 0xF190 (`connect`). */
interface VehicleInfo {
  vin: string | null;
  wmi: string | null;
  vds: string | null;
  year: number | null;
  plant: string | null;
  serial: string | null;
  mac: string | null;
}

/** Document linked to a fault (`fault_details`). */
interface FaultDocInfo {
  docnumber: string | null;
  infotype: string | null;
}

/** Offline detail view for one fault (`fault_details`). */
interface FaultDetails {
  title_en: string;
  relevance: number | null;
  safety: boolean;
  false_fault: string | null;
  prose: string[];
  docs: FaultDocInfo[];
}

const appWindow = getCurrentWindow();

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

/** Run a window op, surfacing failures in the console instead of silently dying. */
function winOp(op: () => Promise<void>): void {
  op().catch((e) => console.error("window op failed:", e));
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
  const [vehicle, setVehicle] = useState<VehicleInfo | null>(null);
  const [expanded, setExpanded] = useState<number | null>(null);
  const [details, setDetails] = useState<FaultDetails | null>(null);
  const [detailsErr, setDetailsErr] = useState("");
  const [loadingDetails, setLoadingDetails] = useState(false);

  async function connect(): Promise<void> {
    setBusy(true);
    setIsError(false);
    try {
      const targetNum = parseTarget(target);
      const info = await invoke<VehicleInfo>("connect", {
        host: host.trim(),
        protocol,
        target: targetNum,
      });
      setVehicle(info);
      setStatus(info.vin ? `VIN ${info.vin}` : "connected");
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
    setVehicle(null);
    setStatus(DEFAULT_STATUS);
    setIsError(false);
    setExpanded(null);
    setDetails(null);
    setScreen("connect");
  }

  async function toggleDetails(code: number): Promise<void> {
    if (expanded === code) {
      setExpanded(null);
      setDetails(null);
      return;
    }
    setExpanded(code);
    setDetails(null);
    setDetailsErr("");
    setLoadingDetails(true);
    try {
      setDetails(
        await invoke<FaultDetails>("fault_details", {
          target: parseTarget(target),
          code,
        }),
      );
    } catch (e) {
      setDetailsErr(errText(e));
    } finally {
      setLoadingDetails(false);
    }
  }

  function searchOnline(code: number): void {
    const q = encodeURIComponent(`BMW ${codeHex(code)} fault code`);
    openUrl(`https://www.google.com/search?q=${q}`).catch((e) =>
      console.error("openUrl failed:", e),
    );
  }

  function titlebarDown(e: ReactPointerEvent<HTMLDivElement>): void {
    if (e.button !== 0 || (e.target as HTMLElement).closest("button")) return;
    winOp(() => appWindow.startDragging());
  }

  function titlebarDouble(e: ReactMouseEvent<HTMLDivElement>): void {
    if ((e.target as HTMLElement).closest("button")) return;
    winOp(() => appWindow.toggleMaximize());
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
    <>
      <div
        className="titlebar"
        onPointerDown={titlebarDown}
        onDoubleClick={titlebarDouble}
      >
        <span className="titlebar-title">
          bmw-enet
        </span>
        <button
          className="tb"
          aria-label="Minimize"
          onClick={() => winOp(() => appWindow.minimize())}
        >
          ─
        </button>
        <button
          className="tb"
          aria-label="Maximize"
          onClick={() => winOp(() => appWindow.toggleMaximize())}
        >
          ▢
        </button>
        <button
          className="tb close"
          aria-label="Close"
          onClick={() => winOp(() => appWindow.close())}
        >
          ✕
        </button>
      </div>

      {screen === "connect" ? (
        <main className="connect">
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
        </main>
      ) : (
        <main>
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
          {vehicle && (
            <section className="vehicle">
              <div className="vehicle-vin">
                {vehicle.vin || "VIN unknown"}
              </div>
              <div className="vehicle-fields">
                {vehicle.wmi && (
                  <span>
                    <b>WMI</b> {vehicle.wmi}
                  </span>
                )}
                {vehicle.year && (
                  <span>
                    <b>Year</b> {vehicle.year}
                  </span>
                )}
                {vehicle.plant && (
                  <span>
                    <b>Plant</b> {vehicle.plant}
                  </span>
                )}
                {vehicle.serial && (
                  <span>
                    <b>Serial</b> {vehicle.serial}
                  </span>
                )}
                {vehicle.mac && (
                  <span>
                    <b>MAC</b> {vehicle.mac}
                  </span>
                )}
              </div>
            </section>
          )}
          {faults.length > 0 && (
            <table>
              <thead>
                <tr>
                  <th>Code</th>
                  <th>Description</th>
                  <th>Module / Sub-ECU</th>
                  <th>Status</th>
                  <th>Raw</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {faults.map((fault) => {
                  const present = (fault.status & 0x01) !== 0;
                  const open = expanded === fault.code;
                  return (
                    <Fragment key={fault.code}>
                      <tr>
                        <td className={present ? "fault-present" : "fault-stored"}>
                          {codeHex(fault.code)}
                        </td>
                        <td className={fault.description ? undefined : "muted"}>
                          {fault.description || "—"}
                        </td>
                        <td>
                          {fault.module ? (
                            <>
                              <div>{fault.module}</div>
                              {fault.sub_ecus && (
                                <div className="origin-sub">
                                  {fault.sub_ecus}
                                </div>
                              )}
                            </>
                          ) : (
                            <span className="muted">—</span>
                          )}
                        </td>
                        <td>{statusLabel(fault.status)}</td>
                        <td className="muted">
                          0x{fault.status.toString(16).padStart(2, "0")}
                        </td>
                        <td>
                          <button
                            className="link"
                            onClick={() => void toggleDetails(fault.code)}
                          >
                            {open ? "Hide ▲" : "Details ▼"}
                          </button>
                        </td>
                      </tr>
                      {open && (
                        <tr className="detail-row">
                          <td colSpan={6}>
                            {loadingDetails && <span className="muted">loading…</span>}
                            {detailsErr && (
                              <span className="fault-present">{detailsErr}</span>
                            )}
                            {details && (
                              <div className="detail">
                                <div className="badges">
                                  {details.safety && (
                                    <span className="badge danger">
                                      safety-relevant
                                    </span>
                                  )}
                                  {details.relevance !== null && (
                                    <span className="badge">
                                      relevance {details.relevance}
                                    </span>
                                  )}
                                  {details.false_fault && (
                                    <span className="badge">
                                      false fault: {details.false_fault}
                                    </span>
                                  )}
                                </div>
                                {details.prose.map((p, i) => (
                                  <pre className="prose" key={i}>
                                    {p}
                                  </pre>
                                ))}
                                {details.docs.length > 0 && (
                                  <div className="docs">
                                    {details.docs.map((d) => (
                                      <span className="doc" key={d.docnumber}>
                                        {d.docnumber}
                                      </span>
                                    ))}
                                  </div>
                                )}
                                <div className="detail-actions">
                                  <button
                                    className="secondary"
                                    onClick={() => searchOnline(fault.code)}
                                  >
                                    Search online ↗
                                  </button>
                                </div>
                              </div>
                            )}
                          </td>
                        </tr>
                      )}
                    </Fragment>
                  );
                })}
              </tbody>
            </table>
          )}
        </main>
      )}
    </>
  );
}
