const invoke = window.__TAURI__.core.invoke;

const $ = (id) => document.getElementById(id);

function codeHex(code) {
  return code.toString(16).toUpperCase().padStart(6, "0");
}

function statusLabel(status) {
  const bits = [];
  if (status & 0x01) bits.push("present");
  if (status & 0x04) bits.push("pending");
  if (status & 0x08) bits.push("stored");
  return bits.length ? bits.join(" + ") : `0x${status.toString(16).padStart(2, "0")}`;
}

function parseTarget(value) {
  const text = value.trim();
  const n = text.toLowerCase().startsWith("0x")
    ? parseInt(text.slice(2), 16)
    : parseInt(text, 16);
  if (Number.isNaN(n) || n < 0 || n > 0xffff) {
    throw new Error(`bad target: "${value}" (hex like 0x12)`);
  }
  return n;
}

async function readFaults() {
  const status = $("status");
  const table = $("faults");
  const tbody = table.querySelector("tbody");
  status.classList.remove("error");
  tbody.replaceChildren();
  table.hidden = true;

  let target;
  try {
    target = parseTarget($("target").value);
  } catch (e) {
    status.textContent = e.message;
    status.classList.add("error");
    return;
  }

  status.textContent = "reading…";
  try {
    const faults = await invoke("read_faults", {
      host: $("host").value.trim(),
      protocol: $("protocol").value,
      target,
    });

    if (faults.length === 0) {
      status.textContent = "no DTCs reported by this module";
      return;
    }

    for (const fault of faults) {
      const row = document.createElement("tr");
      const present = (fault.status & 0x01) !== 0;

      const code = document.createElement("td");
      code.textContent = codeHex(fault.code);
      code.className = present ? "fault-present" : "fault-stored";

      const desc = document.createElement("td");
      desc.textContent = fault.description || "—";
      if (!fault.description) desc.className = "muted";

      const statusCell = document.createElement("td");
      statusCell.textContent = statusLabel(fault.status);

      const raw = document.createElement("td");
      raw.textContent = `0x${fault.status.toString(16).padStart(2, "0")}`;
      raw.className = "muted";

      row.append(code, desc, statusCell, raw);
      tbody.appendChild(row);
    }

    table.hidden = false;
    status.textContent = `${faults.length} fault(s) from target 0x${target
      .toString(16)
      .toUpperCase()}`;
  } catch (e) {
    status.textContent = `error: ${e}`;
    status.classList.add("error");
  }
}

$("read").addEventListener("click", readFaults);
$("target").addEventListener("keydown", (e) => {
  if (e.key === "Enter") readFaults();
});
