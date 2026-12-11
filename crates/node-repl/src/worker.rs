use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use crate::config::NodeReplConfig;
use crate::host_services::{
    ActiveExecRegistry, AuthenticatedFetch, ComputerUseElicitationInterceptor, ConfigManager,
    ElicitationOutcome, SandboxConfig,
};
use crate::media::{
    build_audio_content, build_image_content, parse_emitted_audio, parse_emitted_image,
};
use crate::native_pipe::NativePipeBroker;
use crate::protocol::{
    ActiveExecRecord, AuthenticatedFetchResponse, ConfigAction, HostToKernel, KernelToHost,
    NativePipeRequestOp, TrustedWorkerRequest, TrustedWorkerToHost, WorkerOutputEvent,
};

pub const IDLE_RESET_ERROR: &str = "Kernel state was reset after inactivity. This code was not executed. Reinitialize your imports, variables, and browser handles, then retry.";

// Exact 9 upstream JS assets (never modified).
const ASSET_DIAGNOSTICS_JS: &str = include_str!("../assets/diagnostics.js");
const ASSET_KERNEL_JS: &str = include_str!("../assets/kernel.js");
const ASSET_MERIYAH_UMD_MIN_JS: &str = include_str!("../assets/meriyah.umd.min.js");
const ASSET_PRIVILEGED_NODE_REPL_CONFIG_JS: &str =
    include_str!("../assets/privileged-node-repl-config.js");
const ASSET_PRIVILEGED_NODE_REPL_JS: &str = include_str!("../assets/privileged-node-repl.js");
const ASSET_REALM_CHECKS_JS: &str = include_str!("../assets/realmChecks.js");
const ASSET_TRACING_JS: &str = include_str!("../assets/tracing.js");
const ASSET_TRUSTED_WORKER_JS: &str = include_str!("../assets/trusted-worker.js");
const ASSET_WORKER_RUNTIME_JS: &str = include_str!("../assets/worker-runtime.js");

const FALLBACK_SKY_PACKAGE_JSON: &str = r#"{
  "name": "@oai/sky",
  "version": "0.0.0-fallback",
  "type": "module",
  "main": "./index.js",
  "exports": {
    ".": "./index.js",
    "./repl": "./repl.js",
    "./client": "./index.js"
  }
}
"#;

const FALLBACK_SKY_AX_TREE_JS: &str = r#"function isContainerRole(node) {
  return ["group", "panel", "filler", "section", "generic"].includes(node.role);
}

function isTextRole(node) {
  return ["text", "static", "label"].includes(node.role);
}

function isInteractive(node) {
  const actions = node.actions;
  if (
    Array.isArray(actions) &&
    actions.some(
      (a) =>
        !["dodefault", "clickancestor", "showcontextmenu", "scrolltovisible"].includes(
          String(a).toLowerCase(),
        ),
    )
  ) {
    return true;
  }
  const states = node.states;
  if (
    Array.isArray(states) &&
    states.some((s) =>
      [
        "focusable",
        "focused",
        "editable",
        "selected",
        "checkable",
        "checked",
        "indeterminate",
        "expanded",
      ].includes(s),
    )
  ) {
    return true;
  }
  return [
    "push button",
    "button",
    "toggle button",
    "check box",
    "radio button",
    "entry",
    "password text",
    "link",
    "menu item",
    "check menu item",
    "radio menu item",
    "combo box",
    "slider",
    "spin button",
    "scroll bar",
    "scroll pane",
    "viewport",
  ].includes(node.role);
}

function hasInteractiveDescendant(node) {
  return isInteractive(node) || (node.children || []).some(hasInteractiveDescendant);
}

function collectLabels(node) {
  const out = [];
  const seen = new Set();
  for (const [title, value] of [
    [undefined, node.name],
    ["Description", node.description],
    ["Value", node.value],
  ]) {
    if (value == null || String(value).trim() === "" || seen.has(value)) continue;
    out.push({ title, text: String(value) });
    seen.add(value);
  }
  return out;
}

function hasContent(node) {
  return collectLabels(node).length > 0 || node.role === "image" || node.role === "icon";
}

function isLongText(text) {
  return text.length > 100 || text.includes("\n");
}

function simplify(node) {
  const keptChildren = [];
  for (const child of node.children || []) {
    const simplified = simplify(child);
    if (simplified != null) keptChildren.push(simplified);
  }
  const copy = { ...node, children: keptChildren };
  const content = hasContent(copy);
  const interactive = isInteractive(copy);
  const effectiveId = copy.native_id ?? copy.id ?? "";
  if (
    !(
      content ||
      keptChildren.length !== 0 ||
      String(effectiveId).startsWith("x11:") ||
      (interactive &&
        (copy.states == null ||
          copy.states.includes("enabled") ||
          copy.states.includes("focused")))
    )
  ) {
    return null;
  }
  if (!interactive && !content && isContainerRole(copy)) {
    if (keptChildren.length === 1) return keptChildren[0];
    copy.children = keptChildren.flatMap((c) =>
      c.role !== copy.role || isInteractive(c) || hasContent(c) ? [c] : c.children,
    );
  }
  if (!copy.children.some(hasInteractiveDescendant)) {
    const parentTexts = collectLabels(copy).map((l) => l.text);
    let changed = true;
    while (changed) {
      changed = false;
      copy.children = copy.children.flatMap((c) => {
        const childLabels = collectLabels(c);
        if (
          isTextRole(c) &&
          childLabels.length > 0 &&
          childLabels.every((l) => parentTexts.some((pt) => pt.includes(l.text)))
        ) {
          changed = true;
          return c.children;
        }
        return [c];
      });
    }
  }
  if (!interactive) {
    const merged = [];
    let textRun = [];
    const flush = () => {
      const first = textRun[0];
      if (first != null) {
        if (textRun.length === 1) {
          merged.push(first);
        } else {
          merged.push({
            ...first,
            role: "text",
            name: undefined,
            description: undefined,
            value: textRun
              .flatMap((item) => collectLabels(item).map((l) => l.text))
              .join(" "),
          });
        }
      }
      textRun = [];
    };
    for (const child of copy.children) {
      if (isTextRole(child) && !isInteractive(child) && child.children.length === 0) {
        textRun.push(child);
      } else {
        flush();
        merged.push(child);
      }
    }
    flush();
    copy.children = merged;
  }
  return copy;
}

function formatNodeLine(node) {
  let role = node.role;
  if (isContainerRole(node)) role = "container";
  else if (isTextRole(node)) role = "text";
  else if (role === "menu item") role = "";

  const stateTags = [];
  const states = node.states;
  for (const s of ["focused", "selected", "expanded", "indeterminate"]) {
    if (states?.includes(s)) stateTags.push(s);
  }
  if (states?.includes("checked")) {
    stateTags.push("checked");
  } else if (states?.includes("checkable") && !states.includes("indeterminate")) {
    stateTags.push("unchecked");
  }
  if (states?.includes("editable")) stateTags.push("settable");
  if (states != null && !states.includes("enabled") && !isContainerRole(node) && !isTextRole(node)) {
    stateTags.push("disabled");
  }

  const labels = collectLabels(node);
  const singleCtx =
    node.actions?.filter((a) => a.toLowerCase() === "showcontextmenu").length === 1;
  const secondary = node.actions?.filter(
    (a, idx) =>
      !(
        (idx === 0 &&
          ["press", "click", "dodefault", "clickancestor"].includes(a.toLowerCase())) ||
        (singleCtx && a.toLowerCase() === "showcontextmenu")
      ),
  );
  if (secondary?.length) {
    labels.push({ title: "Secondary Actions", text: secondary.join(", ") });
  }
  labels.sort((a, b) => Number(isLongText(a.text)) - Number(isLongText(b.text)));
  const labelText = labels
    .map((l) =>
      l.title == null || (labels.length === 1 && l.title !== "Secondary Actions")
        ? l.text
        : `${l.title}: ${l.text}`,
    )
    .join(", ");

  return [role, stateTags.length ? `(${stateTags.join(", ")})` : "", labelText]
    .filter(Boolean)
    .join(" ")
    .replaceAll("\r", "\\r")
    .replaceAll("\n", "\\n")
    .replaceAll("\t", "\\t");
}

function renderTree() {
  const root = simplify(this);
  if (root == null) return "";
  const lines = [];
  const walk = (n, depth) => {
    lines.push(`${"\t".repeat(depth)}${n.id} ${formatNodeLine(n)}`);
    for (const child of n.children || []) {
      walk(child, depth + 1);
    }
  };
  walk(root, 0);
  return lines.join("\n");
}

export function accessibility_tree(node, focusedModal) {
  if (!node || typeof node !== "object") return node;
  for (const child of node.children || []) {
    accessibility_tree(child);
  }
  const formatter =
    focusedModal === undefined || focusedModal === null
      ? renderTree
      : function formatWithModal() {
          const title = focusedModal.title ? `: ${focusedModal.title}` : "";
          return `Focused modal window ${focusedModal.id}${title}\n${renderTree.call(node)}`;
        };
  return Object.defineProperties(node, {
    to_string: { value: formatter, configurable: true },
    [Symbol.for("nodejs.util.inspect.custom")]: { value: formatter, configurable: true },
  });
}
"#;

const FALLBACK_SKY_REPL_JS: &str = r#"import { accessibility_tree } from "./accessibility_tree.js";

function hydrateWireMedia(item) {
  if (!item || typeof item !== "object") return item;
  const dataUrl = typeof item.data_url === "string" ? item.data_url : "";
  const commaIdx = dataUrl.indexOf(",");
  const b64 = commaIdx >= 0 ? dataUrl.slice(commaIdx + 1) : "";
  return {
    filepath: item.filepath,
    data_url: dataUrl,
    bytes: Uint8Array.from(Buffer.from(b64, "base64")),
  };
}

export function create_drag_handle(send) {
  const handleId =
    typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : `drag-${Date.now()}-${Math.random().toString(16).slice(2)}`;
  return {
    start: (point) => send({ type: "drag_start", handle_id: handleId, point }),
    move_to: (point) => send({ type: "drag_move", handle_id: handleId, point }),
    end: () => send({ type: "drag_end", handle_id: handleId }),
  };
}

export async function invoke(repl, request, target) {
  if (typeof repl?.rpc !== "function") {
    throw new Error("Computer Use requires a trusted Node REPL Sky service");
  }
  let res = await repl.rpc("sky", request);
  if (request.type === "execute" && request.method === "get_screenshot" && Array.isArray(res)) {
    res = res.map(hydrateWireMedia);
  }
  if (
    request.type === "execute" &&
    request.method === "get_window_state" &&
    target === "linux" &&
    res &&
    typeof res === "object"
  ) {
    res = {
      ...res,
      ax_tree: accessibility_tree(res.ax_tree, res.focused_modal),
      screenshots: Array.isArray(res.screenshots) ? res.screenshots.map(hydrateWireMedia) : [],
    };
  }
  if (request.type === "execute" && request.method === "stop_audio_recording" && res) {
    res = hydrateWireMedia(res);
  }
  return res != null ? res : undefined;
}

export function bind_remote_client(repl, config, windowProtocolVersion) {
  const target = config?.target;
  const extra =
    target === "windows" && windowProtocolVersion
      ? { window_protocol_version: windowProtocolVersion }
      : {};
  const client = { target };
  const methods = Array.isArray(config?.methods) ? config.methods : [];
  for (const method of methods) {
    if (method === "then" || method in client) continue;
    const fn = (...args) =>
      invoke(repl, { type: "execute", method, args, ...extra }, target);
    Reflect.set(client, method, fn);
  }
  if (target === "linux" && methods.includes("drag_handle")) {
    client.drag_handle = () => create_drag_handle((req) => invoke(repl, req, target));
  }
  return client;
}

