<div align="center">

<br />

<img src="assets/logo.png" width="210" alt="codex-sky-rs" />

<h1>codex-sky-rs</h1>

<p>
  <strong>Full 1-to-1 Rust reimplementation of Codex Sky Computer Use</strong><br />
  <code>sky_linux</code> &middot; <code>@oai/sky</code> &middot; <code>@oai/cua</code> &middot; <code>node_repl</code> &middot; <code>@oai/cua-repl</code>
</p>

<p>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024_Edition-F97316?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 2024" /></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/Wayland-Hyprland-22D3EE?style=for-the-badge&logo=wayland&logoColor=black" alt="Wayland / Hyprland" /></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/X11-Pure_Rust_x11rb-334155?style=for-the-badge&logo=xorg&logoColor=white" alt="X11 Pure Rust" /></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/AT--SPI2-Pure_Rust_D--Bus-10B981?style=for-the-badge" alt="AT-SPI2 Pure Rust" /></a>
  <a href="#harness-install-guides"><img src="https://img.shields.io/badge/MCP-2025--11--25-6366F1?style=for-the-badge" alt="MCP 2025-11-25" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-EAB308?style=for-the-badge" alt="MIT License" /></a>
</p>

<p>
  <a href="#quick-install">Quick Install</a> &bull;
  <a href="#harness-install-guides">Harness Guides (10)</a> &bull;
  <a href="#architecture">Architecture</a> &bull;
  <a href="#workspace-crates">Crates &amp; Binaries</a> &bull;
  <a href="#usage--js-api">JS API</a> &bull;
  <a href="#environment-variables">Env Vars</a>
</p>

<br />

</div>

---

## Why `codex-sky-rs`

OpenAI's official Codex Sky Computer Use stack (`cua_node`) ships as an X11-only helper binary plus a multi-package Node runtime. `codex-sky-rs` rebuilds the **entire stack 1-to-1 in Rust 2024** with zero external C X11/D-Bus/AT-SPI linkage, first-class Wayland/Hyprland support, and exact wire/asset parity:

- **1-to-1 drop-in at every layer** — `sky_linux` (drop-in for `OAI_SKY_LINUX_BIN`), `node_repl` (drop-in for `CUA_REPL_NODE_REPL_PATH`), and `cua_repl` (drop-in for `@oai/cua-repl`).
- **Zero C `libX11` / `libdbus` / `libatspi` deps** — X11 (`XTEST`, `SendEvent`, `XComposite`, `XFixes`, `XRender`, `XShape`), D-Bus 1.0 (`SASL EXTERNAL`, Unix & abstract sockets), and AT-SPI2 are written in pure Rust.
- **Native Wayland/Hyprland + X11** — works on Hyprland out of the box (`OAI_SKY_LINUX_CLIENT=auto`) and auto-hydrates stripped desktop env vars (`WAYLAND_DISPLAY`, `HYPRLAND_INSTANCE_SIGNATURE`, `DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`) when launched from GUI MCP hosts.
- **In-process Rust `SkyService` + full upstream interop** — runs completely standalone with its built-in `@oai/{cua,sky}` fallback shim, or loads real upstream `@oai/cua` / `@oai/sky` / `@oai/browser-desktop` packages untouched via `NODE_REPL_NODE_MODULE_DIRS`.
- **Exact upstream assets bundled** — includes the exact 48&times;48 cursor PNG, all 14 `@oai/cua` `tinysky-alt` docs, all 30 `@oai/cua-repl` instruction files, and all 9 `node_repl` JS worker assets (`kernel.js`, `trusted-worker.js`, `meriyah.umd.min.js`, etc.).

---

## Requirements

| Requirement | Notes |
| :--- | :--- |
| **Rust 1.85+ (2024 Edition)** | Needed to compile from source (`rustup update stable`) |
| **Node.js &ge; 22.22** | Used by `node_repl`'s isolated ESM VM kernel (`--experimental-vm-modules`) |
| **Linux Desktop** | **Wayland/Hyprland** (`grim`, `wl-copy`/`wl-paste`, optional `/dev/uinput`) or **X11** (pure Rust `x11rb`) |
| **Optional Audio** | `pactl` + `ffmpeg` (only if `SKY_ENABLE_AUDIO=1` and `NODE_REPL_ENABLE_AUDIO=1`) |

---

## Quick Install

