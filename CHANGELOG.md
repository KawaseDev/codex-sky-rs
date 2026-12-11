# Changelog

All notable changes to `sky-computer-use-rs` are documented here.

## [v0.1.0] - 2026-12-11

### Added
- Full 8-crate Rust 2024 workspace reimplementing Codex Sky Computer Use 1-to-1:
  - `sky-protocol`, `sky-linux`, `sky-mac`, `sky-windows`, `sky-core`, `cua-core`, `node-repl`, `cua-repl`.
- **Linux (`sky_linux`)**:
  - Pure-Rust X11 (`x11rb`: `XTEST`, `SendEvent`, `XComposite`, `XFixes`, `XRender`, `XShape`) with zero C `libX11`/`libdbus`/`libatspi` linkage.
  - Pure-Rust D-Bus 1.0 (`SASL EXTERNAL`, Unix & abstract sockets) + AT-SPI2 (13 state bitmasks, `MAX_NODES=5000`, `MAX_DEPTH=64`, `x11_tree` fallback, verified paste).
  - Native Wayland / Hyprland backend (supports both Hyprland Lua IPC and classic IPC, `grim`, `wl-clipboard`, `/dev/uinput`, and automatic desktop session env hydration).
  - Exact 240 Hz Velocity Verlet liquid-glass second virtual cursor (`tiny-skia` + 3-pass Kovesi Gaussian blur + curved Bezier paths + tilt/squash-stretch + `0.7x` press scale) on both X11 and Wayland/Hyprland (`zwlr_layer_shell_v1` click-through overlay).
- **macOS (`sky_mac`)**: `CodexComputerUseIPC-5` 4-byte-LE JSON-RPC 2.0 daemon (`-10000..-10032`), 9-stage AX pipeline & diffing, 190+ `XKeysym` map, 5 s user-intervention debounce, 24 kHz WAV audio, embedded 45 `LensSequence` PNGs, 7 `AppInstructions`, and `Appshot.wav`.
- **Windows (`sky_windows`)**: Window2, Window3 (`window_protocol_version: 1`), and Full Desktop (`SKY_WINDOWS_FULL_DESKTOP=1`) NDJSON + 4-byte-LE native pipe server, 11-stage UIA pipeline/diffing/pagination, `CF_HTML`, DPI normalization, exact Direct2D cursor Bezier geometry, `appshot_wave.wav`, 24 kHz WASAPI WAV, and Escape exit `130`.
- **Zero-config installers** (`install.sh` for Linux/macOS and `install.ps1` for Windows) supporting all 10 major AI coding harnesses (`--all`, `--uninstall`, per-harness flags).
- **Automated differential & byte-level parity verifier** (`scripts/verify_parity.py`) passing with 0 diffs against upstream `sky_linux_x64` and 168/168 workspace unit/integration tests.