export async function get_computer() {
  const repl = globalThis.nodeRepl;
  if (repl === undefined || typeof repl.rpc !== "function") {
    throw new Error("Computer Use requires a trusted Node REPL Sky service");
  }
  const config = await invoke(repl, { type: "setup", window_protocol_version: 1 });
  return bind_remote_client(repl, config, 1);
}
"#;

const FALLBACK_SKY_INDEX_JS: &str = r#"import { bind_remote_client, create_drag_handle, get_computer, invoke } from "./repl.js";

function createSkyProxy() {
  let setupPromise = null;
  let target = undefined;

  async function ensureSetup(windowProtocolVersion = 1) {
    if (!setupPromise) {
      const repl = globalThis.nodeRepl;
      setupPromise = invoke(repl, {
        type: "setup",
        window_protocol_version: windowProtocolVersion,
      }).then((cfg) => {
        target = cfg?.target;
        return cfg;
      });
    }
    return setupPromise;
  }

  async function execute(method, args = [], extra = {}) {
    await ensureSetup(extra.window_protocol_version ?? 1);
    return invoke(
      globalThis.nodeRepl,
      { type: "execute", method, args, ...extra },
      target,
    );
  }

  const base = {
    setup: ensureSetup,
    async create(options) {
      return invoke(globalThis.nodeRepl, { type: "create", options: options ?? null }, target);
    },
    execute,
    drag_handle() {
      return create_drag_handle((req) => invoke(globalThis.nodeRepl, req, target));
    },
    async dragStart(handleId, point, clientId) {
      return invoke(
        globalThis.nodeRepl,
        {
          type: "drag_start",
          handle_id: handleId,
          point,
          ...(clientId ? { client_id: clientId } : {}),
        },
        target,
      );
    },
    async dragMove(handleId, point, clientId) {
      return invoke(
        globalThis.nodeRepl,
        {
          type: "drag_move",
          handle_id: handleId,
          point,
          ...(clientId ? { client_id: clientId } : {}),
        },
        target,
      );
    },
    async dragEnd(handleId, clientId) {
      return invoke(
        globalThis.nodeRepl,
        {
          type: "drag_end",
          handle_id: handleId,
          ...(clientId ? { client_id: clientId } : {}),
        },
        target,
      );
    },
  };

  return new Proxy(base, {
    get(obj, prop, receiver) {
      if (prop in obj || typeof prop === "symbol" || prop === "then") {
        return Reflect.get(obj, prop, receiver);
      }
      return (...args) => execute(String(prop), args);
    },
  });
}

export const sky = createSkyProxy();
export { bind_remote_client, create_drag_handle, get_computer, invoke };
export default sky;
"#;

const FALLBACK_CUA_PACKAGE_JSON: &str = r#"{
  "name": "@oai/cua",
  "version": "0.0.0-fallback",
  "type": "module",
  "main": "./index.js",
  "exports": {
    ".": "./index.js",
    "./tinyskyAlt": "./tinyskyAlt.js"
  }
}
"#;

const FALLBACK_CUA_TINYSKY_ALT_JS: &str = r#"import { get_computer } from "@oai/sky/repl";

function emitText(value, options) {
  if (options?.emit === false) return;
  if (typeof globalThis.nodeRepl?.write === "function") {
    globalThis.nodeRepl.write(value);
  }
}

async function emitImage(bytes, options) {
  if (options?.emit === false) return;
  if (typeof globalThis.nodeRepl?.emitImage === "function") {
    await globalThis.nodeRepl.emitImage(bytes);
  }
}

function oneScreenshot(screenshots) {
  if (!Array.isArray(screenshots) || screenshots.length === 0) return undefined;
  return screenshots[0];
}

function positivePixels(pixels) {
  if (!Number.isSafeInteger(pixels) || pixels <= 0) {
    throw new Error("pixels must be a positive safe integer.");
  }
  return pixels;
}

function requirePlainText(format, platform) {
  if (format !== undefined && format !== "text") {
    throw new Error(`${platform} paste only supports plain text.`);
  }
}

export function bind_linux_app(computer, initialWindow) {
  let currentWindow = initialWindow;

  async function fetchWindowState({ include_screenshot }) {
    const state = await computer.get_window_state({
      window: initialWindow,
      include_screenshot,
      follow_focused_modal: true,
    });
    currentWindow = state.window;
    return state;
  }

  return {
    async getAXState(options) {
      const state = await fetchWindowState({ include_screenshot: false });
      const text = `Accessibility source: ${state.ax_tree_source}\n${state.ax_tree.to_string()}`;
      emitText(text, options);
      return text;
    },
    async getScreenshot(options) {
      const state = await fetchWindowState({ include_screenshot: true });
      const shot = oneScreenshot(state.screenshots);
      if (shot === undefined) {
        throw new Error(`Screenshot unavailable for window ${state.window.id}.`);
      }
      await emitImage(shot.bytes, options);
      return shot.bytes;
    },
    async getAXStateAndScreenshot(options) {
      const state = await fetchWindowState({ include_screenshot: true });
      const text = `Accessibility source: ${state.ax_tree_source}\n${state.ax_tree.to_string()}`;
      emitText(text, options);
      const shot = oneScreenshot(state.screenshots);
      if (shot === undefined) {
        return { state: text };
      }
      await emitImage(shot.bytes, options);
      return { state: text, screenshot: shot.bytes };
    },
    click(target, options) {
      const durationMs = options?.durationMs;
      if (durationMs !== undefined) {
        if (!Array.isArray(target)) {
          throw new Error("Linux timed clicks require window-relative coordinates.");
        }
        if (!Number.isSafeInteger(durationMs) || durationMs < 0) {
          throw new Error("durationMs must be a non-negative safe integer.");
        }
      }
      if (options?.key !== undefined && !Array.isArray(target)) {
        throw new Error("Linux clicks with key require window-relative coordinates.");
      }
      const req = { window: currentWindow };
      if (Array.isArray(target)) {
        req.x = target[0];
        req.y = target[1];
      } else {
        req.element_id = String(target);
      }
      if (options?.mouseButton !== undefined) req.mouse_button = options.mouseButton;
      if (options?.clickCount !== undefined) req.click_count = options.clickCount;
      if (options?.key !== undefined) req.key = options.key;
      if (durationMs !== undefined) req.duration = durationMs;
      return computer.click(req);
    },
    drag(from, to) {
      return computer.drag({
        window: currentWindow,
        path: [
          { x: from[0], y: from[1] },
          { x: to[0], y: to[1] },
        ],
      });
    },
    scroll(target, direction, options) {
      if (typeof options === "number") {
        throw new Error("Linux scroll accepts { pixels }, not pages.");
      }
      const req = { window: currentWindow, direction };
      if (Array.isArray(target)) {
        req.x = target[0];
        req.y = target[1];
      } else {
        req.element_id = String(target);
      }
      if (options !== undefined) {
        req.pixels = positivePixels(options.pixels);
      }
      return computer.scroll(req);
    },
    async selectText() {
      throw new Error("selectText is unavailable on Linux.");
    },
    async setValue() {
      throw new Error("setValue is unavailable on Linux; use click, pressKey, and typeText.");
    },
    paste(text, format) {
      requirePlainText(format, "Linux");
      return computer.type_text({ window: currentWindow, text });
    },
    pressKey(key, options) {
      const req = { window: currentWindow, key };
      const durationMs = options?.durationMs;
      if (durationMs !== undefined) {
        if (!Number.isSafeInteger(durationMs) || durationMs < 0) {
          throw new Error("durationMs must be a non-negative safe integer.");
        }
        req.duration = durationMs;
      }
      return computer.press_key(req);
    },
    async typeCharacters(text) {
      return {
        charactersSent: await computer.type_characters({ window: currentWindow, text }),
      };
    },
    typeText(text, elementId) {
      return elementId === undefined
        ? computer.type_text({ window: currentWindow, text })
        : computer.type_text({
            window: currentWindow,
            text,
            element_id: String(elementId),
          });
    },
    performSecondaryAction(elementId, action) {
      return computer.perform_secondary_action({
        window: currentWindow,
        element_id: String(elementId),
        action,
      });
    },
  };
}

function parseWindowId(target, platform) {
  if (
    typeof target !== "object" ||
    target === null ||
    typeof target.windowId !== "number" ||
    !Number.isSafeInteger(target.windowId) ||
    target.windowId <= 0
  ) {
    throw new Error(`${platform} getApp requires { windowId } from listApps() or listWindows().`);
  }
  return target.windowId;
}

const DOCS_TEXT = [
  "globalThis.cua (@oai/sky RPC surface):",
  "  - await cua.getState(options?): inspect apps and browsers",
  "  - await cua.listApps(options?): list desktop apps and windows",
  "  - await cua.listWindows(options?): list desktop windows",
  "  - await cua.getApp({ windowId }): bind a Linux app handle (getAXState, getScreenshot, getAXStateAndScreenshot, click, drag, scroll, paste, pressKey, typeCharacters, typeText, performSecondaryAction)",
  "  - cua.rewriteDocumentation(): re-emit documentation",
].join("\n");

export async function create_tinysky_alt(options = {}) {
  const computer = options.computer === false ? undefined : await get_computer();

  function rewriteDocumentation() {
    emitText(DOCS_TEXT);
    return DOCS_TEXT;
  }

  async function listApps(emitOpts) {
    const raw = await computer.list_apps();
    const mapped =
      computer.target === "linux"
        ? raw.map((app) => ({
            id: app.id,
            displayName: app.name,
            isRunning: Array.isArray(app.windows) && app.windows.length > 0,
            windows: app.windows,
          }))
        : raw;
    emitText(mapped, emitOpts);
    return mapped;
  }

  async function listWindows(emitOpts) {
    const wins = await computer.list_windows();
    emitText(wins, emitOpts);
    return wins;
  }

  async function getState(emitOpts) {
    const apps = computer ? await listApps({ emit: false }) : [];
    const result = { apps, browsers: [] };
    emitText(result, emitOpts);
    return result;
  }

  const api = {
    rewriteDocumentation,
    getState,
    initialize: getState,
  };

  if (computer !== undefined) {
    api.computer = computer;
    api.listApps = listApps;
    api.listWindows = listWindows;
    api.getApp = async function getApp(target) {
      let win;
      if (typeof target === "string" && target.trim().length > 0) {
        const q = target.trim().toLowerCase();
        const wins = await computer.list_windows();
        win =
          wins.find((w) => String(w.app ?? "").toLowerCase() === q) ??
          wins.find(
            (w) =>
              String(w.app ?? "").toLowerCase().includes(q) ||
              String(w.title ?? "").toLowerCase().includes(q),
          );
        if (win === undefined) {
          throw new Error(`Window for app "${target}" is unavailable.`);
        }
      } else {
        const windowId = parseWindowId(target, computer.target || "linux");
        const wins = await computer.list_windows();
        win = wins.find((w) => w.id === windowId);
        if (win === undefined) {
          throw new Error(`Window ${windowId} is unavailable.`);
        }
      }
      const bound = bind_linux_app(computer, win);
      const ax = await bound.getAXState({ disableDiffing: true, emit: false });
      emitText(ax);
      return bound;
    };
  }

  return api;
}

const rawSurfaces = globalThis.nodeRepl?.env?.CUA_REPL_ENABLED_SURFACES;
let enableComputer = true;
if (rawSurfaces !== undefined) {
  const surfaces = new Set(
    rawSurfaces
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean),
  );
  for (const s of surfaces) {
    if (s !== "browser" && s !== "computer") {
      throw new Error(`unknown CUA_REPL_ENABLED_SURFACES surface=${s}`);
    }
  }
  enableComputer = surfaces.has("computer");
}