Clone and run `./install.sh` to build all 3 release binaries (`sky_linux`, `node_repl`, `cua_repl`), install them into `~/.local/bin`, install the `codex-sky` skill, and patch your MCP config:

```bash
git clone https://github.com/KawaseDev/codex-sky-rs.git
cd codex-sky-rs

# Default: build + install binaries + Antigravity MCP & skill
./install.sh

# Or target specific harnesses:
./install.sh --antigravity --codex --claude-code --cursor --opencode

# Or install into every detected harness on your machine:
./install.sh --all

# Binaries + skill only (skip touching MCP configs):
./install.sh --binaries-only
```

Manual Cargo build & test:

```bash
cargo test --workspace
cargo build --release --workspace
install -m 755 target/release/{sky_linux,node_repl,cua_repl} ~/.local/bin/
```

---

## Harness Install Guides

> Replace `/home/USER` below with your actual `$HOME` path (most MCP hosts do not expand `~` in JSON/TOML).

| Harness | Config File | Format | Auto-installer Flag |
| :--- | :--- | :--- | :--- |
| **Antigravity** | `~/.gemini/config/mcp_config.json` | `mcpServers` JSON | `--antigravity` *(default)* |
| **OpenAI Codex CLI / App** | `~/.codex/config.toml` | `[mcp_servers.*]` TOML | `--codex` |
| **Claude Code** | `~/.claude.json` or `.mcp.json` | `claude mcp add` / JSON | `--claude-code` |
| **Claude Desktop** | `~/.config/Claude/claude_desktop_config.json` | `mcpServers` JSON | `--claude-desktop` |
| **Cursor** | `~/.cursor/mcp.json` | `mcpServers` JSON | `--cursor` |
| **Windsurf** | `~/.codeium/windsurf/mcp_config.json` | `mcpServers` JSON | `--windsurf` |
| **OpenCode** | `~/.config/opencode/opencode.json` | `mcp` (`local`) JSON | `--opencode` |
| **Gemini CLI** | `~/.gemini/settings.json` | `mcpServers` JSON | `--gemini` |
| **Zed** | `~/.config/zed/settings.json` | `context_servers` JSON | `--zed` |
| **VS Code (Copilot)** | `~/.config/Code/User/mcp.json` or `.vscode/mcp.json` | `servers` (`stdio`) JSON | `--vscode` |

### Antigravity

Config path: `~/.gemini/config/mcp_config.json`

```json
{
  "mcpServers": {
    "codex-sky": {
      "command": "/home/USER/.local/bin/cua_repl",
      "args": [],
      "disabled": false,
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

Skill installation (done automatically by `./install.sh`):

```bash
mkdir -p ~/.agents/skills/codex-sky ~/.gemini/config/skills
cp skills/codex-sky/SKILL.md ~/.agents/skills/codex-sky/SKILL.md
ln -sfn ~/.agents/skills/codex-sky ~/.gemini/config/skills/codex-sky
```

### OpenAI Codex CLI / Codex Desktop

Config path: `~/.codex/config.toml`

```toml
[mcp_servers.codex-sky]
command = "/home/USER/.local/bin/cua_repl"
args = []
startup_timeout_sec = 120

