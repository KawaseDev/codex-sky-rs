<div align="center">

<br />

<img src="assets/logo.png" width="260" alt="sky-computer-use-rs" />

<h1>sky-computer-use-rs</h1>

<p>
  <strong>OpenAI Codex's Sky Computer Use, rebuilt 1-to-1 in Rust — works on every AI coding harness.</strong><br />
  <code>sky_linux</code> &middot; <code>sky_mac</code> &middot; <code>sky_windows</code> &middot; <code>@oai/sky</code> &middot; <code>@oai/cua</code> &middot; <code>node_repl</code> &middot; <code>@oai/cua-repl</code>
</p>

<p>
  <a href="https://github.com/KawaseDev/sky-computer-use-rs/releases/latest"><img src="https://img.shields.io/github/v/release/KawaseDev/sky-computer-use-rs?style=for-the-badge&color=F97316&logo=github" alt="Latest Release" /></a>
  <a href="https://github.com/KawaseDev/sky-computer-use-rs/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/KawaseDev/sky-computer-use-rs/ci.yml?branch=main&style=for-the-badge&logo=githubactions&logoColor=white&label=CI" alt="CI" /></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024_Edition-EA580C?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 2024" /></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/Wayland-Hyprland-22D3EE?style=for-the-badge&logo=wayland&logoColor=black" alt="Wayland / Hyprland" /></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/X11-Pure_Rust_x11rb-334155?style=for-the-badge&logo=xorg&logoColor=white" alt="X11 Pure Rust" /></a>
  <a href="#one-line-install-every-harness"><img src="https://img.shields.io/badge/MCP-2025--11--25-6366F1?style=for-the-badge" alt="MCP 2025-11-25" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-EAB308?style=for-the-badge" alt="MIT License" /></a>
</p>

<p>
  <a href="#one-line-install-every-harness">One-Line Install</a> &bull;
  <a href="#per-harness-commands">All 10 Harnesses</a> &bull;
  <a href="#architecture">Architecture</a> &bull;
  <a href="#workspace-crates">Crates &amp; Binaries</a> &bull;
  <a href="#usage--js-api">JS API</a> &bull;
  <a href="CONTRIBUTING.md">Contributing</a> &bull;
  <a href="CHANGELOG.md">Changelog</a>
</p>

<br />

</div>

---

## One-Line Install (Every Harness)

