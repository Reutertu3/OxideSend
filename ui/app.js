const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const tints = ["#b34c2a", "#c0752e", "#a8862f", "#6b7a4f", "#7d6a55"];
const android = /Android/.test(navigator.userAgent);

let state = { devices: [], transfers: [], settings: {} };
let staged = [];

function toast(text) {
  $("toast").textContent = text;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => ($("toast").textContent = ""), 5000);
}

async function call(command, args) {
  try {
    return await invoke(command, args);
  } catch (error) {
    toast(String(error));
    throw error;
  }
}

// Click handler that swallows errors `call` has already shown.
const on = (element, action) =>
  element.addEventListener("click", () => Promise.resolve(action()).catch((e) => console.error(e)));

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

function button(label, action, className = "") {
  const node = el("button", { type: "button", className, textContent: label });
  on(node, action);
  return node;
}

function size(bytes) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (bytes >= 1000 && i < units.length - 1) {
    bytes /= 1000;
    i++;
  }
  return `${bytes.toFixed(i && bytes < 100 ? 1 : 0)} ${units[i]}`;
}

function duration(seconds) {
  if (seconds < 60) return `${Math.ceil(seconds)} s left`;
  if (seconds < 3600) return `${Math.ceil(seconds / 60)} min left`;
  return `${Math.floor(seconds / 3600)} h ${Math.ceil((seconds % 3600) / 60)} min left`;
}

const files = (count) => (count === 1 ? "1 file" : `${count} files`);
const title = (t) =>
  t.text != null ? "Message" : t.count > 1 ? `${t.names[0]} and ${t.count - 1} more` : t.names[0];

// Keeps existing elements, so focus, text selection and scrolling survive updates.
function sync(parent, items, create, update) {
  const old = new Map([...parent.children].map((node) => [node.dataset.key, node]));
  items.forEach((item, i) => {
    let node = old.get(item.id);
    old.delete(item.id);
    if (!node) {
      node = create(item);
      node.dataset.key = item.id;
    }
    if (parent.children[i] !== node) parent.insertBefore(node, parent.children[i] ?? null);
    update(node, item);
  });
  old.forEach((node) => node.remove());
}

/* ---- sending ---- */

async function stage(sources) {
  if (!sources.length) return;
  const known = new Set(staged.map((s) => s.source));
  staged.push(...(await call("describe", { sources: sources.filter((s) => !known.has(s)) })));
  renderTray();
}

function clearTray() {
  staged = [];
  $("message").value = "";
  $("message").hidden = true;
  renderTray();
}

async function sendTo(id) {
  const message = $("message").value;
  let sources = staged.map((s) => s.source);
  if (!sources.length && !message.trim()) sources = await call("pick_files");
  if (sources.length) await call("send", { to: id, sources });
  if (message.trim()) await call("send_text", { to: id, message });
  clearTray();
}

function renderTray() {
  sync(
    $("staged"),
    staged.map((s) => ({ ...s, id: s.source })),
    (s) => {
      const remove = el("button", { type: "button", className: "icon", ariaLabel: `Remove ${s.name}` }, icon("close"));
      on(remove, () => {
        staged = staged.filter((x) => x.source !== s.source);
        renderTray();
      });
      const detail = s.count === 1 ? size(s.size) : `${files(s.count)}, ${size(s.size)}`;
      return el("div", { className: "staged" }, el("b", { textContent: s.name, title: s.name }), el("span", { textContent: detail }), remove);
    },
    () => {},
  );
  const ready = staged.length > 0 || $("message").value.trim() !== "";
  $("hint").textContent = ready
    ? "Now pick a device to send to."
    : android
      ? "Tap a device to send it files, or prepare something first."
      : "Drop files here or straight onto a device.";
  $("clear-tray").hidden = !ready && $("message").hidden;
}

/* ---- rendering ---- */