export const cua = await create_tinysky_alt({ computer: enableComputer });
Reflect.set(globalThis, "cua", cua);
export default cua;
"#;

const FALLBACK_CUA_INDEX_JS: &str = r#"export { bind_linux_app, create_tinysky_alt, cua } from "./tinyskyAlt.js";
export { get_computer } from "@oai/sky/repl";
"#;

const STRIPPED_KERNEL_ENV_VARS: &[&str] = &[
    "NODE_OPTIONS",
    "NODE_PATH",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "BROWSER_USE_ACCESS_EXECUTOR_ID",
];

const BASELINE_KERNEL_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "TZ",
    "USER",
    "LOGNAME",
    "TERM",
    "COLORTERM",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    // Required by Node.js / libuv / Win32 on Windows:
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "COMSPEC",
    "PATHEXT",
    "HOMEDRIVE",
    "HOMEPATH",
    "NUMBER_OF_PROCESSORS",
    "OS",
];

pub type ServiceFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>;

/// Dyn-compatible trait for native Rust trusted services (such as `SkyService`)
/// that intercept `nodeRepl.rpc(service, request)` without spawning Node `trusted-worker.js`.
pub trait TrustedServiceHandler: Send + Sync {
    fn handle_rpc<'a>(
        &'a self,
        service: &'a str,
        request: Value,
        request_meta: Option<&'a Value>,
    ) -> ServiceFuture<'a>;

    fn on_turn_ended<'a>(
        &'a self,
        _session_id: &'a str,
        _turn_id: &'a str,
    ) -> ServiceFuture<'a> {
        Box::pin(async { Ok(Value::Null) })
    }
}

/// Optional callback allowing `McpServer` to forward non-persisted elicitations
/// to the MCP client over JSON-RPC.
pub type ElicitationCallback = Arc<
    dyn Fn(Value) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send>> + Send + Sync,
>;

#[derive(Debug, Clone)]
pub struct ExecOutput {
    pub ok: bool,
    pub output: String,
    pub named_outputs: Vec<String>,
    pub content_items: Vec<String>,
    pub emitted_media: Vec<Value>,
    pub error: Option<String>,
    pub error_kind: Option<String>,
    pub trace: Option<Value>,
    pub duration_ms: u64,
    pub response_meta: Map<String, Value>,
}

struct ExecSideOutputs {
    emitted_media: Vec<Value>,
    response_meta: Map<String, Value>,
    trace: Option<Value>,
}

struct TrustedServiceReply {
    ok: bool,
    value: Option<Value>,
    error: Option<String>,
    error_kind: Option<String>,
    output: Vec<WorkerOutputEvent>,
    content_items: Vec<String>,
}

struct MaterializedAssets {
    _temp_dir: TempDir,
    dir: PathBuf,
    kernel_path: PathBuf,
    trusted_worker_path: PathBuf,
    fallback_node_modules_dir: PathBuf,
}

impl MaterializedAssets {
    fn materialize() -> Result<Self, String> {
        let temp_dir = tempfile::Builder::new()
            .prefix("node-repl-assets-")
            .tempdir()
            .map_err(|e| format!("Failed creating temp dir for node-repl assets: {e}"))?;
        let dir = temp_dir.path().to_path_buf();

        // Write package.json + ALL 9 exact upstream JS assets.
        let files: &[(&str, &str)] = &[
            ("package.json", r#"{"type":"commonjs"}"#),
            ("diagnostics.js", ASSET_DIAGNOSTICS_JS),
            ("kernel.js", ASSET_KERNEL_JS),
            ("meriyah.umd.min.js", ASSET_MERIYAH_UMD_MIN_JS),
            (
                "privileged-node-repl-config.js",
                ASSET_PRIVILEGED_NODE_REPL_CONFIG_JS,
            ),
            ("privileged-node-repl.js", ASSET_PRIVILEGED_NODE_REPL_JS),
            ("realmChecks.js", ASSET_REALM_CHECKS_JS),
            ("tracing.js", ASSET_TRACING_JS),
            ("trusted-worker.js", ASSET_TRUSTED_WORKER_JS),
            ("worker-runtime.js", ASSET_WORKER_RUNTIME_JS),
        ];

        for (name, contents) in files {
            std::fs::write(dir.join(name), contents)
                .map_err(|e| format!("Failed writing embedded asset '{name}': {e}"))?;
        }

        // Materialize standalone fallback_modules/node_modules/@oai/{cua,sky}
        // (appended LAST in NODE_REPL_NODE_MODULE_DIRS so external @oai/* packages win first).
        let fallback_node_modules_dir = dir.join("fallback_modules").join("node_modules");
        let sky_dir = fallback_node_modules_dir.join("@oai").join("sky");
        let cua_dir = fallback_node_modules_dir.join("@oai").join("cua");
        std::fs::create_dir_all(&sky_dir)
            .map_err(|e| format!("Failed creating fallback @oai/sky dir: {e}"))?;
        std::fs::create_dir_all(&cua_dir)
            .map_err(|e| format!("Failed creating fallback @oai/cua dir: {e}"))?;

        let fallback_files: &[(&Path, &str, &str)] = &[
            (&sky_dir, "package.json", FALLBACK_SKY_PACKAGE_JSON),
            (
                &sky_dir,
                "accessibility_tree.js",
                FALLBACK_SKY_AX_TREE_JS,
            ),
            (&sky_dir, "repl.js", FALLBACK_SKY_REPL_JS),
            (&sky_dir, "index.js", FALLBACK_SKY_INDEX_JS),
            (&cua_dir, "package.json", FALLBACK_CUA_PACKAGE_JSON),
            (&cua_dir, "tinyskyAlt.js", FALLBACK_CUA_TINYSKY_ALT_JS),
            (&cua_dir, "index.js", FALLBACK_CUA_INDEX_JS),
        ];
        for (parent, name, contents) in fallback_files {
            std::fs::write(parent.join(name), contents)
                .map_err(|e| format!("Failed writing fallback module '{name}': {e}"))?;
        }

        let kernel_path = dir.join("kernel.js");
        let trusted_worker_path = dir.join("trusted-worker.js");
        Ok(Self {
            _temp_dir: temp_dir,
            dir,
            kernel_path,
            trusted_worker_path,
            fallback_node_modules_dir,
        })
    }
}

struct KernelProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_lines: Lines<BufReader<ChildStdout>>,
    pid: u32,
}

impl KernelProcess {
    async fn send(&mut self, msg: &HostToKernel) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "Kernel stdin is closed".to_string())?;
        let mut line = serde_json::to_string(msg)
            .map_err(|e| format!("Failed serializing HostToKernel message: {e}"))?;
        line.push('\n');
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| format!("Failed writing to kernel stdin: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("Failed flushing kernel stdin: {e}"))?;
        Ok(())
    }

    async fn read_next(&mut self) -> Result<Option<KernelToHost>, String> {
        loop {
            match self.stdout_lines.next_line().await {
                Ok(Some(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parsed: KernelToHost = serde_json::from_str(trimmed).map_err(|e| {
                        format!("Failed parsing kernel JSONL message '{trimmed}': {e}")
                    })?;
                    return Ok(Some(parsed));
                }
                Ok(None) => return Ok(None),
                Err(e) => return Err(format!("Failed reading kernel stdout: {e}")),
            }
        }
    }

    async fn shutdown(mut self) {
        // Closing stdin causes worker-runtime.js to exit(0) cleanly.
        drop(self.stdin.take());
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        let _ = self.child.kill().await;
    }
}

struct TrustedWorkerProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_lines: Lines<BufReader<ChildStdout>>,
    pipe_broker: NativePipeBroker,
    pipe_rx: mpsc::UnboundedReceiver<TrustedWorkerRequest>,
    private_keys_sent: bool,
}

impl TrustedWorkerProcess {
    async fn send_to_stdin(
        stdin: &mut Option<ChildStdin>,
        msg: &TrustedWorkerRequest,
    ) -> Result<(), String> {
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| "trusted-worker stdin is closed".to_string())?;
        let mut line = serde_json::to_string(msg)
            .map_err(|e| format!("Failed serializing TrustedWorkerRequest: {e}"))?;
        line.push('\n');
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| format!("Failed writing to trusted-worker stdin: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("Failed flushing trusted-worker stdin: {e}"))?;
        Ok(())
    }

    async fn send(&mut self, msg: &TrustedWorkerRequest) -> Result<(), String> {
        Self::send_to_stdin(&mut self.stdin, msg).await
    }

    async fn drain_pipe_events(&mut self) {
        while let Ok(ev) = self.pipe_rx.try_recv() {
            let _ = Self::send_to_stdin(&mut self.stdin, &ev).await;
        }
    }

    async fn read_next_forwarding_pipes(&mut self) -> Result<Option<TrustedWorkerToHost>, String> {
        loop {
            self.drain_pipe_events().await;
            enum Event {
                Pipe(TrustedWorkerRequest),
                Line(std::io::Result<Option<String>>),
            }
            let ev = tokio::select! {
                Some(pipe_ev) = self.pipe_rx.recv() => Event::Pipe(pipe_ev),
                line_res = self.stdout_lines.next_line() => Event::Line(line_res),
            };
            match ev {
                Event::Pipe(pipe_ev) => {
                    let _ = Self::send_to_stdin(&mut self.stdin, &pipe_ev).await;
                }
                Event::Line(Ok(Some(line))) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parsed: TrustedWorkerToHost =
                        serde_json::from_str(trimmed).map_err(|e| {
                            format!("Failed parsing trusted-worker JSONL '{trimmed}': {e}")
                        })?;
                    return Ok(Some(parsed));
                }
                Event::Line(Ok(None)) => return Ok(None),
                Event::Line(Err(e)) => {
                    return Err(format!("Failed reading trusted-worker stdout: {e}"));
                }
            }
        }
    }

    async fn shutdown(mut self) {
        self.pipe_broker.close_all().await;
        drop(self.stdin.take());
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        let _ = self.child.kill().await;
    }
}

/// Pausable execution deadline supporting nested `suspend_timeout` / `resume_timeout`.
struct PausableDeadline {
    remaining: Duration,
    running_since: Option<Instant>,
    suspend_depth: usize,
}

impl PausableDeadline {
    fn new(budget: Duration) -> Self {
        Self {
            remaining: budget,
            running_since: Some(Instant::now()),
            suspend_depth: 0,
        }
    }

    fn suspend(&mut self) {
        if self.suspend_depth == 0 {
            if let Some(started) = self.running_since.take() {
                self.remaining = self.remaining.saturating_sub(started.elapsed());
            }
        }
        self.suspend_depth += 1;
    }

    fn resume(&mut self) {
        if self.suspend_depth > 0 {
            self.suspend_depth -= 1;
            if self.suspend_depth == 0 {
                self.running_since = Some(Instant::now());
            }
        }
    }

    fn current_remaining(&self) -> Option<Duration> {
        if self.suspend_depth > 0 {
            return None;
        }
        let elapsed = self.running_since.map(|s| s.elapsed()).unwrap_or_default();
        Some(self.remaining.saturating_sub(elapsed))
    }

    async fn wait_expired(&self) {
        match self.current_remaining() {
            Some(rem) => tokio::time::sleep(rem).await,
            None => std::future::pending::<()>().await,
        }
    }
}

struct ThreadKernelState {
    kernel: Option<KernelProcess>,
    trusted_worker: Option<TrustedWorkerProcess>,
    /// Preserved across `js_reset`.
    extra_module_dirs: Vec<PathBuf>,
    last_activity: Instant,
    idle_reset: bool,
    busy: bool,
    active_leases: HashSet<String>,
}

