---
name: codex-sky
description: Activate whenever the user asks to inspect, screenshot, click, type, scroll, drag, manage windows, or automate native desktop applications via the codex-sky MCP server (1:1 Rust Codex Sky Computer Use runtime).
---

# Codex Sky Computer Use (`codex-sky` MCP)

Use this skill to control native Linux (Wayland/Hyprland and X11) desktop applications through the `codex-sky` MCP server (`cua_repl` -> `node_repl` -> Rust `SkyService` -> `sky_linux`).

## Available MCP Tools

| Tool | Purpose |
| :--- | :--- |
| `js` | Execute JavaScript with top-level `await` in a persistent `node_repl` session where `globalThis.cua` is pre-initialized (`await import("@oai/cua/tinyskyAlt")`). Bindings persist across calls until `js_reset` or idle reset. |
| `js_reset` | Reset the persistent JavaScript kernel and clear all bindings (does not close native apps/windows). |
| `js_add_node_module_dir` | Add an absolute `node_modules` directory for package imports (persists across `js_reset`). |
| `turn_ended` | Internal turn cleanup hook (deduplicated per `(session_id, turn_id)`). |

## Core Loop

1. **Discover** — Start with a single entry point to inventory apps/windows:
   ```javascript
   const state = await cua.getState();
   // or specifically:
   const apps = await cua.listApps();
   const windows = await cua.listWindows();
   ```
   To launch an app that is not running:
   ```javascript
   await cua.computer.launch_app({ app: "firefox" });
   ```
2. **Select Window & Observe** — Bind a window by its numeric `id` from `listApps()` / `listWindows()`:
   ```javascript
   const app = await cua.getApp({ windowId: 123456 });
   // Refresh accessibility tree, screenshot, or both:
   await app.getAXState();
   await app.getScreenshot();
   await app.getAXStateAndScreenshot();
   ```
3. **Act** — Prefer semantic AT-SPI2 element indices (0-based compact IDs from the condensed `ax_tree`) over raw coordinates when available:
   ```javascript
   await app.click(3);                         // click element index 3
   await app.click([240, 180]);                // window-relative coordinates
   await app.click([240, 180], { mouseButton: "right", clickCount: 1 });
   await app.typeText("hello world", 5);       // type into editable element 5
   await app.pressKey("ctrl+s");               // key chords: Return, Escape, ctrl+c, alt+Tab, Ctrl++
   await app.scroll(4, "down", { pixels: 400 });
   await app.drag([100, 100], [400, 300]);
   await app.performSecondaryAction(3, "toggle");
   ```
4. **Full-Desktop Primitives (`cua.computer`)** — When you need full-screen screenshots, desktop-absolute pointer input, held keys, drag handles, or clipboard snapshots:
   ```javascript
   const shots = await cua.computer.get_screenshot();
   await nodeRepl.emitImage(shots[0].bytes);
   await cua.computer.activate_window({ window });
   const handle = await cua.computer.clipboard_read({ window });
   await cua.computer.clipboard_write({ window, handle });
   await cua.computer.clipboard_release({ handle });
   ```
5. **Verify** — Re-run `await app.getAXState()` or `await app.getScreenshot()` after state-changing actions to confirm the UI updated.

## Output & Context Rules

- Use `nodeRepl.write(value)` for extra text values and `await nodeRepl.emitImage(bytes)` to return images (note: `app.getScreenshot()` and `app.getAXState()` already emit their output automatically — pass `{ emit: false }` if you only want the return value).
- After context compaction/summarization, call `await cua.rewriteDocumentation()` to re-emit runtime docs.
- Check `Accessibility source:` in `app.getAXState()`:
  - `at_spi` exposes interactive AT-SPI2 element indices usable with `click(idx)`, `scroll(idx, ...)`, `typeText(text, idx)`, and `performSecondaryAction(idx, action)`.
  - `x11` fallback represents only the window hierarchy — use window-relative `[x, y]` coordinates instead of element indices.
- Compound multi-step scripts cleanly inside one `js` call (with short waits/checks) instead of burning separate turns for trivial sequences, and always release any `key_down` / `drag_handle` / `clipboard_read` resources you open.