function renderDevices() {
  sync(
    $("devices"),
    state.devices,
    (d) => {
      const kind = d.kind === "mobile" ? "mobile" : ["server", "headless"].includes(d.kind) ? "server" : "desktop";
      const node = el("button", { type: "button", className: "device" }, el("i", {}, icon(kind)), el("b"), el("small"));
      node.style.setProperty("--tint", tints[(parseInt(d.id.slice(0, 6), 16) || 0) % tints.length]);
      on(node, () => sendTo(d.id));
      return node;
    },
    (node, d) => {
      node.title = `Send to ${d.alias} (${d.ip})`;
      node.querySelector("b").textContent = d.alias;
      node.querySelector("small").textContent = d.model && d.model !== d.alias ? d.model : d.ip;
    },
  );
  $("no-devices").hidden = state.devices.length > 0;
}

function renderRequests() {
  const asking = state.transfers.filter((t) => t.status === "asking");
  sync(
    $("requests"),
    asking,
    (t) =>
      el(
        "div",
        { className: "glass request" },
        el(
          "div",
          {},
          el("b", { textContent: `${t.peer} wants to send you ${files(t.count)}` }),
          el("p", { textContent: `${title(t)}, ${size(t.total)}` }),
        ),
        el(
          "div",
          { className: "row" },
          button("Decline", () => call("answer", { id: t.id, accept: false })),
          button("Accept", () => call("answer", { id: t.id, accept: true }), "primary"),
        ),
      ),
    () => {},
  );
}

const rates = new Map();
function rate(t) {
  const now = performance.now();
  const last = rates.get(t.id);
  if (!last) {
    rates.set(t.id, { done: t.done, at: now, speed: 0 });
    return 0;
  }
  const seconds = (now - last.at) / 1000;
  if (seconds > 0.5) {
    const speed = Math.max(0, t.done - last.done) / seconds;
    rates.set(t.id, { done: t.done, at: now, speed: last.speed ? last.speed * 0.7 + speed * 0.3 : speed });
  }
  return rates.get(t.id).speed;
}

function status(t) {
  const who = `${t.incoming ? "from" : "to"} ${t.peer}`;
  switch (t.status) {
    case "waiting": return `Waiting for ${t.peer} to accept`;
    case "busy": return `${t.peer} is busy. Sending as soon as it's free`;
    case "pin": return t.error || `${t.peer} asks for a PIN`;
    case "active": {
      const speed = rate(t);
      const progress = `${size(t.done)} of ${size(t.total)} ${who}`;
      return speed ? `${progress}, ${size(speed)}/s, ${duration((t.total - t.done) / speed)}` : progress;
    }
    case "done": {
      const verb = t.incoming ? "Received" : "Sent";
      return t.text != null ? `${verb} ${who}` : `${verb} ${size(t.total)} ${who}`;
    }
    case "declined": return t.incoming ? `You declined this from ${t.peer}` : `${t.peer} declined`;
    case "cancelled": return t.error || "Cancelled";
    default: return `Not ${t.incoming ? "received" : "sent"} ${who}. ${t.error}`;
  }
}

async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const area = el("textarea", { value: text });
    document.body.append(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  }
  toast("Copied");
}

function actions(t) {
  switch (t.status) {
    case "waiting":
    case "busy":
    case "active":
      return [button("Cancel", () => call("cancel", { id: t.id }))];
    case "pin":
      return [
        button("Enter PIN", async () => {
          const pin = await ask(`PIN shown on ${t.peer}`, "Send");
          if (pin) await call("retry", { id: t.id, pin });
        }),
      ];
    case "failed":
    case "declined":
    case "cancelled":
      return t.incoming ? [] : [button("Send again", () => call("retry", { id: t.id }))];
    default:
      return t.incoming && t.text != null ? [button("Copy", () => copy(t.text))] : [];
  }
}

function renderTransfers() {
  const shown = state.transfers.filter((t) => t.status !== "asking");
  sync(
    $("transfers"),
    shown,
    (t) => {
      const node = el("article", { className: "transfer" }, el("b", { textContent: title(t), title: t.names.join("\n") }), el("p"), el("div", { className: "row" }));
      if (t.text != null) node.append(el("blockquote", { textContent: t.text }));
      else {
        const bar = el("div", { className: "bar", role: "progressbar", ariaLabel: `Progress of ${title(t)}` }, el("span"));
        node.append(bar);
      }
      return node;
    },
    (node, t) => {
      node.querySelector("p").textContent = status(t);
      node.classList.toggle("bad", t.status === "failed");
      const bar = node.querySelector(".bar");
      if (bar) {
        const percent = t.total ? (t.done / t.total) * 100 : 0;
        bar.hidden = t.status !== "active";
        bar.ariaValueNow = Math.round(percent);
        bar.firstChild.style.setProperty("--done", `${percent}%`);
      }
      if (node.dataset.status !== t.status) {
        node.dataset.status = t.status;
        node.querySelector(".row").replaceChildren(...actions(t));
      }
    },
  );
  for (const id of rates.keys()) if (!shown.some((t) => t.id === id && t.status === "active")) rates.delete(id);
  $("no-transfers").hidden = shown.length > 0;
  $("clear").hidden = !shown.some((t) => !["waiting", "busy", "active"].includes(t.status));
}