impl Default for ThreadKernelState {
    fn default() -> Self {
        Self {
            kernel: None,
            trusted_worker: None,
            extra_module_dirs: Vec::new(),
            last_activity: Instant::now(),
            idle_reset: false,
            busy: false,
            active_leases: HashSet::new(),
        }
    }
}

/// Manages per-thread isolated JS kernels, trusted workers, native Rust trusted
/// service handlers, idle reaping, and module search directories.
pub struct JsRuntimeManager {
    config: Arc<NodeReplConfig>,
    assets: Arc<MaterializedAssets>,
    native_handlers: Arc<RwLock<HashMap<String, Arc<dyn TrustedServiceHandler>>>>,
    private_keys: Arc<RwLock<Option<HashMap<String, String>>>>,
    threads: Arc<Mutex<HashMap<String, Arc<Mutex<ThreadKernelState>>>>>,
    lease_to_thread: Arc<Mutex<HashMap<String, String>>>,
    config_manager: ConfigManager,
    elicitation: ComputerUseElicitationInterceptor,
    elicitation_callback: Arc<RwLock<Option<ElicitationCallback>>>,
    active_execs: ActiveExecRegistry,
    fetcher: AuthenticatedFetch,
    sandbox: SandboxConfig,
}

impl JsRuntimeManager {
    pub fn new(config: NodeReplConfig) -> Result<Self, String> {
        let assets = Arc::new(MaterializedAssets::materialize()?);
        let config_manager = ConfigManager::with_codex_cli(
            config.codex_home.clone(),
            config.codex_cli_path.clone(),
        );
        let elicitation = ComputerUseElicitationInterceptor::new(config_manager.clone());
        let active_execs = ActiveExecRegistry::new(config.active_exec_registry_dir.clone());
        let fetcher = AuthenticatedFetch::new(config.runtime_mode)?;
        let sandbox = SandboxConfig::from_config(&config);

        Ok(Self {
            config: Arc::new(config),
            assets,
            native_handlers: Arc::new(RwLock::new(HashMap::new())),
            private_keys: Arc::new(RwLock::new(None)),
            threads: Arc::new(Mutex::new(HashMap::new())),
            lease_to_thread: Arc::new(Mutex::new(HashMap::new())),
            config_manager,
            elicitation,
            elicitation_callback: Arc::new(RwLock::new(None)),
            active_execs,
            fetcher,
            sandbox,
        })
    }

    pub fn config(&self) -> &NodeReplConfig {
        &self.config
    }

    pub fn assets_dir(&self) -> &Path {
        &self.assets.dir
    }

    pub fn fallback_node_modules_dir(&self) -> &Path {
        &self.assets.fallback_node_modules_dir
    }

    /// Registers an in-process Rust `TrustedServiceHandler` for the given service name
    /// (e.g., `"sky"`). Registered native handlers take precedence over Node `trusted-worker.js`.
    pub fn register_trusted_service(
        &self,
        service: impl Into<String>,
        handler: Arc<dyn TrustedServiceHandler>,
    ) {
        let mut guard = self
            .native_handlers
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.insert(service.into(), handler);
    }

    pub fn set_elicitation_callback(&self, cb: ElicitationCallback) {
        let mut guard = self
            .elicitation_callback
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(cb);
    }