No manual JSON or TOML editing required — the installer downloads prebuilt binaries from [GitHub Releases](https://github.com/KawaseDev/sky-computer-use-rs/releases/latest) (falling back to Cargo if needed), installs the `codex-sky` skill, and registers the MCP server automatically.

### Auto-Detect Every Installed Harness

**Linux / macOS:**
```bash
curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh | bash -s -- --all
```

**Windows (PowerShell):**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -All
```

### Per-Harness Commands

| Harness | Linux / macOS One-Liner | Windows PowerShell One-Liner |
| :--- | :--- | :--- |
| **Antigravity** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --antigravity` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -Antigravity` |
| **Codex CLI / App** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --codex` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -Codex` |
| **Claude Code** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --claude-code` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -ClaudeCode` |
| **Claude Desktop** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --claude-desktop` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -ClaudeDesktop` |
| **Cursor** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --cursor` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -Cursor` |
| **Windsurf** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --windsurf` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -Windsurf` |
| **OpenCode** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --opencode` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -OpenCode` |
| **Gemini CLI** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --gemini` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -Gemini` |
| **Zed** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --zed` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -Zed` |
| **VS Code (Copilot)** | `curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh \| bash -s -- --vscode` | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -VSCode` |

Combine any flags (`--antigravity --codex --claude-code --cursor`), pin a tag (`--version v0.1.0`), build from source (`--from-source`), or cleanly remove everything:

```bash
# Linux / macOS uninstall
curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh | bash -s -- --uninstall

# Windows PowerShell uninstall
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -Uninstall
```

---

## Why `sky-computer-use-rs`

OpenAI's official Codex Sky Computer Use stack (`cua_node`) is locked inside Codex Desktop and ships separate closed-source per-OS helpers (X11-only on Linux). `sky-computer-use-rs` rebuilds the **entire cross-platform stack 1-to-1 in Rust 2024** so you can run Codex's Sky Computer Use natively on **any AI coding harness** (Antigravity, Codex, Claude Code, Claude Desktop, Cursor, Windsurf, OpenCode, Gemini CLI, Zed, VS Code):

- **True 240 Hz liquid-glass second cursor on X11 & Wayland/Hyprland** — renders the exact frosted-glass vector cursor (`tiny-skia` + 3-pass Kovesi Gaussian fog halo + 240 Hz Velocity Verlet spring physics + curved Bezier paths + velocity tilt/squash-stretch + `0.7x` press scale) over a click-through `zwlr_layer_shell_v1` overlay on Wayland/Hyprland (and ARGB `XShape` overlay on X11) without hijacking your real OS cursor.
- **Zero C `libX11` / `libdbus` / `libatspi` deps** — X11 (`XTEST`, `SendEvent`, `XComposite`, `XFixes`, `XRender`, `XShape`), D-Bus 1.0 (`SASL EXTERNAL`, Unix & abstract sockets), and AT-SPI2 are written in pure Rust.
- **Native Wayland/Hyprland + X11 + macOS + Windows** — supports Hyprland Lua & classic IPC, auto-hydrates stripped desktop env vars from GUI MCP hosts, plus full Rust ports of macOS `Codex Computer Use.app` (`sky_mac`) and Windows `codex-computer-use.exe` / `codex-computer-use-swift.exe` (`sky_windows`).
- **1:1 wire & byte-level asset parity** — verified with zero diffs against upstream `sky_linux_x64` (`scripts/verify_parity.py`) and runs either **100% standalone** via in-process Rust `SkyService` or directly with upstream `@oai/cua` / `@oai/browser-desktop` via `NODE_REPL_NODE_MODULE_DIRS`.

---

## Requirements

| Requirement | Notes |
| :--- | :--- |
| **Node.js &ge; 22.22** | Used by `node_repl`'s isolated ESM VM kernel (`--experimental-vm-modules`) |
| **Linux Desktop** | **Wayland/Hyprland** (`grim`, `wl-copy`/`wl-paste`, `/dev/uinput`) or **X11** (pure Rust `x11rb`) |
| **Optional Audio** | `pactl` + `ffmpeg` on Linux (when `SKY_ENABLE_AUDIO=1` and `NODE_REPL_ENABLE_AUDIO=1`) |
| **Rust 1.85+ (optional)** | Only needed if building from source (`--from-source`) |

---

## Manual MCP Config Reference

<details>
<summary><strong>Expand manual config snippets for all 10 harnesses</strong> (only needed if you don't use <code>install.sh</code> / <code>install.ps1</code>)</summary>

Replace `/home/USER` with your `$HOME` path.

- **Antigravity** (`~/.gemini/config/mcp_config.json`), **Claude Desktop** (`~/.config/Claude/claude_desktop_config.json`), **Cursor** (`~/.cursor/mcp.json`), **Windsurf** (`~/.codeium/windsurf/mcp_config.json`), **Gemini CLI** (`~/.gemini/settings.json`):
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

- **OpenAI Codex CLI / Desktop** (`~/.codex/config.toml`):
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

- **Claude Code** (`~/.claude.json` or `claude mcp add-json --scope user codex-sky '...'`):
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

- **OpenCode** (`~/.config/opencode/opencode.json`):
```json
{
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

- **Zed** (`~/.config/zed/settings.json`):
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

- **VS Code Copilot MCP** (`~/.config/Code/User/mcp.json` or `.vscode/mcp.json`):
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
                        |
          +-------------+-------------+-------------------+
          v                           v                   v
+----------------------+   +--------------------+   +--------------------+
|  sky_linux           |   |  sky_mac           |   |  sky_windows       |
|  X11 + Wayland/Hypr  |   |  CodexIPC-5 (4B LE)|   |  Window2/3+Desktop |
|  240Hz Liquid Cursor |   |  AXUIElement + SCK |   |  UIA + WGC + DComp |
|  AT-SPI2 Pure D-Bus  |   |  FogCursor + 45png |   |  CF_HTML + Esc 130 |
+----------------------+   +--------------------+   +--------------------+
```

---

## Workspace Crates

| Crate | Replaces | Binary | Responsibility |
| :--- | :--- | :--- | :--- |
| [`sky-protocol`](crates/sky-protocol) | Shared wire schemas | — | FullDesktop, Window, Window2, Window3, Desktop, `SkyServiceRequest`, `WireMedia`, `ServerErrorCode` (`-10000..-10020`) |
| [`sky-linux`](crates/sky-linux) | `sky_linux_x64` | `sky_linux` (~4.4 MB) | Pure-Rust X11 (`XTEST`, `SendEvent`, `XComposite`, `XFixes`, 240 Hz frosted-glass virtual cursor), pure-Rust D-Bus + AT-SPI2, multi-format `INCR` + `SKYCLIP1` clipboard, exact 48&times;48 cursor PNG, Wayland/Hyprland backend + `zwlr_layer_shell_v1` second-cursor overlay |
| [`sky-mac`](crates/sky-mac) | `Codex Computer Use.app` | `sky_mac` (~5.1 MB) | `CodexComputerUseIPC-5` 4-byte-LE JSON-RPC 2.0 daemon (`-10000..-10032`), 9-stage AX pipeline & diffing, 190+ `XKeysym` map, 5 s user-intervention debounce, 24 kHz WAV audio, embedded 45 `LensSequence` PNGs + 7 `AppInstructions` + `Appshot.wav`, macOS FFI |
| [`sky-windows`](crates/sky-windows) | `codex-computer-use*.exe` | `sky_windows` (~2.4 MB) | Window2 + Window3 (`window_protocol_version: 1`) + Full Desktop (`SKY_WINDOWS_FULL_DESKTOP=1`) NDJSON & 4-byte-LE native pipe server, 11-stage UIA pipeline/diffing/pagination, `CF_HTML`, DPI normalization, exact Direct2D cursor Bezier geometry, `appshot_wave.wav`, 24 kHz WASAPI WAV, Escape exit `130` |
| [`sky-core`](crates/sky-core) | `@oai/sky` | — | `ActionSettler`, 0-based `ElementIds`, bottom-up AX tree pruning/formatting, PulseAudio/`ffmpeg` audio + `SKY_AUDIO_MODEL_ALLOWLIST`, `SkyLinuxTransport`, `MacSkyBackend`, `WindowsSkyBackend`, `SkyService` |
| [`cua-core`](crates/cua-core) | `@oai/cua` | — | `TinySkyAlt`, serialized `BootstrapEmitter`, 7-step confirmation & CAPTCHA policy, Linux/Mac/Windows app bindings, `BrowserApi` + strict `parse_tab_mention`, `TinySkyVisionOnly`, 14 `tinysky-alt` docs |
| [`node-repl`](crates/node-repl) | `node_repl` | `node_repl` (~12 MB) | MCP stdio server (`js`, `js_add_node_module_dir`, `js_reset`, `turn_ended`), all 9 exact JS worker assets, JSONL IPC, Unix socket `NativePipeBroker`, host services, in-process Rust `SkyService` |
| [`cua-repl`](crates/cua-repl) | `@oai/cua-repl` | `cua_repl` (~658 KB) | Launcher + all 30 instruction files, `NODE_REPL_TOOL_OVERRIDES` / allowlist / banner synthesis, signal forwarding |

---

## Usage & JS API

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

Standalone `sky_linux` CLI / NDJSON server:

```bash
sky_linux --client auto list_windows
sky_linux --client auto --mouse-size-px 24 get_screenshot
printf '{"id":1,"command":"list_windows","input":{}}\n' | sky_linux --client auto server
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
| `SKY_LINUX_WINDOW_CURSOR` | `animated` | Virtual cursor mode: `animated`, `instant`, or `disabled` |
| `SKY_ENABLE_AUDIO` / `NODE_REPL_ENABLE_AUDIO` | off | Set both to `1` to enable 24 kHz stereo WAV recording |
| `SKY_AUDIO_MODEL_ALLOWLIST` | unset | Optional JSON array restricting audio recording to allowlisted model names |
| `NODE_REPL_NODE_MODULE_DIRS` | built-in fallback | Path-delimited extra `node_modules` dirs (checked before built-in `@oai` fallback) |
| `NODE_REPL_USE_NODE_SKY` | `0` | Set to `1` to route `sky` RPCs to Node `trusted-worker.js` instead of in-process Rust `SkyService` |

---

## Verification

```bash
cargo test --workspace
python3 scripts/verify_parity.py
```

All **168 unit & integration tests** pass across all **8 crates**, and `scripts/verify_parity.py` verifies byte-for-byte asset parity and 1:1 differential runtime parity directly against upstream `sky_linux_x64` with zero diffs.

---

## Contributing

PRs, issues, bug reports, and platform improvements (especially testing on macOS, Windows, and additional Wayland compositors) are very welcome — see [CONTRIBUTING.md](CONTRIBUTING.md) and [CHANGELOG.md](CHANGELOG.md).

1. Fork the repo and create a branch off `main`.
2. Run `cargo test --workspace` (and `python3 scripts/verify_parity.py` on Linux if applicable).
3. Open a pull request describing what you fixed or added.

---

## License

[MIT](LICENSE)