[mcp_servers.codex-sky.env]
CUA_REPL_ENABLED_SURFACES = "computer"
CUA_REPL_NODE_REPL_PATH = "/home/USER/.local/bin/node_repl"
OAI_SKY_LINUX_BIN = "/home/USER/.local/bin/sky_linux"
OAI_SKY_LINUX_CLIENT = "auto"
```

> **Tip (drop-in replacement for Codex's built-in `sky_linux_x64`)**: You can also keep Codex's native `cua_repl` and simply export `OAI_SKY_LINUX_BIN=/home/USER/.local/bin/sky_linux` + `OAI_SKY_LINUX_CLIENT=auto` to get Wayland/Hyprland support inside Codex's own computer-use plugin.

<details>
<summary><strong>Claude Code</strong> (CLI or <code>~/.claude.json</code> / <code>.mcp.json</code>)</summary>

Via CLI:

```bash
claude mcp add-json --scope user codex-sky '{
  "command": "/home/USER/.local/bin/cua_repl",
  "args": [],
  "env": {
    "CUA_REPL_ENABLED_SURFACES": "computer",
    "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
    "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
    "OAI_SKY_LINUX_CLIENT": "auto"
  }
}'
```

Or add to `~/.claude.json` (or project `.mcp.json`):

```json
{
  "mcpServers": {
    "codex-sky": {
      "type": "stdio",
      "command": "/home/USER/.local/bin/cua_repl",
      "args": [],
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

Optional skill install for Claude Code:

```bash
mkdir -p ~/.claude/skills/codex-sky
cp skills/codex-sky/SKILL.md ~/.claude/skills/codex-sky/SKILL.md
```

</details>

<details>
<summary><strong>Claude Desktop</strong> (<code>~/.config/Claude/claude_desktop_config.json</code>)</summary>

Config path:
- Linux: `~/.config/Claude/claude_desktop_config.json`
- macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`

```json
{
  "mcpServers": {
    "codex-sky": {
      "command": "/home/USER/.local/bin/cua_repl",
      "args": [],
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

</details>

<details>
<summary><strong>Cursor</strong> (<code>~/.cursor/mcp.json</code> or <code>.cursor/mcp.json</code>)</summary>

Config path: `~/.cursor/mcp.json` (global) or `.cursor/mcp.json` (workspace)

```json
{
  "mcpServers": {
    "codex-sky": {
      "command": "/home/USER/.local/bin/cua_repl",
      "args": [],
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

</details>

<details>
<summary><strong>Windsurf</strong> (<code>~/.codeium/windsurf/mcp_config.json</code>)</summary>

Config path: `~/.codeium/windsurf/mcp_config.json`

```json
{
  "mcpServers": {
    "codex-sky": {
      "command": "/home/USER/.local/bin/cua_repl",
      "args": [],
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

</details>

<details>
<summary><strong>OpenCode</strong> (<code>~/.config/opencode/opencode.json</code>)</summary>

Config path: `~/.config/opencode/opencode.json`

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "codex-sky": {
      "type": "local",
      "command": ["/home/USER/.local/bin/cua_repl"],
      "enabled": true,
      "environment": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

</details>

<details>
<summary><strong>Gemini CLI</strong> (<code>~/.gemini/settings.json</code>)</summary>

Config path: `~/.gemini/settings.json`

```json
{
  "mcpServers": {
    "codex-sky": {
      "command": "/home/USER/.local/bin/cua_repl",
      "args": [],
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

</details>

<details>
<summary><strong>Zed</strong> (<code>~/.config/zed/settings.json</code>)</summary>

Config path: `~/.config/zed/settings.json`

```json
{
  "context_servers": {
    "codex-sky": {
      "command": {
        "path": "/home/USER/.local/bin/cua_repl",
        "args": [],
        "env": {
          "CUA_REPL_ENABLED_SURFACES": "computer",
          "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
          "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
          "OAI_SKY_LINUX_CLIENT": "auto"
        }
      }
    }
  }
}
```

</details>

<details>
<summary><strong>VS Code (GitHub Copilot MCP)</strong> (<code>~/.config/Code/User/mcp.json</code> or <code>.vscode/mcp.json</code>)</summary>

Config path: `~/.config/Code/User/mcp.json` (user) or `.vscode/mcp.json` (workspace)

```json
{
  "servers": {
    "codex-sky": {
      "type": "stdio",
      "command": "/home/USER/.local/bin/cua_repl",
      "args": [],
      "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": "/home/USER/.local/bin/node_repl",
        "OAI_SKY_LINUX_BIN": "/home/USER/.local/bin/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto"
      }
    }
  }
}
```

</details>

---

## Architecture

```text
+------------------------------------------------------------------------------+
|                                Agent Harnesses                               |
|  Antigravity | Codex | Claude | Cursor | Windsurf | OpenCode | Gemini | Zed  |
|                                  | VS Code |                                 |
+--------------------------------------+---------------------------------------+
                                       |  MCP stdio (JSON-RPC 2.0)
                                       v
+------------------------------------------------------------------------------+
|  cua_repl  (crates/cua-repl)                                                 |
|  30 embedded instructions -> synthesizes NODE_REPL_TOOL_OVERRIDES & banner   |
+--------------------------------------+---------------------------------------+
                                       |  spawns + forwards SIGINT/SIGTERM/HUP
                                       v
+------------------------------------------------------------------------------+
|  node_repl  (crates/node-repl)                                               |
|  MCP tools: js | js_add_node_module_dir | js_reset | turn_ended              |
|  - Exact 9 JS worker assets (kernel.js + meriyah.umd.min.js + worker-runtime)|
|  - Persistent top-level-await VM cells, 30s pausable timeout, 600s reaper    |
|  - NativePipeBroker (Unix sockets), ConfigManager, Elicitation, ActiveExecs  |
+-----------------------+------------------------------------+-----------------+
                        |                                    |
     nodeRepl.rpc("sky")| (in-process Rust)                  | external Node services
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
|  |  X11 (pure x11rb)     |  |  Wayland / Hyprland   |  |  AT-SPI2 (D-Bus)  | |
|  |  XTEST / SendEvent    |  |  Hyprland Unix IPC    |  |  Pure-Rust D-Bus  | |
|  |  XComposite / XFixes  |  |  grim + wl-clipboard  |  |  13 state bits    | |
|  |  60Hz Virtual Cursor  |  |  evdev / uinput       |  |  5000 nodes / 64d | |
|  |  INCR Multi-Format    |  |  Env auto-hydration   |  |  Verified Paste   | |
|  +-----------------------+  +-----------------------+  +-------------------+ |
+------------------------------------------------------------------------------+
```

---

## Workspace Crates

| Crate | Replaces | Binary | Responsibility |
| :--- | :--- | :--- | :--- |
| [`sky-protocol`](crates/sky-protocol) | Shared wire schemas | — | FullDesktop, Window, Window2, Window3, Desktop, `SkyServiceRequest`, `WireMedia`, `ServerErrorCode` (`-10000..-10020`) |
| [`sky-linux`](crates/sky-linux) | `sky_linux_x64` | `sky_linux` (~4.4 MB) | Pure-Rust X11 (`XTEST`, `SendEvent`, `XComposite`, `XFixes`, 240 Hz frosted-glass virtual cursor), pure-Rust D-Bus + AT-SPI2, multi-format `INCR` + `SKYCLIP1` clipboard, exact 48&times;48 cursor PNG, Wayland/Hyprland backend + `zwlr_layer_shell_v1` second-cursor overlay |
| [`sky-mac`](crates/sky-mac) | `Codex Computer Use.app` (`SkyComputerUseService`) | `sky_mac` (~5.1 MB) | `CodexComputerUseIPC-5` 4-byte-LE JSON-RPC 2.0 daemon (`-10000..-10032`), 9-stage AX pipeline & diffing, 190+ `XKeysym` map, 5 s user-intervention debounce, 24 kHz WAV audio, embedded 45 `LensSequence` PNGs + 7 `AppInstructions` + `Appshot.wav`, macOS FFI |
| [`sky-windows`](crates/sky-windows) | `codex-computer-use.exe` + `codex-computer-use-swift.exe` | `sky_windows` (~2.4 MB) | Window2 + Window3 (`window_protocol_version: 1`) + Full Desktop (`SKY_WINDOWS_FULL_DESKTOP=1`) NDJSON & 4-byte-LE native pipe server, 11-stage UIA pipeline/diffing/pagination, `CF_HTML`, DPI normalization, exact Direct2D cursor Bezier geometry, `appshot_wave.wav`, 24 kHz WASAPI WAV, Escape exit `130` |
| [`sky-core`](crates/sky-core) | `@oai/sky` | — | `ActionSettler`, 0-based `ElementIds`, bottom-up AX tree pruning/formatting, PulseAudio/`ffmpeg` audio + `SKY_AUDIO_MODEL_ALLOWLIST`, `SkyLinuxTransport`, `MacSkyBackend`, `WindowsSkyBackend`, `SkyService` |
| [`cua-core`](crates/cua-core) | `@oai/cua` | — | `TinySkyAlt`, serialized `BootstrapEmitter`, 7-step confirmation & CAPTCHA policy, Linux/Mac/Windows app bindings, `BrowserApi` + strict `parse_tab_mention`, `TinySkyVisionOnly`, 14 `tinysky-alt` docs |
| [`node-repl`](crates/node-repl) | `node_repl` | `node_repl` (~12 MB) | MCP stdio server (`js`, `js_add_node_module_dir`, `js_reset`, `turn_ended`), all 9 exact JS worker assets, JSONL IPC, Unix socket `NativePipeBroker`, host services, in-process Rust `SkyService` |
| [`cua-repl`](crates/cua-repl) | `@oai/cua-repl` | `cua_repl` (~658 KB) | Launcher + all 30 instruction files, `NODE_REPL_TOOL_OVERRIDES` / allowlist / banner synthesis, signal forwarding |

---

## Usage & JS API

### Persistent `js` MCP Session

```javascript
// 1. Discover apps & open windows
const state = await cua.getState();

// 2. Bind a window and inspect condensed AT-SPI2 tree + screenshot
const app = await cua.getApp({ windowId: state.apps[0].windows[0].id });
await app.getAXStateAndScreenshot();

// 3. Semantic AT-SPI2 interaction (0-based element indices) or window-relative coords
await app.click(0);
await app.typeText("hello from rust", 1);
await app.pressKey("ctrl+s");
await app.scroll(2, "down", { pixels: 400 });
await app.drag([100, 120], [420, 360]);

// 4. Full-desktop primitives via cua.computer
const shots = await cua.computer.get_screenshot();
await nodeRepl.emitImage(shots[0].bytes);
```

### Standalone `sky_linux` CLI & NDJSON Server

```bash
# One-shot commands
sky_linux --client auto list_windows
sky_linux --client auto list_apps
sky_linux --client auto --mouse-size-px 24 get_screenshot

# Persistent NDJSON server (all 21 commands + key_down/key_up/clipboard_*)
printf '{"id":1,"command":"list_windows","input":{}}\n' | sky_linux --client auto server
```

### Upstream `@oai/*` Interop Mode

Point `NODE_REPL_NODE_MODULE_DIRS` at an existing Codex/ChatGPT `cua_node/lib/node_modules` directory to run upstream `@oai/cua` and `@oai/browser-desktop` directly on top of the Rust `cua_repl` + `node_repl` + `SkyService` + `sky_linux` stack:

```bash
CUA_REPL_ENABLED_SURFACES=computer,browser \
NODE_REPL_NODE_MODULE_DIRS=/usr/lib/chatgpt/resources/cua_node/lib/node_modules \
CUA_REPL_NODE_REPL_PATH=~/.local/bin/node_repl \
OAI_SKY_LINUX_BIN=~/.local/bin/sky_linux \
OAI_SKY_LINUX_CLIENT=auto \
~/.local/bin/cua_repl
```

---

## Environment Variables

| Variable | Default | Effect |
| :--- | :--- | :--- |
| `CUA_REPL_ENABLED_SURFACES` | *(required)* | Enabled surfaces: `computer`, `browser`, or `computer,browser` |
| `CUA_REPL_BROWSER_ENV` | unset | Browser doc mode: `codex-app`, `training`, `cloud`, or `orbit` |
| `CUA_REPL_NODE_REPL_PATH` | sibling `node_repl` | Absolute path to `node_repl` binary |
| `OAI_SKY_LINUX_BIN` | sibling `sky_linux` | Override path to `sky_linux` binary |
| `OAI_SKY_LINUX_CLIENT` | `x11-full-desktop` | Linux backend: `x11-full-desktop`, `wayland`, or `auto` |
| `OAI_SKY_CONFIG_PATH` | OS default | Optional JSON config file overriding target/options |
| `OAI_SKY_LINUX_BACKTRACE` | concise | Set to `full` for full Rust anyhow backtraces |
| `SKY_LINUX_WINDOW_CURSOR` | off | Enable 60 Hz X11 animated virtual cursor overlay |
| `SKY_ENABLE_AUDIO` / `NODE_REPL_ENABLE_AUDIO` | off | Set both to `1` to enable 24 kHz stereo WAV recording via PulseAudio/`ffmpeg` |
| `SKY_AUDIO_MODEL_ALLOWLIST` | unset | Optional JSON array restricting audio recording to allowlisted model names |
| `NODE_REPL_NODE_MODULE_DIRS` | built-in fallback | Path-delimited extra `node_modules` directories (checked before built-in `@oai` fallback) |
| `NODE_REPL_USE_NODE_SKY` | `0` | Set to `1` to route `sky` RPCs to Node `trusted-worker.js` instead of in-process Rust `SkyService` |
| `NODE_REPL_LAZY_TRUSTED_WORKER` | `0` | Set to `1` to defer spawning `trusted-worker.js` until first external service call |

---

## Verification

```bash
cargo test --workspace
python3 scripts/verify_parity.py
```

All **168 unit & integration tests** pass across all **8 crates** (`sky-protocol`, `sky-linux`, `sky-mac`, `sky-windows`, `sky-core`, `cua-core`, `node-repl`, `cua-repl`), and `scripts/verify_parity.py` verifies byte-for-byte asset parity and 1:1 differential runtime parity directly against upstream `sky_linux_x64` with zero diffs.

---

## License

[MIT](LICENSE)