    /// One-shot setter for private keys received via stdin or `notifications/private_keys`.
    /// Returns `true` if set for the first time, `false` if already initialized.
    pub fn set_private_keys_once(&self, keys: HashMap<String, String>) -> bool {
        let mut guard = self
            .private_keys
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return false;
        }
        *guard = Some(keys);
        true
    }

    fn snapshot_private_keys(&self) -> HashMap<String, String> {
        self.private_keys
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_default()
    }

    fn has_any_trusted_rpc(&self) -> bool {
        if !self.config.trusted_services.is_empty() {
            return true;
        }
        !self
            .native_handlers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    async fn get_or_create_thread(&self, thread_id: &str) -> Arc<Mutex<ThreadKernelState>> {
        let mut map = self.threads.lock().await;
        Arc::clone(
            map.entry(thread_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(ThreadKernelState::default()))),
        )
    }

    pub async fn open_lease(&self, thread_id: Option<String>) -> (String, String) {
        let tid = thread_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("thread-{}", Uuid::new_v4()));
        let lease_id = format!("lease-{}", Uuid::new_v4());

        let thread = self.get_or_create_thread(&tid).await;
        {
            let mut state = thread.lock().await;
            state.active_leases.insert(lease_id.clone());
            state.last_activity = Instant::now();
        }
        self.lease_to_thread
            .lock()
            .await
            .insert(lease_id.clone(), tid.clone());

        (lease_id, tid)
    }

    pub async fn release_lease(&self, lease_id: &str) -> bool {
        let tid = self.lease_to_thread.lock().await.remove(lease_id);
        let Some(tid) = tid else {
            return false;
        };

        let thread = { self.threads.lock().await.get(&tid).cloned() };
        if let Some(thread) = thread {
            let mut state = thread.lock().await;
            state.active_leases.remove(lease_id);
            if state.active_leases.is_empty() && !state.busy {
                if let Some(k) = state.kernel.take() {
                    k.shutdown().await;
                }
                if let Some(tw) = state.trusted_worker.take() {
                    tw.shutdown().await;
                }
            }
        }
        true
    }

    /// Validates and registers a Node module search directory for a thread.
    /// Registered directories survive `js_reset`.
    pub async fn add_node_module_dir(
        &self,
        thread_id: &str,
        dir: &str,
    ) -> Result<PathBuf, String> {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Err("Module directory path must not be empty".to_string());
        }
        let path = PathBuf::from(trimmed);
        let meta = std::fs::metadata(&path).map_err(|e| {
            format!(
                "Module directory '{}' does not exist or is unreadable: {e}",
                trimmed
            )
        })?;
        if !meta.is_dir() {
            return Err(format!("Path '{}' is not a directory", trimmed));
        }

        let canonical = std::fs::canonicalize(&path).map_err(|e| {
            format!("Failed to canonicalize module directory '{}': {e}", trimmed)
        })?;

        for denied in &self.config.denied_paths {
            let denied_canon = std::fs::canonicalize(denied).unwrap_or_else(|_| denied.clone());
            if canonical == denied_canon || canonical.starts_with(&denied_canon) {
                return Err(format!(
                    "Module directory '{}' is inside a denied path",
                    canonical.display()
                ));
            }
        }

        let thread = self.get_or_create_thread(thread_id).await;
        let mut state = thread.lock().await;
        state.last_activity = Instant::now();
        if !state.extra_module_dirs.contains(&canonical) {
            state.extra_module_dirs.push(canonical.clone());
        }
        if let Some(kernel) = state.kernel.as_mut() {
            kernel
                .send(&HostToKernel::AddNodeModuleDir {
                    path: canonical.to_string_lossy().into_owned(),
                })
                .await?;
        }
        Ok(canonical)
    }

    /// Resets the kernel for `thread_id`, clearing all variables and state while
    /// preserving `extra_module_dirs`.
    pub async fn reset(&self, thread_id: &str) -> Result<(), String> {
        let thread = self.get_or_create_thread(thread_id).await;
        let mut state = thread.lock().await;
        if let Some(kernel) = state.kernel.take() {
            kernel.shutdown().await;
        }
        state.idle_reset = false;
        state.last_activity = Instant::now();
        Ok(())
    }

    /// Resets all currently active thread kernels (e.g. on global sandbox-state change).
    pub async fn reset_all_kernels(&self) {
        let snapshot: Vec<Arc<Mutex<ThreadKernelState>>> = {
            let guard = self.threads.lock().await;
            guard.values().cloned().collect()
        };
        for thread in snapshot {
            let mut state = thread.lock().await;
            if let Some(kernel) = state.kernel.take() {
                kernel.shutdown().await;
            }
            state.idle_reset = false;
        }
    }

    /// Spawns a background idle reaper that tears down inactive kernels after
    /// `config.idle_timeout_secs` (default 600s) and marks `idle_reset = true`.
    pub fn start_idle_reaper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let mgr = Arc::clone(self);
        let idle_secs = self.config.idle_timeout_secs;
        let check_interval = Duration::from_secs((idle_secs / 4).clamp(1, 15));
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(check_interval);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                mgr.reap_idle_kernels(Duration::from_secs(idle_secs)).await;
            }
        })
    }

    /// Reaps any thread kernel idle for at least `idle_threshold`.
    pub async fn reap_idle_kernels(&self, idle_threshold: Duration) -> usize {
        let snapshot: Vec<Arc<Mutex<ThreadKernelState>>> = {
            let guard = self.threads.lock().await;
            guard.values().cloned().collect()
        };
        let mut reaped = 0;
        for thread in snapshot {
            let mut state = thread.lock().await;
            if !state.busy
                && state.kernel.is_some()
                && state.last_activity.elapsed() >= idle_threshold
            {
                if let Some(kernel) = state.kernel.take() {
                    kernel.shutdown().await;
                }
                state.idle_reset = true;
                reaped += 1;
            }
        }
        reaped
    }

    /// Marks a thread as having been idle-reset (useful for tests).
    #[cfg(test)]
    pub async fn force_idle_reset_for_test(&self, thread_id: &str) {
        let thread = self.get_or_create_thread(thread_id).await;
        let mut state = thread.lock().await;
        if let Some(k) = state.kernel.take() {
            k.shutdown().await;
        }
        state.idle_reset = true;
    }

    /// Returns the list of extra module directories currently stored for `thread_id`.
    pub async fn extra_module_dirs(&self, thread_id: &str) -> Vec<PathBuf> {
        let thread = self.get_or_create_thread(thread_id).await;
        thread.lock().await.extra_module_dirs.clone()
    }

    fn build_sanitized_kernel_env(&self, extra_module_dirs: &[PathBuf]) -> HashMap<String, String> {
        let mut env = HashMap::new();
        let host_env: Vec<(String, String)> = std::env::vars().collect();
        let find_host_env = |target: &str| -> Option<(String, String)> {
            if let Some((k, v)) = host_env.iter().find(|(k, _)| k == target) {
                return Some((k.clone(), v.clone()));
            }
            host_env
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(target))
                .map(|(k, v)| (k.clone(), v.clone()))
        };

        let is_stripped = |key: &str| {
            STRIPPED_KERNEL_ENV_VARS
                .iter()
                .any(|s| s.eq_ignore_ascii_case(key))
        };

        for &key in BASELINE_KERNEL_ENV_VARS {
            if !is_stripped(key) {
                if let Some((actual_key, val)) = find_host_env(key) {
                    env.insert(actual_key, val);
                }
            }
        }

        let mut allowlisted_names: Vec<String> = Vec::new();
        for key in &self.config.untrusted_env_allowlist {
            if !is_stripped(key) {
                allowlisted_names.push(key.clone());
                if let Some((_, val)) = find_host_env(key) {
                    env.insert(key.clone(), val);
                }
            }
        }
        if !allowlisted_names.is_empty() {
            env.insert(
                "NODE_REPL_UNTRUSTED_ENV_ALLOWLIST".to_string(),
                allowlisted_names.join(","),
            );
        }

        // Combined module search directories (OS path delimiter `:` on Linux):
        // 1. Caller-configured NODE_REPL_NODE_MODULE_DIRS
        // 2. Thread extra_module_dirs added via js_add_node_module_dir
        // 3. Built-in fallback_modules/node_modules LAST so real @oai/* packages win first!
        let mut all_dirs: Vec<PathBuf> = Vec::new();
        for p in self
            .config
            .node_module_dirs
            .iter()
            .chain(extra_module_dirs.iter())
        {
            if !all_dirs.contains(p) {
                all_dirs.push(p.clone());
            }
        }
        if !all_dirs.contains(&self.assets.fallback_node_modules_dir) {
            all_dirs.push(self.assets.fallback_node_modules_dir.clone());
        }
        if let Ok(joined) = std::env::join_paths(&all_dirs) {
            env.insert(
                "NODE_REPL_NODE_MODULE_DIRS".to_string(),
                joined.to_string_lossy().into_owned(),
            );
        }

        if let Some(banner) = &self.config.js_banner {
            env.insert("NODE_REPL_JS_BANNER".to_string(), banner.clone());
        }
        if self.config.enable_audio {
            env.insert("NODE_REPL_ENABLE_AUDIO".to_string(), "1".to_string());
        }
        if self.has_any_trusted_rpc() {
            env.insert("NODE_REPL_TRUSTED_RPC_ENABLED".to_string(), "1".to_string());
        }

        env
    }

    async fn spawn_kernel(
        &self,
        session_id: &str,
        extra_module_dirs: &[PathBuf],
    ) -> Result<KernelProcess, String> {
        let node_path = self.config.resolve_node().map_err(|e| e.to_string())?;
        let working_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .into_owned();

        let node_args = vec![
            "--experimental-vm-modules".to_string(),
            "--no-warnings".to_string(),
            self.assets.kernel_path.to_string_lossy().into_owned(),
            "--session-id".to_string(),
            session_id.to_string(),
            "--working-dir".to_string(),
            working_dir,
        ];

        let (program, args) = self.sandbox.build_command_argv(&node_path, &node_args);
        let kernel_env = self.build_sanitized_kernel_env(extra_module_dirs);

        let mut cmd = Command::new(program);
        cmd.args(args)
            .env_clear()
            .envs(kernel_env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed spawning kernel.js process: {e}"))?;
        let pid = child.id().unwrap_or(0);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to acquire kernel stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to acquire kernel stdout".to_string())?;

        // kernel.js does NOT emit a `ready` message; it starts listening on stdin immediately.
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("kernel.js exited immediately with status {status}"));
        }

        Ok(KernelProcess {
            child,
            stdin: Some(stdin),
            stdout_lines: BufReader::new(stdout).lines(),
            pid,
        })
    }

    async fn spawn_trusted_worker(&self) -> Result<TrustedWorkerProcess, String> {
        let node_path = self.config.resolve_node().map_err(|e| e.to_string())?;
        let working_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .into_owned();

        let mut cmd = Command::new(&node_path);
        cmd.arg("--no-warnings")
            .arg(&self.assets.trusted_worker_path)
            .arg(&working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);

        let native_keys: HashSet<String> = self
            .native_handlers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        let external_services: HashMap<String, String> = self
            .config
            .trusted_services
            .iter()
            .filter(|(k, _)| !native_keys.contains(*k))
            .map(|(k, v)| (k.clone(), v.to_string_lossy().into_owned()))
            .collect();
        let services_json = serde_json::to_string(&external_services)
            .unwrap_or_else(|_| "{}".to_string());
        cmd.env("NODE_REPL_TRUSTED_SERVICES", services_json);

        if !self.config.node_module_dirs.is_empty() {
            if let Ok(joined) = std::env::join_paths(&self.config.node_module_dirs) {
                cmd.env("NODE_REPL_NODE_MODULE_DIRS", joined);
            }
        }
        if !self.config.trusted_code_paths.is_empty() {
            if let Ok(joined) = std::env::join_paths(&self.config.trusted_code_paths) {
                cmd.env("NODE_REPL_TRUSTED_CODE_PATHS", joined);
            }
        }
        if self.config.enable_audio {
            cmd.env("NODE_REPL_ENABLE_AUDIO", "1");
        }
        if self.config.trace_meta_enabled() {
            cmd.env("NODE_REPL_TRACE_META", "1");
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed spawning trusted-worker.js: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to acquire trusted-worker stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to acquire trusted-worker stdout".to_string())?;

        let (pipe_tx, pipe_rx) = mpsc::unbounded_channel();
        let pipe_broker =
            NativePipeBroker::new(self.config.native_pipe_connect_timeout_ms, pipe_tx);

        let mut worker = TrustedWorkerProcess {
            child,
            stdin: Some(stdin),
            stdout_lines: BufReader::new(stdout).lines(),
            pipe_broker,
            pipe_rx,
            private_keys_sent: false,
        };

        // trusted-worker.js does NOT emit a `ready` message; send private_keys first if present.
        let maybe_keys = self
            .private_keys
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(keys) = maybe_keys {
            worker
                .send(&TrustedWorkerRequest::PrivateKeys { keys })
                .await?;
            worker.private_keys_sent = true;
        }

        Ok(worker)
    }

    async fn handle_trusted_worker_side_request(
        &self,
        worker: &mut TrustedWorkerProcess,
        msg: TrustedWorkerToHost,
        side_outputs: Option<&mut ExecSideOutputs>,
        deadline: Option<&mut PausableDeadline>,
    ) -> Result<Option<TrustedWorkerToHost>, String> {
        match msg {
            TrustedWorkerToHost::ResponseMeta { response_meta, .. } => {
                if let (Some(out), Value::Object(map)) = (side_outputs, response_meta) {
                    for (k, v) in map {
                        out.response_meta.insert(k, v);
                    }
                }
                Ok(None)
            }

            TrustedWorkerToHost::ResponseMetaTrace { trace, .. } => {
                if let Some(out) = side_outputs {
                    out.trace = Some(trace);
                }
                Ok(None)
            }

            TrustedWorkerToHost::EmitImage { id, image_url, .. } => {
                let resp = match parse_emitted_image(&image_url) {
                    Ok(parsed) => {
                        if let Some(out) = side_outputs {
                            out.emitted_media.push(build_image_content(&parsed));
                        }
                        TrustedWorkerRequest::EmitImageResult {
                            id,
                            ok: true,
                            error: None,
                        }
                    }
                    Err(error) => TrustedWorkerRequest::EmitImageResult {
                        id,
                        ok: false,
                        error: Some(error),
                    },
                };
                worker.send(&resp).await?;
                Ok(None)
            }

            TrustedWorkerToHost::EmitAudio { id, audio_url, .. } => {
                let resp = if !self.config.enable_audio {
                    TrustedWorkerRequest::EmitAudioResult {
                        id,
                        ok: false,
                        error: Some(
                            "nodeRepl.emitAudio is disabled (set NODE_REPL_ENABLE_AUDIO=1 to enable)"
                                .to_string(),
                        ),
                    }
                } else {
                    match parse_emitted_audio(&audio_url) {
                        Ok(parsed) => {
                            if let Some(out) = side_outputs {
                                out.emitted_media.push(build_audio_content(&parsed));
                            }
                            TrustedWorkerRequest::EmitAudioResult {
                                id,
                                ok: true,
                                error: None,
                            }
                        }
                        Err(error) => TrustedWorkerRequest::EmitAudioResult {
                            id,
                            ok: false,
                            error: Some(error),
                        },
                    }
                };
                worker.send(&resp).await?;
                Ok(None)
            }

            TrustedWorkerToHost::ConfigAction { id, action, .. } => {
                let outcome: Result<Value, String> = match action {
                    ConfigAction::ReadToml { path } => self.config_manager.read_toml(&path),
                    ConfigAction::WriteToml { path, value } => self
                        .config_manager
                        .write_toml(&path, &value)
                        .map(|()| json!({})),
                    ConfigAction::ReadConfig {
                        cwd,
                        include_layers,
                    } => {
                        self.config_manager
                            .read_config(cwd.as_deref(), include_layers)
                            .await
                    }
                    ConfigAction::ReadConfigRequirements {} => {
                        self.config_manager.read_config_requirements().await
                    }
                    ConfigAction::WriteConfigValue {
                        key_path,
                        merge_strategy,
                        value,
                        expected_version,
                    } => {
                        self.config_manager
                            .write_config_value(
                                &key_path,
                                &merge_strategy,
                                &value,
                                expected_version.as_deref(),
                            )
                            .await
                    }
                    ConfigAction::BatchWriteConfig {
                        edits,
                        expected_version,
                        reload_user_config,
                    } => {
                        self.config_manager
                            .batch_write_config(
                                &edits,
                                expected_version.as_deref(),
                                reload_user_config,
                            )
                            .await
                    }
                };
                let resp = match outcome {
                    Ok(value) => TrustedWorkerRequest::PrivilegedResult {
                        id,
                        ok: true,
                        value: Some(value),
                        error: None,
                    },
                    Err(error) => TrustedWorkerRequest::PrivilegedResult {
                        id,
                        ok: false,
                        value: None,
                        error: Some(error),
                    },
                };
                worker.send(&resp).await?;
                Ok(None)
            }

            TrustedWorkerToHost::LaunchServicesAction {
                id,
                action,
                application_path,
                bundle_identifier,
                ..
            } => {
                let outcome = handle_launch_services_action(
                    &action,
                    application_path.as_deref(),
                    bundle_identifier.as_deref(),
                )
                .await;
                let resp = match outcome {
                    Ok(value) => TrustedWorkerRequest::PrivilegedResult {
                        id,
                        ok: true,
                        value: Some(value),
                        error: None,
                    },
                    Err(error) => TrustedWorkerRequest::PrivilegedResult {
                        id,
                        ok: false,
                        value: None,
                        error: Some(error),
                    },
                };
                worker.send(&resp).await?;
                Ok(None)
            }

            TrustedWorkerToHost::Elicit {
                id,
                message,
                requested_schema,
                meta,
                ..
            } => {
                let params = json!({
                    "message": message,
                    "requestedSchema": requested_schema,
                    "_meta": meta,
                });
                let resp = match self.elicitation.intercept(&params) {
                    ElicitationOutcome::Resolved(result) => elicitation_value_to_result(id, result),
                    ElicitationOutcome::NeedsClientElicitation => {
                        let cb = self
                            .elicitation_callback
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        match cb {
                            Some(callback) => match callback(params.clone()).await {
                                Ok(result) => {
                                    let _ = self
                                        .elicitation
                                        .maybe_persist_client_response(&params, &result);
                                    elicitation_value_to_result(id, result)
                                }
                                Err(error) => TrustedWorkerRequest::ElicitationResult {
                                    id,
                                    ok: false,
                                    action: None,
                                    content: None,
                                    meta: None,
                                    error: Some(error),
                                },
                            },
                            None => TrustedWorkerRequest::ElicitationResult {
                                id,
                                ok: false,
                                action: None,
                                content: None,
                                meta: None,
                                error: Some(
                                    "Client elicitation is not available in this session"
                                        .to_string(),
                                ),
                            },
                        }
                    }
                };
                worker.send(&resp).await?;
                Ok(None)
            }

            TrustedWorkerToHost::AuthenticatedFetch { id, request, .. } => {
                let keys = self.snapshot_private_keys();
                let resp = match self
                    .fetcher
                    .execute(
                        &request.url,
                        Some(request.method.as_str()),
                        &request.headers,
                        request.body_base64.as_deref(),
                        &keys,
                    )
                    .await
                {
                    Ok(out) => TrustedWorkerRequest::AuthenticatedFetchResult {
                        id,
                        ok: true,
                        response: Some(AuthenticatedFetchResponse {
                            status: out.status,
                            status_text: Some(out.status_text),
                            headers: out.headers,
                            body_base64: Some(out.body_base64),
                        }),
                        error: None,
                    },
                    Err(error) => TrustedWorkerRequest::AuthenticatedFetchResult {
                        id,
                        ok: false,
                        response: None,
                        error: Some(error),
                    },
                };
                worker.send(&resp).await?;
                Ok(None)
            }

            TrustedWorkerToHost::AuthenticatedFetchCancel { .. } => Ok(None),

            TrustedWorkerToHost::OtelLogs { exec_id, records } => {
                for rec in records {
                    tracing::debug!(
                        exec_id = %exec_id,
                        event = %rec.name,
                        attributes = %rec.attributes,
                        "trusted-worker otel log"
                    );
                }
                Ok(None)
            }

            TrustedWorkerToHost::NativePipeRequest { id, op } => {
                let resp = match op {
                    NativePipeRequestOp::Connect { path, timeout_ms } => {
                        match worker.pipe_broker.connect(&path, timeout_ms).await {
                            Ok(connection_id) => TrustedWorkerRequest::NativePipeResponse {
                                id,
                                ok: true,
                                result: Some(json!({ "connection_id": connection_id })),
                                error: None,
                            },
                            Err(error) => TrustedWorkerRequest::NativePipeResponse {
                                id,
                                ok: false,
                                result: None,
                                error: Some(error),
                            },
                        }
                    }
                    NativePipeRequestOp::Write {
                        connection_id,
                        data_base64,
                    } => match worker.pipe_broker.write(&connection_id, &data_base64).await {
                        Ok(()) => TrustedWorkerRequest::NativePipeResponse {
                            id,
                            ok: true,
                            result: Some(json!({ "ok": true })),
                            error: None,
                        },
                        Err(error) => TrustedWorkerRequest::NativePipeResponse {
                            id,
                            ok: false,
                            result: None,
                            error: Some(error),
                        },
                    },
                    NativePipeRequestOp::Close { connection_id } => {
                        match worker.pipe_broker.close(&connection_id).await {
                            Ok(()) => TrustedWorkerRequest::NativePipeResponse {
                                id,
                                ok: true,
                                result: Some(json!({ "ok": true })),
                                error: None,
                            },
                            Err(error) => TrustedWorkerRequest::NativePipeResponse {
                                id,
                                ok: false,
                                result: None,
                                error: Some(error),
                            },
                        }
                    }
                };
                worker.send(&resp).await?;
                Ok(None)
            }

            TrustedWorkerToHost::SuspendTimeout { .. } => {
                if let Some(d) = deadline {
                    d.suspend();
                }
                Ok(None)
            }

            TrustedWorkerToHost::ResumeTimeout { .. } => {
                if let Some(d) = deadline {
                    d.resume();
                }
                Ok(None)
            }

            other => Ok(Some(other)),
        }
    }

    async fn call_trusted_worker_service(
        &self,
        state: &mut ThreadKernelState,
        req_id: String,
        exec_id: String,
        service: String,
        request: Value,
        request_meta: Option<Value>,
        side_outputs: &mut ExecSideOutputs,
        deadline: &mut PausableDeadline,
    ) -> Result<TrustedServiceReply, String> {
        if state.trusted_worker.is_none() {
            state.trusted_worker = Some(self.spawn_trusted_worker().await?);
        }
        let worker = state.trusted_worker.as_mut().unwrap();

        if !worker.private_keys_sent {
            let maybe_keys = self
                .private_keys
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(keys) = maybe_keys {
                worker
                    .send(&TrustedWorkerRequest::PrivateKeys { keys })
                    .await?;
                worker.private_keys_sent = true;
            }
        }

        let form_elicitation_supported = self
            .elicitation_callback
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();

        worker
            .send(&TrustedWorkerRequest::Service {
                id: req_id.clone(),
                exec_id,
                service,
                request,
                request_meta,
                form_elicitation_supported: Some(form_elicitation_supported),
                cloud_browser_auth_relay_version: None,
                gaas_browser_config: None,
            })
            .await?;

        loop {
            let next_msg = tokio::select! {
                _ = deadline.wait_expired() => {
                    return Err("Execution timed out waiting for trusted service response".to_string());
                }
                res = worker.read_next_forwarding_pipes() => res?,
            };
            let Some(msg) = next_msg else {
                return Err("trusted-worker.js exited unexpectedly".to_string());
            };
            if let Some(terminal) = self
                .handle_trusted_worker_side_request(
                    worker,
                    msg,
                    Some(side_outputs),
                    Some(deadline),
                )
                .await?
            {
                if let TrustedWorkerToHost::TrustedServiceResponse {
                    id,
                    ok,
                    value,
                    error,
                    error_kind,
                    output,
                    content_items,
                } = terminal
                {
                    if id == req_id {
                        return Ok(TrustedServiceReply {
                            ok,
                            value,
                            error,
                            error_kind,
                            output,
                            content_items,
                        });
                    }
                }
            }
        }
    }

    async fn run_trusted_worker_hooks(
        &self,
        state: &mut ThreadKernelState,
        hook_id: String,
        exec_id: String,
        request_meta: Option<Value>,
        side_outputs: &mut ExecSideOutputs,
        deadline: &mut PausableDeadline,
    ) -> Result<TrustedServiceReply, String> {
        let Some(worker) = state.trusted_worker.as_mut() else {
            return Ok(TrustedServiceReply {
                ok: true,
                value: Some(Value::Null),
                error: None,
                error_kind: None,
                output: Vec::new(),
                content_items: Vec::new(),
            });
        };

        let form_elicitation_supported = self
            .elicitation_callback
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();

        worker
            .send(&TrustedWorkerRequest::RunHooks {
                id: hook_id.clone(),
                exec_id,
                request_meta,
                form_elicitation_supported: Some(form_elicitation_supported),
                cloud_browser_auth_relay_version: None,
                gaas_browser_config: None,
            })
            .await?;

        loop {
            let next_msg = tokio::select! {
                _ = deadline.wait_expired() => {
                    return Err("Execution timed out while running trusted service hooks".to_string());
                }
                res = worker.read_next_forwarding_pipes() => res?,
            };
            let Some(msg) = next_msg else {
                return Ok(TrustedServiceReply {
                    ok: true,
                    value: Some(Value::Null),
                    error: None,
                    error_kind: None,
                    output: Vec::new(),
                    content_items: Vec::new(),
                });
            };
            if let Some(terminal) = self
                .handle_trusted_worker_side_request(
                    worker,
                    msg,
                    Some(side_outputs),
                    Some(deadline),
                )
                .await?
            {
                if let TrustedWorkerToHost::TrustedServiceResponse {
                    id,
                    ok,
                    value,
                    error,
                    error_kind,
                    output,
                    content_items,
                } = terminal
                {
                    if id == hook_id {
                        return Ok(TrustedServiceReply {
                            ok,
                            value,
                            error,
                            error_kind,
                            output,
                            content_items,
                        });
                    }
                }
            }
        }
    }

    /// Executes a JavaScript cell in the persistent ESM kernel for `thread_id`.
    pub async fn exec(
        &self,
        thread_id: &str,
        code: &str,
        timeout_ms: Option<u64>,
        request_meta: Option<Value>,
        traceparent: Option<String>,
    ) -> Result<ExecOutput, String> {
        let thread = self.get_or_create_thread(thread_id).await;
        let mut state = thread.lock().await;

        if state.idle_reset {
            state.idle_reset = false;
            state.last_activity = Instant::now();
            return Err(IDLE_RESET_ERROR.to_string());
        }

        state.busy = true;
        state.last_activity = Instant::now();

        let result = self
            .exec_locked(
                &mut state,
                thread_id,
                code,
                timeout_ms,
                request_meta,
                traceparent,
            )
            .await;

        state.busy = false;
        state.last_activity = Instant::now();
        result
    }

    async fn exec_locked(
        &self,
        state: &mut ThreadKernelState,
        thread_id: &str,
        code: &str,
        timeout_ms: Option<u64>,
        request_meta: Option<Value>,
        traceparent: Option<String>,
    ) -> Result<ExecOutput, String> {
        if state.kernel.is_none() {
            let kernel = self
                .spawn_kernel(thread_id, &state.extra_module_dirs)
                .await?;
            state.kernel = Some(kernel);
        }

        // Eagerly spawn trusted-worker only if there are configured services NOT handled natively in Rust.
        let has_external_trusted_services = {
            let native = self
                .native_handlers
                .read()
                .unwrap_or_else(|e| e.into_inner());
            self.config
                .trusted_services
                .keys()
                .any(|k| !native.contains_key(k))
        };
        if !self.config.lazy_trusted_worker
            && has_external_trusted_services
            && state.trusted_worker.is_none()
        {
            state.trusted_worker = Some(self.spawn_trusted_worker().await?);
        }

        // Merge traceparent into request_meta if provided separately.
        let effective_request_meta = match (request_meta, traceparent) {
            (Some(Value::Object(mut map)), Some(tp)) => {
                map.entry("traceparent".to_string())
                    .or_insert_with(|| Value::String(tp));
                Some(Value::Object(map))
            }
            (None, Some(tp)) => Some(json!({ "traceparent": tp })),
            (meta, _) => meta,
        };

        let exec_id = Uuid::new_v4().to_string();
        let started_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let wall_start = Instant::now();
        let pid = state.kernel.as_ref().map(|k| k.pid).unwrap_or(0);

        let active_guard = self
            .active_execs
            .register(ActiveExecRecord {
                exec_id: exec_id.clone(),
                pid,
                thread_id: thread_id.to_string(),
                started_at_ms,
                source: None,
                request_meta: effective_request_meta.clone(),
            })
            .ok();

        let form_elicitation_supported = self
            .elicitation_callback
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();

        if let Some(kernel) = state.kernel.as_mut() {
            if let Err(e) = kernel
                .send(&HostToKernel::Exec {
                    id: exec_id.clone(),
                    code: code.to_string(),
                    request_meta: effective_request_meta.clone(),
                    form_elicitation_supported: Some(form_elicitation_supported),
                    cloud_browser_auth_relay_version: None,
                    gaas_browser_config: None,
                })
                .await
            {
                if let Some(k) = state.kernel.take() {
                    k.shutdown().await;
                }
                return Err(e);
            }
        }

        let timeout_budget = Duration::from_millis(
            timeout_ms.unwrap_or(self.config.default_exec_timeout_ms),
        );
        let mut deadline = PausableDeadline::new(timeout_budget);
        let mut side_outputs = ExecSideOutputs {
            emitted_media: Vec::new(),
            response_meta: Map::new(),
            trace: None,
        };
        let mut submitted_code_duration_ms: Option<u64> = None;

        loop {
            let select_outcome = {
                let kernel = state
                    .kernel
                    .as_mut()
                    .ok_or_else(|| "Kernel process disappeared unexpectedly".to_string())?;
                tokio::select! {
                    _ = deadline.wait_expired() => None,
                    res = kernel.read_next() => Some(res),
                }
            };

            let next_msg = match select_outcome {
                Some(res) => res,
                None => {
                    if let Some(k) = state.kernel.take() {
                        k.shutdown().await;
                    }
                    drop(active_guard);
                    return Err(format!(
                        "JavaScript execution timed out after {}ms (kernel reset)",
                        timeout_budget.as_millis()
                    ));
                }
            };

            let msg = match next_msg {
                Ok(Some(m)) => m,
                Ok(None) => {
                    state.kernel = None;
                    return Err("Kernel process exited unexpectedly during execution".to_string());
                }
                Err(e) => {
                    if let Some(k) = state.kernel.take() {
                        k.shutdown().await;
                    }
                    return Err(e);
                }
            };

            match msg {
                KernelToHost::ExecRedactedSource { id, source } if id == exec_id => {
                    if let Some(guard) = &active_guard {
                        let _ = guard.update_source(source);
                    }
                }
                KernelToHost::ExecRedactedSource { .. } => {}

                KernelToHost::SubmittedCodeComplete {
                    exec_id: done_exec_id,
                    execution_duration_ms,
                } if done_exec_id == exec_id => {
                    submitted_code_duration_ms = execution_duration_ms;
                }
                KernelToHost::SubmittedCodeComplete { .. } => {}

                KernelToHost::EmitImage { id, image_url, .. } => {
                    let resp = match parse_emitted_image(&image_url) {
                        Ok(parsed) => {
                            side_outputs.emitted_media.push(build_image_content(&parsed));
                            HostToKernel::EmitImageResult {
                                id,
                                ok: true,
                                error: None,
                            }
                        }
                        Err(error) => HostToKernel::EmitImageResult {
                            id,
                            ok: false,
                            error: Some(error),
                        },
                    };
                    if let Some(kernel) = state.kernel.as_mut() {
                        kernel.send(&resp).await?;
                    }
                }

                KernelToHost::EmitAudio { id, audio_url, .. } => {
                    let resp = if !self.config.enable_audio {
                        HostToKernel::EmitAudioResult {
                            id,
                            ok: false,
                            error: Some(
                                "nodeRepl.emitAudio is disabled (set NODE_REPL_ENABLE_AUDIO=1 to enable)"
                                    .to_string(),
                            ),
                        }
                    } else {
                        match parse_emitted_audio(&audio_url) {
                            Ok(parsed) => {
                                side_outputs.emitted_media.push(build_audio_content(&parsed));
                                HostToKernel::EmitAudioResult {
                                    id,
                                    ok: true,
                                    error: None,
                                }
                            }
                            Err(error) => HostToKernel::EmitAudioResult {
                                id,
                                ok: false,
                                error: Some(error),
                            },
                        }
                    };
                    if let Some(kernel) = state.kernel.as_mut() {
                        kernel.send(&resp).await?;
                    }
                }

                KernelToHost::TrustedServiceRequest {
                    id: rpc_id,
                    exec_id: rpc_exec_id,
                    service,
                    request,
                } => {
                    let native_handler = self
                        .native_handlers
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&service)
                        .cloned();

                    let reply = if let Some(handler) = native_handler {
                        match handler
                            .handle_rpc(&service, request, effective_request_meta.as_ref())
                            .await
                        {
                            Ok(val) => TrustedServiceReply {
                                ok: true,
                                value: Some(val),
                                error: None,
                                error_kind: None,
                                output: Vec::new(),
                                content_items: Vec::new(),
                            },
                            Err(err) => TrustedServiceReply {
                                ok: false,
                                value: None,
                                error: Some(err),
                                error_kind: None,
                                output: Vec::new(),
                                content_items: Vec::new(),
                            },
                        }
                    } else if self.config.trusted_services.contains_key(&service) {
                        match self
                            .call_trusted_worker_service(
                                state,
                                rpc_id.clone(),
                                rpc_exec_id,
                                service,
                                request,
                                effective_request_meta.clone(),
                                &mut side_outputs,
                                &mut deadline,
                            )
                            .await
                        {
                            Ok(res) => res,
                            Err(err) => TrustedServiceReply {
                                ok: false,
                                value: None,
                                error: Some(err),
                                error_kind: None,
                                output: Vec::new(),
                                content_items: Vec::new(),
                            },
                        }
                    } else {
                        TrustedServiceReply {
                            ok: false,
                            value: None,
                            error: Some(format!("Unknown trusted service '{service}'")),
                            error_kind: None,
                            output: Vec::new(),
                            content_items: Vec::new(),
                        }
                    };

                    if let Some(kernel) = state.kernel.as_mut() {
                        kernel
                            .send(&HostToKernel::TrustedServiceResponse {
                                id: rpc_id,
                                ok: reply.ok,
                                value: reply.value,
                                error: reply.error,
                                error_kind: reply.error_kind,
                                output: reply.output,
                                content_items: reply.content_items,
                            })
                            .await?;
                    }
                }

                KernelToHost::TrustedServiceHooks {
                    id: hook_id,
                    exec_id: hook_exec_id,
                } => {
                    let reply = match self
                        .run_trusted_worker_hooks(
                            state,
                            hook_id.clone(),
                            hook_exec_id,
                            effective_request_meta.clone(),
                            &mut side_outputs,
                            &mut deadline,
                        )
                        .await
                    {
                        Ok(res) => res,
                        Err(err) => TrustedServiceReply {
                            ok: false,
                            value: None,
                            error: Some(err),
                            error_kind: None,
                            output: Vec::new(),
                            content_items: Vec::new(),
                        },
                    };
                    if let Some(kernel) = state.kernel.as_mut() {
                        kernel
                            .send(&HostToKernel::TrustedServiceResponse {
                                id: hook_id,
                                ok: reply.ok,
                                value: reply.value,
                                error: reply.error,
                                error_kind: reply.error_kind,
                                output: reply.output,
                                content_items: reply.content_items,
                            })
                            .await?;
                    }
                }

                KernelToHost::ExecResult {
                    id,
                    ok,
                    output,
                    named_outputs,
                    content_items,
                    error,
                    error_kind,
                } if id == exec_id => {
                    let dur = submitted_code_duration_ms
                        .unwrap_or_else(|| wall_start.elapsed().as_millis() as u64);
                    return Ok(ExecOutput {
                        ok,
                        output,
                        named_outputs,
                        content_items,
                        emitted_media: side_outputs.emitted_media,
                        error,
                        error_kind,
                        trace: side_outputs.trace,
                        duration_ms: dur,
                        response_meta: side_outputs.response_meta,
                    });
                }
                KernelToHost::ExecResult { .. } => {}
            }
        }
    }

    pub async fn turn_ended(
        &self,
        thread_id: &str,
        session_id: &str,
        turn_id: &str,
    ) -> Result<(), String> {
        let handlers: Vec<Arc<dyn TrustedServiceHandler>> = self
            .native_handlers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();

        for handler in handlers {
            if let Err(e) = handler.on_turn_ended(session_id, turn_id).await {
                tracing::warn!("Native trusted service on_turn_ended error: {e}");
            }
        }

        let thread = { self.threads.lock().await.get(thread_id).cloned() };
        if let Some(thread) = thread {
            let mut state = thread.lock().await;
            if let Some(worker) = state.trusted_worker.as_mut() {
                let req_id = format!("turn-{}", Uuid::new_v4());
                worker
                    .send(&TrustedWorkerRequest::TurnEnded {
                        id: req_id.clone(),
                        exec_id: Some(req_id.clone()),
                        event: json!({
                            "event": "turn_ended",
                            "session_id": session_id,
                            "turn_id": turn_id,
                        }),
                    })
                    .await?;
                let timeout = Duration::from_secs(10);
                let _ = tokio::time::timeout(timeout, async {
                    while let Ok(Some(msg)) = worker.read_next_forwarding_pipes().await {
                        if let Ok(Some(TrustedWorkerToHost::TurnEndedResult { id })) = self
                            .handle_trusted_worker_side_request(worker, msg, None, None)
                            .await
                        {
                            if id == req_id {
                                break;
                            }
                        }
                    }
                })
                .await;
            }
        }

        Ok(())
    }

    pub async fn shutdown_all(&self) {
        let threads: Vec<Arc<Mutex<ThreadKernelState>>> = {
            let mut guard = self.threads.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for thread in threads {
            let mut state = thread.lock().await;
            if let Some(k) = state.kernel.take() {
                k.shutdown().await;
            }
            if let Some(tw) = state.trusted_worker.take() {
                tw.shutdown().await;
            }
        }
    }
}