function render(next) {
  state = next;
  $("alias").textContent = state.settings.alias;
  renderDevices();
  renderRequests();
  renderTransfers();
  // Android stops background network traffic unless a foreground service runs.
  window.OxideAndroid?.setBusy(state.transfers.some((t) => ["waiting", "busy", "active"].includes(t.status)));
}

/* ---- dialogs ---- */

document.querySelectorAll("[data-close]").forEach((b) => on(b, () => b.closest("dialog").close("")));

function ask(label, ok) {
  const dialog = $("ask");
  $("ask-label").textContent = label;
  $("ask-ok").textContent = ok;
  $("ask-ok").value = "ok";
  $("ask-input").value = "";
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise((done) =>
    dialog.addEventListener("close", () => done(dialog.returnValue === "ok" ? $("ask-input").value.trim() : ""), { once: true }),
  );
}

on($("open-settings"), async () => {
  $("set-alias").value = state.settings.alias;
  $("set-folder").value = state.settings.saveDir;
  $("set-auto").checked = state.settings.autoAccept;
  $("port-note").hidden = state.defaultPort;
  $("addresses").textContent = (await call("addresses")).join(", ") || "not connected to a network";
  $("settings").showModal();
});

$("settings").querySelector("form").addEventListener("submit", (event) => {
  event.preventDefault();
  const settings = { alias: $("set-alias").value.trim(), saveDir: $("set-folder").value, autoAccept: $("set-auto").checked };
  call("save_settings", { settings }).then(() => $("settings").close(), () => {});
});

on($("change-folder"), async () => {
  const folder = await call("pick_folder");
  if (folder) $("set-folder").value = folder;
});

/* ---- wiring ---- */

on($("pick-files"), async () => stage(await call("pick_files")));
on($("pick-folder"), async () => {
  const folder = await call("pick_folder");
  if (folder) await stage([folder]);
});
on($("write"), () => {
  $("message").hidden = false;
  $("message").focus();
  renderTray();
});
on($("clear-tray"), clearTray);
$("message").addEventListener("input", renderTray);
on($("clear"), () => call("clear_finished"));
on($("open-folder"), () => call("open_save_folder"));
on($("scan"), async () => {
  $("scan").disabled = true;
  $("scan").textContent = "Searching";
  try {
    await call("scan");
  } finally {
    $("scan").disabled = false;
    $("scan").textContent = "Search again";
  }
});
on($("open-add"), async () => {
  const address = await ask("IP address of the other device", "Add");
  if (address) await call("add_device", { address });
});

if (android) for (const id of ["pick-folder", "open-folder", "change-folder"]) $(id).hidden = true;

function dropTarget({ x, y }) {
  const node = document.elementFromPoint(x / devicePixelRatio, y / devicePixelRatio);
  return node?.closest(".device") ?? $("tray");
}
function highlight(target) {
  document.querySelectorAll(".over").forEach((n) => n !== target && n.classList.remove("over"));
  target?.classList.add("over");
}
listen("tauri://drag-over", ({ payload }) => highlight(dropTarget(payload.position)));
listen("tauri://drag-leave", () => highlight(null));
listen("tauri://drag-drop", async ({ payload }) => {
  const target = dropTarget(payload.position);
  highlight(null);
  try {
    if (target.dataset.key) await call("send", { to: target.dataset.key, sources: payload.paths });
    else await stage(payload.paths);
  } catch (e) {
    console.error(e);
  }
});

renderTray();
listen("state", ({ payload }) => render(payload)).then(() => call("snapshot")).then(render);
