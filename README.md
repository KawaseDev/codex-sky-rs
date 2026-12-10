<div align="center">

<img src="assets/logo.png" width="220" alt="codex-sky-rs" />

# codex-sky-rs

**1-to-1 Rust reimplementation of Codex Sky Computer Use (`sky_linux_x64` + `@oai/sky` + `@oai/cua` + `node_repl` + `@oai/cua-repl`).**

[![Rust 2024](https://img.shields.io/badge/Rust-2024_Edition-F97316?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Wayland / Hyprland](https://img.shields.io/badge/Wayland-Hyprland-22D3EE?style=for-the-badge&logo=wayland&logoColor=black)](#architecture)
[![X11 Pure Rust](https://img.shields.io/badge/X11-Pure_Rust_x11rb-334155?style=for-the-badge&logo=xorg&logoColor=white)](#architecture)
[![AT-SPI2 D-Bus](https://img.shields.io/badge/AT--SPI2-Pure_Rust_D--Bus-10B981?style=for-the-badge)](#architecture)
[![MCP 2025-11-25](https://img.shields.io/badge/MCP-2025--11--25-6366F1?style=for-the-badge)](#mcp-configuration)
[![License: MIT](https://img.shields.io/badge/License-MIT-EAB308?style=for-the-badge)](LICENSE)

</div>

---

## What It Is

`codex-sky-rs` is a complete, ground-up Rust workspace that reproduces **every layer** of OpenAI's Codex Sky Computer Use runtime (`cua_node`) 1-to-1 — wire protocols, assets, instruction templates, accessibility pruning, multi-format clipboard, virtual cursor overlay, MCP stdio server, and persistent JS execution kernel — with **in-process Rust `SkyService` dispatch** and **native Wayland/Hyprland + X11** Linux desktop control.

- **Zero external C `libX11` / `libdbus` / `libatspi` linkage** — X11 (`XTEST`, `SendEvent`, `XComposite`, `XFixes`, `XRender`, `XShape`), D-Bus 1.0 (`SASL EXTERNAL`, Unix & abstract sockets), and AT-SPI2 are all pure Rust.
- **1:1 wire & asset parity** — ships the exact 48×48 cursor PNG, all 14 `@oai/cua` `tinysky-alt` docs, all 30 `@oai/cua-repl` instruction templates, and all 9 `node_repl` JS worker assets (`kernel.js`, `trusted-worker.js`, `meriyah.umd.min.js`, etc.).
- **Dual-mode interop** — runs **100% standalone** via its built-in fallback `@oai/{cua,sky}` shim + in-process Rust `SkyService`, **or** loads real upstream `@oai/cua` / `@oai/sky` / `@oai/browser-desktop` modules seamlessly via `NODE_REPL_NODE_MODULE_DIRS`.
- **First-class Wayland/Hyprland & X11** — `--client x11-full-desktop` (default 1:1 upstream behavior), `--client wayland`, or `OAI_SKY_LINUX_CLIENT=auto` with automatic desktop session environment hydration for stripped GUI MCP hosts.

---

## Architecture

```text
+------------------------------------------------------------------------------+
|                                Agent Harnesses                               |
|        Antigravity  |  Codex  |  Claude  |  Cursor  |  Zed  |  VS Code       |
+--------------------------------------+---------------------------------------+
                                       |  MCP stdio (JSON-RPC 2.0)
                                       v
+------------------------------------------------------------------------------+
|  cua_repl  (crates/cua-repl)                                                 |
|  Synthesizes NODE_REPL_TOOL_OVERRIDES, allowlists, banner & 30 instructions  |
+--------------------------------------+---------------------------------------+
                                       |  spawns + forwards signals
                                       v
+------------------------------------------------------------------------------+
|  node_repl  (crates/node-repl)                                               |
|  MCP tools: js | js_add_node_module_dir | js_reset | turn_ended              |
|  - Persistent ESM VM kernel (kernel.js + meriyah) w/ top-level await         |
|  - Dual-worker JSONL IPC + NativePipeBroker + ConfigManager + Elicitation    |
|  - 30s pausable execution timeout + 600s idle reaper + imageDetail: original |
+-----------------------+------------------------------------+-----------------+
                        |                                    |
     nodeRepl.rpc("sky")| (in-process Rust)                  | external services
                        v                                    v
+--------------------------------------------+  +------------------------------+
|  sky-core  (crates/sky-core)               |  |  trusted-worker.js           |
|  - SkyService::handle_rpc (Linux/Mac/Win)  |  |  @oai/browser-desktop, etc.  |
|  - ActionSettler + 0-based ElementIds      |  +------------------------------+
|  - Bottom-up AX pruning & condensed format |
|  - PulseAudio / ffmpeg 24kHz WAV audio     |
+-----------------------+--------------------+
                        |  NDJSON server framing (OAI_SKY_LINUX_BIN)
                        v
+------------------------------------------------------------------------------+
|  sky_linux  (crates/sky-linux)                                               |
|  22 commands + hidden SKYCLIP1 clipboard_owner + EOF held-key teardown       |
|  +-----------------------+  +-----------------------+  +-------------------+ |
|  |  X11 (x11rb)          |  |  Wayland / Hyprland   |  |  AT-SPI2 (D-Bus)  | |
|  |  XTEST / SendEvent    |  |  Hyprland Unix IPC    |  |  Pure-Rust D-Bus  | |
|  |  XComposite / XFixes  |  |  grim + wl-clipboard  |  |  13 state bits    | |
|  |  Virtual Cursor 60Hz  |  |  evdev / uinput       |  |  5000 nodes / 64d | |
|  |  INCR Multi-Format    |  |  Env auto-hydration   |  |  Verified Paste   | |
|  +-----------------------+  +-----------------------+  +-------------------+ |
+------------------------------------------------------------------------------+
```

---

## Crate Matrix

| Crate | Replaces | Highlights |
| :--- | :--- | :--- |
| [`crates/sky-protocol`](crates/sky-protocol) | Shared wire schemas | FullDesktop, Window, Window2, Window3, Desktop, `SkyServiceRequest`, `WireMedia`, `ServerErrorCode` (`-10000..-10020`) |
| [`crates/sky-linux`](crates/sky-linux) | `sky_linux_x64` | Native `sky_linux` binary: X11/XTEST/XComposite/XFixes/virtual cursor, pure-Rust D-Bus + AT-SPI2, `INCR` + `SKYCLIP1` clipboard, Wayland/Hyprland backend |
| [`crates/sky-core`](crates/sky-core) | `@oai/sky` | `ActionSettler`, 0-based `ElementIds`, bottom-up AX tree condensation, `LinuxAudioRecorder`, `SkyLinuxTransport`, `MacSkyBackend`, `WindowsSkyBackend`, `SkyService` |
| [`crates/cua-core`](crates/cua-core) | `@oai/cua` | `TinySkyAlt`, serialized `BootstrapEmitter`, 7-step confirmation & CAPTCHA policy, Linux/Mac/Windows app bindings, `BrowserApi` + `parse_tab_mention`, `TinySkyVisionOnly` |
| [`crates/node-repl`](crates/node-repl) | `node_repl` | Native `node_repl` MCP binary: all 9 exact JS worker assets, JSONL IPC, Unix socket `NativePipeBroker`, `ConfigManager`, `ActiveExecRegistry`, in-process Rust `SkyService` |
| [`crates/cua-repl`](crates/cua-repl) | `@oai/cua-repl` | Native `cua_repl` launcher binary: all 30 instruction files, `NODE_REPL_TOOL_OVERRIDES` synthesis, signal forwarding |

---

## Quick Install

Build all 3 release binaries (`sky_linux`, `node_repl`, `cua_repl`), install them into `~/.local/bin`, install the Antigravity skill (`codex-sky`), and register the MCP server in `~/.gemini/config/mcp_config.json`:

```bash
git clone https://github.com/KawaseDev/codex-sky-rs.git
cd codex-sky-rs
./install.sh
```

Or build & test manually:

```bash
cargo test --workspace
cargo build --release --workspace
```

---

## MCP Configuration

### Antigravity (`~/.gemini/config/mcp_config.json`)

```json
{
  "mcpServers": {
    "codex-sky": {
      "command": "/home/kawase/.local/bin/cua_repl",
      "args": [],
      "disabled": false,
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/kawase/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/kawase/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

### Example Session Inside `js`

```javascript
// 1. Discover running apps & windows
const state = await cua.getState();

// 2. Bind a window and inspect condensed AT-SPI2 tree + screenshot
const app = await cua.getApp({ windowId: state.apps[0].windows[0].id });
await app.getAXStateAndScreenshot();

// 3. Interact semantically by 0-based element index or coordinates
await app.click(0);
await app.typeText("hello from rust", 1);
await app.pressKey("Return");
```

---

## Key Environment Variables

| Variable | Effect |
| :--- | :--- |
| `CUA_REPL_ENABLED_SURFACES` | Required by `cua_repl`: `computer`, `browser`, or `computer,browser` |
| `CUA_REPL_NODE_REPL_PATH` | Absolute path to `node_repl` binary (or auto-resolves sibling `node_repl`) |
| `OAI_SKY_LINUX_BIN` | Override path to `sky_linux` binary |
| `OAI_SKY_LINUX_CLIENT` | Backend mode: `x11-full-desktop` (default), `wayland`, or `auto` |
| `SKY_LINUX_WINDOW_CURSOR` | Enable 60 Hz X11 animated virtual cursor overlay |
| `SKY_ENABLE_AUDIO` / `NODE_REPL_ENABLE_AUDIO` | Set both to `1` to enable PulseAudio/`ffmpeg` 24 kHz WAV recording |
| `NODE_REPL_NODE_MODULE_DIRS` | Path-delimited extra `node_modules` dirs (takes precedence over built-in `@oai` fallback) |
| `NODE_REPL_USE_NODE_SKY` | Set to `1` to delegate `sky` RPCs to Node `trusted-worker.js` instead of in-process Rust `SkyService` |

---

## License

MIT