fn elicitation_value_to_result(id: String, value: Value) -> TrustedWorkerRequest {
    let action = value
        .get("action")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let content = value.get("content").cloned();
    let meta = value.get("_meta").cloned();
    TrustedWorkerRequest::ElicitationResult {
        id,
        ok: true,
        action,
        content,
        meta,
        error: None,
    }
}

async fn handle_launch_services_action(
    action: &str,
    application_path: Option<&str>,
    bundle_identifier: Option<&str>,
) -> Result<Value, String> {
    if action != "open_application" {
        return Err(format!("Unsupported LaunchServices action '{action}'"));
    }
    let target = application_path
        .or(bundle_identifier)
        .ok_or_else(|| "open_application requires application_path or bundle_identifier".to_string())?;

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if let Some(bundle_id) = bundle_identifier {
            cmd.arg("-b").arg(bundle_id);
        } else if let Some(path) = application_path {
            cmd.arg("-a").arg(path);
        }
        let status = cmd
            .status()
            .await
            .map_err(|e| format!("Failed launching application '{target}': {e}"))?;
        if !status.success() {
            return Err(format!("open exited with status {status}"));
        }
        return Ok(json!({ "opened": true }));
    }

    #[cfg(not(target_os = "macos"))]
    {
        let program = if let Some(path) = application_path {
            path
        } else {
            return Err(format!(
                "bundleIdentifier '{target}' is only supported on macOS"
            ));
        };
        Command::new(program)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed launching application '{program}': {e}"))?;
        Ok(json!({ "opened": true }))
    }
}

