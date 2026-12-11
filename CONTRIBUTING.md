# Contributing to `sky-computer-use-rs`

PRs, bug reports, platform testing, and parity improvements are always welcome!

## Quick Start

```bash
git clone https://github.com/KawaseDev/sky-computer-use-rs.git
cd sky-computer-use-rs
cargo test --workspace
```

On Linux (if you have upstream `sky_linux_x64` installed locally), you can also run the differential & byte-level parity verifier:

```bash
cargo build --release --workspace
python3 scripts/verify_parity.py
```

## Workspace Guide

- `crates/sky-protocol` — shared wire structs, RPC envelopes, and error codes (`-10000..-10020`).
- `crates/sky-linux` — Linux driver (`X11`, `Wayland`/`Hyprland`, pure-Rust D-Bus + AT-SPI2, 240 Hz liquid-glass virtual cursor).
- `crates/sky-mac` — macOS `CodexComputerUseIPC-5` daemon, 9-stage AX pipeline/diffing, and macOS FFI.
- `crates/sky-windows` — Windows Window2/Window3/Full Desktop server, 11-stage UIA pipeline/diffing, `CF_HTML`, and Win32 FFI.
- `crates/sky-core` — `@oai/sky` client/service runtime (`ActionSettler`, 0-based `ElementIds`, AX condensation, audio).
- `crates/cua-core` — `@oai/cua` runtime (`TinySkyAlt`, `BootstrapEmitter`, policies, app/browser bindings).
- `crates/node-repl` — MCP stdio server, dual-worker JSONL IPC, Unix socket `NativePipeBroker`, and host services.
- `crates/cua-repl` — launcher & instruction/override synthesizer.

## High-Value Areas for Contributions

- **macOS testing & native polish**: verifying `crates/sky-mac` live on Apple Silicon / Intel macOS with ScreenCaptureKit, `AXUIElement`, and `NSPasteboard`.
- **Windows testing & native polish**: verifying `crates/sky-windows` live on Windows 11 with WGC, UIA, `Windows.UI.Composition`, and WASAPI loopback.
- **Additional Wayland compositors**: extending `crates/sky-linux` beyond Hyprland/wlroots (e.g. Sway, Niri, River, KDE Plasma, GNOME).
- **More differential tests**: expanding `scripts/verify_parity.py` with additional edge cases.

## Pull Request Checklist

- Keep changes focused and warning-free (`cargo test --workspace` green).
- Match upstream wire schemas and error strings 1-to-1 where applicable.
- Avoid introducing unnecessary C library dependencies on Linux (prefer pure Rust where possible).