/// Helper to build a default text summary when a cell fails.
pub fn format_exec_error(error: Option<&str>, stack: Option<&str>) -> String {
    match (error, stack) {
        (Some(err), Some(st)) if !st.is_empty() && !st.contains(err) => format!("{err}\n{st}"),
        (_, Some(st)) if !st.is_empty() => st.to_string(),
        (Some(err), _) => err.to_string(),
        (None, _) => "JavaScript execution failed".to_string(),
    }
}

/// Helper function to create an in-process JSON value stub if needed by tests.
#[allow(dead_code)]
pub fn ok_service_ack() -> Value {
    json!({ "ok": true })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockSkyService;

    impl TrustedServiceHandler for MockSkyService {
        fn handle_rpc<'a>(
            &'a self,
            _service: &'a str,
            request: Value,
            _request_meta: Option<&'a Value>,
        ) -> ServiceFuture<'a> {
            Box::pin(async move {
                match request.get("type").and_then(Value::as_str) {
                    Some("setup") => Ok(json!({
                        "target": "linux",
                        "methods": [
                            "list_apps",
                            "list_windows",
                            "get_window_state",
                            "click",
                            "drag",
                            "scroll",
                            "press_key",
                            "type_characters",
                            "type_text",
                            "perform_secondary_action",
                            "drag_handle"
                        ]
                    })),
                    Some("execute") => {
                        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
                        match method {
                            "list_windows" => Ok(json!([
                                {
                                    "id": 42,
                                    "app": "demo-app",
                                    "title": "Demo Window",
                                    "x": 0,
                                    "y": 0,
                                    "width": 800,
                                    "height": 600,
                                    "focused": true,
                                    "modal": false
                                }
                            ])),
                            "list_apps" => Ok(json!([
                                {
                                    "id": "demo-app",
                                    "name": "Demo App",
                                    "windows": [{
                                        "id": 42,
                                        "app": "demo-app",
                                        "title": "Demo Window",
                                        "x": 0,
                                        "y": 0,
                                        "width": 800,
                                        "height": 600,
                                        "focused": true,
                                        "modal": false
                                    }]
                                }
                            ])),
                            "get_window_state" => Ok(json!({
                                "window": {
                                    "id": 42,
                                    "app": "demo-app",
                                    "title": "Demo Window",
                                    "x": 0,
                                    "y": 0,
                                    "width": 800,
                                    "height": 600,
                                    "focused": true,
                                    "modal": false
                                },
                                "ax_tree": {
                                    "id": "e1",
                                    "role": "push button",
                                    "name": "Save",
                                    "states": ["enabled", "focusable"],
                                    "actions": ["press", "showContextMenu"],
                                    "children": []
                                },
                                "ax_tree_source": "at_spi",
                                "screenshots": [{
                                    "filepath": "/tmp/shot.png",
                                    "data_url": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
                                }]
                            })),
                            "type_characters" => Ok(json!(5)),
                            _ => Ok(json!({ "ok": true, "method": method })),
                        }
                    }
                    _ => Err(format!("Unsupported mock sky request: {request}")),
                }
            })
        }
    }

    #[test]
    fn materialize_writes_all_nine_exact_assets_and_fallback_modules() {
        let assets = MaterializedAssets::materialize().unwrap();
        for name in [
            "package.json",
            "diagnostics.js",
            "kernel.js",
            "meriyah.umd.min.js",
            "privileged-node-repl-config.js",
            "privileged-node-repl.js",
            "realmChecks.js",
            "tracing.js",
            "trusted-worker.js",
            "worker-runtime.js",
        ] {
            assert!(
                assets.dir.join(name).is_file(),
                "missing materialized asset: {name}"
            );
        }
        assert!(assets
            .fallback_node_modules_dir
            .join("@oai/sky/repl.js")
            .is_file());
        assert!(assets
            .fallback_node_modules_dir
            .join("@oai/cua/tinyskyAlt.js")
            .is_file());
    }

    #[tokio::test]
    async fn add_node_module_dir_validates_and_persists_across_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let mod_dir = tmp.path().join("mods");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let denied_dir = tmp.path().join("denied");
        std::fs::create_dir_all(&denied_dir).unwrap();
        let not_a_dir = tmp.path().join("file.txt");
        std::fs::write(&not_a_dir, "hello").unwrap();

        let mut cfg = NodeReplConfig::default();
        cfg.codex_home = tmp.path().join("codex-home");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");
        cfg.denied_paths = vec![denied_dir.clone()];

        let mgr = JsRuntimeManager::new(cfg).unwrap();

        assert!(mgr.add_node_module_dir("default", "").await.is_err());
        assert!(
            mgr.add_node_module_dir("default", "/nonexistent/node_repl_dir_xyz")
                .await
                .is_err()
        );
        assert!(
            mgr.add_node_module_dir("default", not_a_dir.to_str().unwrap())
                .await
                .is_err()
        );
        assert!(
            mgr.add_node_module_dir("default", denied_dir.to_str().unwrap())
                .await
                .is_err()
        );

        let added = mgr
            .add_node_module_dir("default", mod_dir.to_str().unwrap())
            .await
            .unwrap();
        let added2 = mgr
            .add_node_module_dir("default", mod_dir.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(added, added2);
        assert_eq!(mgr.extra_module_dirs("default").await.len(), 1);

        mgr.reset("default").await.unwrap();
        assert_eq!(mgr.extra_module_dirs("default").await, vec![added]);
    }

    #[tokio::test]
    async fn idle_reset_returns_exact_error_without_executing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = NodeReplConfig::default();
        cfg.codex_home = tmp.path().join("codex-home");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");

        let mgr = JsRuntimeManager::new(cfg).unwrap();
        mgr.force_idle_reset_for_test("t1").await;

        let err = mgr
            .exec("t1", "console.log('should not run')", None, None, None)
            .await
            .unwrap_err();
        assert_eq!(err, IDLE_RESET_ERROR);
    }

    #[tokio::test]
    async fn exact_kernel_exec_persists_bindings_emits_media_and_runs_fallback_cua_sky() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = NodeReplConfig::default();
        cfg.disable_sandbox = true;
        cfg.codex_home = tmp.path().join("codex-home");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");

        let mgr = JsRuntimeManager::new(cfg).unwrap();
        mgr.register_trusted_service("sky", Arc::new(MockSkyService));

        // 1. Basic persistence across cells + nodeRepl.write + console.log
        let r1 = mgr
            .exec(
                "t-exact",
                "let counter = 41; console.log('init'); nodeRepl.write('named-val', 'slot1');",
                Some(15_000),
                None,
                None,
            )
            .await
            .unwrap();
        assert!(r1.ok, "cell 1 failed: {:?}", r1.error);
        assert_eq!(r1.output, "init");
        assert_eq!(r1.named_outputs, vec!["named-val"]);

        let r2 = mgr
            .exec(
                "t-exact",
                "counter += 1; console.log(counter);",
                Some(15_000),
                None,
                None,
            )
            .await
            .unwrap();
        assert!(r2.ok, "cell 2 failed: {:?}", r2.error);
        assert_eq!(r2.output, "42");

        // 2. Fallback @oai/cua/tinyskyAlt + @oai/sky/repl + native SkyService + emitImage
        let r3 = mgr
            .exec(
                "t-exact",
                r#"
                await import("@oai/cua/tinyskyAlt");
                const apps = await cua.listApps({ emit: false });
                const app = await cua.getApp({ windowId: 42 });
                const res = await app.getAXStateAndScreenshot();
                const typed = await app.typeCharacters("hello");
                let selectErr = null;
                try { await app.selectText(); } catch (e) { selectErr = e.message; }
                console.log(JSON.stringify({
                  appCount: apps.length,
                  hasSave: res.state.includes("Save"),
                  typed: typed.charactersSent,
                  selectErr
                }));
                "#,
                Some(15_000),
                None,
                None,
            )
            .await
            .unwrap();
        assert!(r3.ok, "cell 3 failed: {:?}", r3.error);
        assert!(
            r3.output.contains(r#""hasSave":true"#),
            "unexpected output: {}",
            r3.output
        );
        assert!(
            r3.output.contains(r#""typed":5"#),
            "unexpected output: {}",
            r3.output
        );
        assert!(
            r3.output.contains("selectText is unavailable on Linux."),
            "unexpected output: {}",
            r3.output
        );
        assert_eq!(r3.emitted_media.len(), 1);
        assert_eq!(r3.emitted_media[0]["type"], "image");
        assert_eq!(r3.emitted_media[0]["mimeType"], "image/png");

        mgr.shutdown_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn exact_trusted_worker_hooks_config_meta_pipe_and_dynamic_module_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let trusted_root = tmp.path().join("trusted_pkg");
        std::fs::create_dir_all(&trusted_root).unwrap();

        let service_js = trusted_root.join("echo-service.mjs");
        std::fs::write(
            &service_js,
            r#"
let hooksRegistered = false;
let turnEndedSeen = false;
export async function handleRpc(request) {
  if (!hooksRegistered) {
    hooksRegistered = true;
    nodeRepl.addAfterSubmittedCodeHook({
      timeoutMs: 2000,
      async run() {
        nodeRepl.emitContentItem("hook-item-ok");
      },
    });
    nodeRepl.addTurnEndedHandler({
      timeoutMs: 2000,
      async run(event) {
        if (event && event.turn_id === "turn-99") {
          turnEndedSeen = true;
        }
      },
    });
  }
  if (request.op === "check_all") {
    await nodeRepl.config.writeToml("plugin/state.toml", { hello: "world" });
    const toml = await nodeRepl.config.readToml("plugin/state.toml");
    await nodeRepl.config.writeValue({
      keyPath: "custom.flag",
      mergeStrategy: "upsert",
      value: true,
    });
    const cfg = await nodeRepl.config.read();
    nodeRepl.setResponseMeta({ customMeta: "yes" });
    nodeRepl.otel.log("test.event", { ok: true });
    await nodeRepl.withSuspendedTimeout(async () => {});
    const conn = await nodeRepl.nativePipe.createConnection(request.sockPath);
    const echoed = await new Promise((resolve, reject) => {
      conn.on("data", (buf) => resolve(buf.toString("utf8")));
      conn.on("error", reject);
      conn.write(Buffer.from("ping-pipe"));
    });
    conn.end();
    return {
      tomlHello: toml.hello,
      cfgFlag: cfg.config.custom.flag,
      echoed,
      turnEndedSeen,
    };
  }
  if (request.op === "was_turn_ended") {
    return { turnEndedSeen };
  }
  return { echo: request };
}
"#,
        )
        .unwrap();

        // Start a real Unix domain socket echo server to verify NativePipeBroker wire format.
        let sock_path = tmp.path().join("echo.sock");
        let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
        let sock_task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 128];
                if let Ok(n) = stream.read(&mut buf).await {
                    let _ = stream.write_all(&buf[..n]).await;
                }
            }
        });

        // Create a dynamic node_modules dir to test add_node_module_dir with exact `path` field.
        let extra_nm = tmp.path().join("extra").join("node_modules");
        let extra_pkg = extra_nm.join("hello-pkg");
        std::fs::create_dir_all(&extra_pkg).unwrap();
        std::fs::write(
            extra_pkg.join("package.json"),
            r#"{"name":"hello-pkg","type":"module","main":"./index.js"}"#,
        )
        .unwrap();
        std::fs::write(extra_pkg.join("index.js"), "export const greeting = 'hi-dynamic';\n")
            .unwrap();

        let mut cfg = NodeReplConfig::default();
        cfg.disable_sandbox = true;
        cfg.enable_audio = true;
        cfg.trace_meta = Some(json!("1"));
        cfg.codex_home = tmp.path().join("codex-home");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");
        cfg.trusted_services
            .insert("echo".to_string(), service_js.clone());
        cfg.trusted_code_paths.push(trusted_root.clone());

        let mgr = JsRuntimeManager::new(cfg).unwrap();

        let code = format!(
            r#"
            const res = await nodeRepl.rpc("echo", {{ op: "check_all", sockPath: {} }});
            await nodeRepl.emitAudio("data:audio/wav;base64,UklGRg==");
            console.log(JSON.stringify(res));
            "#,
            serde_json::to_string(sock_path.to_str().unwrap()).unwrap()
        );

        let out = mgr
            .exec("tw-thread", &code, Some(15_000), None, None)
            .await
            .unwrap();
        assert!(out.ok, "trusted-worker exec failed: {:?}", out.error);
        assert!(
            out.output.contains(r#""tomlHello":"world""#),
            "output: {}",
            out.output
        );
        assert!(
            out.output.contains(r#""cfgFlag":true"#),
            "output: {}",
            out.output
        );
        assert!(
            out.output.contains(r#""echoed":"ping-pipe""#),
            "output: {}",
            out.output
        );
        assert_eq!(out.content_items, vec!["hook-item-ok"]);
        assert_eq!(out.response_meta.get("customMeta"), Some(&json!("yes")));
        assert!(out.trace.is_some(), "expected response_meta_trace");
        assert_eq!(out.emitted_media.len(), 1);
        assert_eq!(out.emitted_media[0]["type"], "audio");
        assert_eq!(out.emitted_media[0]["mimeType"], "audio/wav");

        // Verify turn_ended reaches trusted-worker.js with exact { type: "turn_ended", event }
        mgr.turn_ended("tw-thread", "sess-99", "turn-99")
            .await
            .unwrap();
        let after_turn = mgr
            .exec(
                "tw-thread",
                r#"console.log(JSON.stringify(await nodeRepl.rpc("echo", { op: "was_turn_ended" })));"#,
                Some(15_000),
                None,
                None,
            )
            .await
            .unwrap();
        assert!(after_turn.ok, "after_turn failed: {:?}", after_turn.error);
        assert!(
            after_turn.output.contains(r#""turnEndedSeen":true"#),
            "output: {}",
            after_turn.output
        );

        // Verify add_node_module_dir sends exact `{ type: "add_node_module_dir", path }` to live kernel.js
        mgr.add_node_module_dir("tw-thread", extra_nm.to_str().unwrap())
            .await
            .unwrap();
        let dyn_mod = mgr
            .exec(
                "tw-thread",
                r#"const m = await import("hello-pkg"); console.log(m.greeting);"#,
                Some(15_000),
                None,
                None,
            )
            .await
            .unwrap();
        assert!(dyn_mod.ok, "dynamic import failed: {:?}", dyn_mod.error);
        assert_eq!(dyn_mod.output, "hi-dynamic");

        let _ = sock_task.await;
        mgr.shutdown_all().await;
    }
}
