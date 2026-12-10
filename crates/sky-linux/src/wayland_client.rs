use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use evdev::uinput::{VirtualDevice, VirtualDeviceBuilder};
use evdev::{AttributeSet, EventType, InputEvent, Key, RelativeAxisType};
use image::ImageReader;
use serde::Deserialize;
use sky_protocol::{
    ActivateWindowInput, ClickInput, ClipboardHandle, ClipboardReadInput, ClipboardReleaseInput,
    ClipboardWriteInput, Direction, DragHandleInput, DragInput, GetScreenshotInput,
    GetWindowStateInput, KeyDownInput, KeyUpInput, LaunchAppInput, ListAppsApp, MouseButton,
    MoveInput, MoveRelativeInput, PerformSecondaryActionInput, Point, PressKeyInput, ScreenshotRef,
    ScrollInput, TypeCharactersInput, TypeTextInput, Window, WindowStateRaw,
};
use wayland_client::Connection as WaylandConnection;

use crate::accessibility::{AtSpiClient, snapshot_window_tree};
use crate::apps;
use crate::clipboard::{ClipboardFormat, ClipboardSnapshot, ClipboardState, MAX_CLIPBOARD_HANDLES};
use crate::keys::{
    KeyboardState, XK_ALT_L, XK_ALT_R, XK_CAPS_LOCK, XK_CONTROL_L, XK_CONTROL_R, XK_META_L,
    XK_META_R, XK_SHIFT_L, XK_SHIFT_R, XK_SUPER_L, XK_SUPER_R, parse_key_chord,
};
use crate::move_path::{STEP_INTERVAL, path_points};
use crate::screenshot::{
    composite_rgba_over_rgb, render_mouse_pointer, write_temp_jpeg,
};
use crate::wayland_cursor::WaylandVirtualCursor;
use crate::x11_client::{
    CHAR_DELAY_MS, CLICK_HOLD_MS, KEY_HOLD_MS, MODIFIER_DELAY_MS, SCROLL_DELAY_MS,
    press_key_hold_ms, scroll_ticks, try_atspi_click, validate_click_input, validate_scroll_input,
    validate_secondary_action_input, validate_type_text_input,
};
use crate::{ClientConfig, DesktopClient};

#[derive(Debug, Deserialize)]
struct HyprClient {
    address: String,
    #[serde(default)]
    at: [i32; 2],
    #[serde(default)]
    size: [i32; 2],
    #[serde(default)]
    class: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    pid: i32,
    #[serde(default)]
    mapped: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    floating: bool,
}

#[derive(Debug, Deserialize)]
struct HyprActiveWindow {
    #[serde(default)]
    address: String,
}

#[derive(Debug, Deserialize)]
struct HyprCursorPos {
    x: i32,
    y: i32,
}

/// Optional native Wayland / Hyprland backend (`--client wayland` or `--client auto`).
pub struct WaylandClient {
    hypr_socket: Option<PathBuf>,
    hypr_lua_ipc: Option<bool>,
    wayland_connected: bool,
    addr_to_id: HashMap<String, u32>,
    id_to_addr: HashMap<u32, String>,
    id_to_pid: HashMap<u32, u32>,
    id_to_floating: HashMap<u32, bool>,
    uinput: Option<VirtualDevice>,
    keyboard: KeyboardState,
    clipboard: ClipboardState,
    virtual_cursor: Option<WaylandVirtualCursor>,
    active_drag: Option<Point>,
    drag_saved_cursor: Option<Point>,
    config: ClientConfig,
}

impl WaylandClient {
    pub fn connect(config: ClientConfig) -> Result<Self> {
        let wayland_connected = WaylandConnection::connect_to_env().is_ok();
        let hypr_socket = find_hyprland_socket();

        if !wayland_connected && hypr_socket.is_none() {
            bail!("Wayland display not available (neither WAYLAND_DISPLAY nor Hyprland IPC found)");
        }

        let uinput = create_uinput_device().ok();
        if uinput.is_some() {
            // Give Hyprland/libinput a brief moment to register the new uinput device
            // so the very first click/key event is never dropped.
            std::thread::sleep(Duration::from_millis(120));
        }

        let virtual_cursor = WaylandVirtualCursor::new();

        Ok(Self {
            hypr_socket,
            hypr_lua_ipc: None,
            wayland_connected,
            addr_to_id: HashMap::new(),
            id_to_addr: HashMap::new(),
            id_to_pid: HashMap::new(),
            id_to_floating: HashMap::new(),
            uinput,
            keyboard: KeyboardState::new(),
            clipboard: ClipboardState::new(),
            virtual_cursor,
            active_drag: None,
            drag_saved_cursor: None,
            config,
        })
    }

    pub fn is_wayland_connected(&self) -> bool {
        self.wayland_connected
    }

    fn hypr_ipc(&self, cmd: &str) -> Result<String> {
        let Some(ref path) = self.hypr_socket else {
            bail!("Hyprland IPC socket not available");
        };
        let mut stream = UnixStream::connect(path)
            .with_context(|| format!("failed to connect Hyprland IPC at {}", path.display()))?;
        stream.set_read_timeout(Some(self.config.timeout)).ok();
        stream.set_write_timeout(Some(self.config.timeout)).ok();
        stream.write_all(cmd.as_bytes())?;
        stream.flush()?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    }

    fn stable_id_for_address(&mut self, addr: &str) -> u32 {
        if let Some(&id) = self.addr_to_id.get(addr) {
            return id;
        }
        // Derive deterministic non-zero u32 from Hyprland hex address
        let stripped = addr.trim_start_matches("0x");
        let mut candidate = u64::from_str_radix(stripped, 16)
            .map(|v| ((v ^ (v >> 32)) as u32).max(1))
            .unwrap_or_else(|_| (self.addr_to_id.len() as u32) + 1);
        while self.id_to_addr.contains_key(&candidate) {
            candidate = candidate.wrapping_add(1).max(1);
        }
        self.addr_to_id.insert(addr.to_string(), candidate);
        self.id_to_addr.insert(candidate, addr.to_string());
        candidate
    }

    fn query_cursor_pos(&self) -> Result<Point> {
        if self.hypr_socket.is_some() {
            let raw = self.hypr_ipc("j/cursorpos")?;
            let pos: HyprCursorPos = serde_json::from_str(&raw)?;
            return Ok(Point {
                x: pos.x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                y: pos.y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            });
        }
        Ok(Point { x: 0, y: 0 })
    }

    fn hypr_dispatch_dual(&mut self, lua_cmd: &str, classic_cmd: &str) -> Result<()> {
        let is_err = |r: &str| {
            let t = r.trim();
            t.starts_with("error:") || t.contains("syntax might need to be updated")
        };

        match self.hypr_lua_ipc {
            Some(true) => {
                let resp = self.hypr_ipc(lua_cmd)?;
                if is_err(&resp) {
                    bail!("Hyprland Lua IPC failed: {}", resp.trim());
                }
                return Ok(());
            }
            Some(false) => {
                let resp = self.hypr_ipc(classic_cmd)?;
                if is_err(&resp) {
                    bail!("Hyprland IPC failed: {}", resp.trim());
                }
                return Ok(());
            }
            None => {}
        }

        // Probe Lua IPC first (Hyprland >= 0.60), then fall back to classic IPC.
        if let Ok(resp) = self.hypr_ipc(lua_cmd)
            && !is_err(&resp)
        {
            self.hypr_lua_ipc = Some(true);
            return Ok(());
        }
        let resp = self.hypr_ipc(classic_cmd)?;
        if is_err(&resp) {
            bail!("Hyprland IPC failed: {}", resp.trim());
        }
        self.hypr_lua_ipc = Some(false);
        Ok(())
    }

    fn move_pointer_abs(&mut self, target: Point) -> Result<()> {
        if self.hypr_socket.is_some() {
            let lua = format!("dispatch hl.dsp.cursor.move({{x={}, y={}}})", target.x, target.y);
            let classic = format!("dispatch movecursor {} {}", target.x, target.y);
            if self.hypr_dispatch_dual(&lua, &classic).is_ok() {
                return Ok(());
            }
        }
        let cur = self.query_cursor_pos().unwrap_or(Point { x: 0, y: 0 });
        if let Some(ref mut dev) = self.uinput {
            let dx = i32::from(target.x) - i32::from(cur.x);
            let dy = i32::from(target.y) - i32::from(cur.y);
            dev.emit(&[
                InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_X.0, dx),
                InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_Y.0, dy),
            ])?;
            return Ok(());
        }
        bail!("no Wayland pointer injection backend available (need Hyprland IPC or /dev/uinput)")
    }

    fn emit_mouse_button(&mut self, button: MouseButton, pressed: bool) -> Result<()> {
        let code = match button {
            MouseButton::Left => Key::BTN_LEFT.code(),
            MouseButton::Right => Key::BTN_RIGHT.code(),
            MouseButton::Middle => Key::BTN_MIDDLE.code(),
        };
        let val = i32::from(pressed);
        if let Some(ref mut dev) = self.uinput {
            dev.emit(&[InputEvent::new(EventType::KEY, code, val)])?;
            return Ok(());
        }
        bail!("mouse button synthesis on Wayland requires /dev/uinput permission")
    }

    fn emit_scroll_tick(&mut self, direction: Direction) -> Result<()> {
        let (axis, delta) = match direction {
            Direction::Up => (RelativeAxisType::REL_WHEEL.0, 1),
            Direction::Down => (RelativeAxisType::REL_WHEEL.0, -1),
            Direction::Left => (RelativeAxisType::REL_HWHEEL.0, -1),
            Direction::Right => (RelativeAxisType::REL_HWHEEL.0, 1),
        };
        if let Some(ref mut dev) = self.uinput {
            dev.emit(&[InputEvent::new(EventType::RELATIVE, axis, delta)])?;
            return Ok(());
        }
        bail!("scroll synthesis on Wayland requires /dev/uinput permission")
    }

    fn emit_evdev_key(&mut self, key: Key, pressed: bool) -> Result<()> {
        let val = i32::from(pressed);
        if let Some(ref mut dev) = self.uinput {
            dev.emit(&[InputEvent::new(EventType::KEY, key.code(), val)])?;
            return Ok(());
        }
        bail!("keyboard synthesis on Wayland requires /dev/uinput permission")
    }

    fn smooth_move_real(&mut self, end: Point) -> Result<()> {
        let start = self.query_cursor_pos().unwrap_or(end);
        let pts = path_points(start, end);
        for (i, pt) in pts.iter().enumerate() {
            self.move_pointer_abs(*pt)?;
            if i + 1 < pts.len() {
                std::thread::sleep(STEP_INTERVAL);
            }
        }
        Ok(())
    }

    fn resolve_element_point(&self, element_id: &str) -> Result<Point> {
        let mut atspi = AtSpiClient::connect(self.config.timeout)?;
        let bounds = atspi.get_element_bounds(element_id)?;
        let (x, y) = bounds.center();
        Ok(Point { x, y })
    }

    fn resolve_window(&mut self, target: sky_protocol::Target) -> Result<Window> {
        let windows = self.list_windows()?;
        windows
            .into_iter()
            .find(|w| w.id == target.id)
            .ok_or_else(|| anyhow!("window {} not found on Hyprland", target.id))
    }

    fn resolve_window_origin(&mut self, target: Option<sky_protocol::Target>) -> Result<Point> {
        let Some(target) = target else {
            return Ok(Point { x: 0, y: 0 });
        };
        let win = self.resolve_window(target)?;
        Ok(Point { x: win.x, y: win.y })
    }

    fn find_focused_modal(&self, target: &Window, all_windows: &[Window]) -> Option<Window> {
        let target_pid = self.id_to_pid.get(&target.id).copied()?;
        all_windows
            .iter()
            .find(|w| {
                w.id != target.id
                    && w.focused
                    && self.id_to_floating.get(&w.id).copied().unwrap_or(false)
                    && self.id_to_pid.get(&w.id).copied() == Some(target_pid)
            })
            .cloned()
    }

    fn read_wayland_clipboard(&self) -> ClipboardSnapshot {
        // Prefer plain text when available, otherwise preserve primary MIME payload
        if let Ok(types_out) = Command::new("wl-paste").arg("--list-types").output()
            && types_out.status.success()
        {
            let types_str = String::from_utf8_lossy(&types_out.stdout);
            let mimes: Vec<&str> = types_str
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            for preferred in ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"] {
                if mimes.iter().any(|&m| m == preferred)
                    && let Ok(out) = Command::new("wl-paste").arg("--no-newline").output()
                    && out.status.success()
                {
                    return ClipboardSnapshot {
                        formats: vec![ClipboardFormat {
                            name: preferred.to_string(),
                            data: out.stdout,
                        }],
                    };
                }
            }
            if let Some(&first_mime) = mimes.first()
                && let Ok(out) = Command::new("wl-paste")
                    .arg("--type")
                    .arg(first_mime)
                    .output()
                && out.status.success()
            {
                return ClipboardSnapshot {
                    formats: vec![ClipboardFormat {
                        name: first_mime.to_string(),
                        data: out.stdout,
                    }],
                };
            }
        }

        if let Ok(output) = Command::new("wl-paste").arg("--no-newline").output()
            && output.status.success()
        {
            return ClipboardSnapshot {
                formats: vec![ClipboardFormat {
                    name: "text/plain;charset=utf-8".to_string(),
                    data: output.stdout,
                }],
            };
        }
        ClipboardSnapshot::default()
    }

    fn write_wayland_clipboard(&self, snap: &ClipboardSnapshot) -> Result<()> {
        if snap.formats.is_empty() {
            let _ = Command::new("wl-copy")
                .arg("--clear")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            return Ok(());
        }

        let (mime, bytes) = if let Some(text) = snap.plain_text() {
            (None, text.into_bytes())
        } else if let Some(first) = snap.formats.first() {
            (Some(first.name.as_str()), first.data.clone())
        } else {
            (None, Vec::new())
        };

        let mut cmd = Command::new("wl-copy");
        if let Some(m) = mime {
            cmd.arg("--type").arg(m);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to execute `wl-copy`")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&bytes)?;
        }
        let _ = child.wait();
        Ok(())
    }

    fn resolve_chord_evdev(&self, chord: &str) -> Result<Vec<Key>> {
        let syms = parse_key_chord(chord)?;
        let mut keys = Vec::with_capacity(syms.len() + 1);
        let mut has_shift = false;
        for &s in &syms {
            if s == XK_SHIFT_L || s == XK_SHIFT_R {
                has_shift = true;
            }
            let (k, needs_shift) = keysym_to_evdev_key_with_shift(s)?;
            if needs_shift && !has_shift {
                keys.push(Key::KEY_LEFTSHIFT);
                has_shift = true;
            }
            keys.push(k);
        }
        Ok(keys)
    }

    fn with_held_chord<F, R>(&mut self, chord: Option<&str>, f: F) -> Result<R>
    where
        F: FnOnce(&mut Self) -> Result<R>,
    {
        let held = match chord {
            Some(c) if !c.trim().is_empty() => {
                let keys = self.resolve_chord_evdev(c)?;
                for &k in &keys {
                    self.emit_evdev_key(k, true)?;
                }
                if !keys.is_empty() {
                    std::thread::sleep(Duration::from_millis(MODIFIER_DELAY_MS));
                }
                keys
            }
            _ => Vec::new(),
        };
        let res = f(self);
        for &k in held.iter().rev() {
            let _ = self.emit_evdev_key(k, false);
        }
        res
    }
}

impl DesktopClient for WaylandClient {
    fn list_windows(&mut self) -> Result<Vec<Window>> {
        if self.hypr_socket.is_none() {
            return Ok(Vec::new());
        }
        let clients_raw = self.hypr_ipc("j/clients")?;
        let clients: Vec<HyprClient> = serde_json::from_str(&clients_raw)?;
        let active_addr = self
            .hypr_ipc("j/activewindow")
            .ok()
            .and_then(|s| serde_json::from_str::<HyprActiveWindow>(&s).ok())
            .map(|a| a.address)
            .unwrap_or_default();

        let mut windows = Vec::new();
        for c in clients {
            if !c.mapped || c.hidden || c.size[0] <= 0 || c.size[1] <= 0 {
                continue;
            }
            let id = self.stable_id_for_address(&c.address);
            if c.pid > 0 {
                self.id_to_pid.insert(id, c.pid as u32);
            }
            self.id_to_floating.insert(id, c.floating);
            windows.push(Window {
                id,
                app: c.class,
                title: if c.title.is_empty() {
                    None
                } else {
                    Some(c.title)
                },
                x: c.at[0].clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                y: c.at[1].clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                width: c.size[0].clamp(1, i32::from(u16::MAX)) as u16,
                height: c.size[1].clamp(1, i32::from(u16::MAX)) as u16,
                focused: !active_addr.is_empty() && active_addr == c.address,
                window_type: if c.floating {
                    Some("dialog".to_string())
                } else {
                    Some("normal".to_string())
                },
                modal: false,
            });
        }
        Ok(windows)
    }

    fn list_apps(&mut self) -> Result<Vec<ListAppsApp>> {
        let windows = self.list_windows()?;
        Ok(apps::list_apps(&windows))
    }

    fn launch_app(&mut self, input: LaunchAppInput) -> Result<()> {
        apps::launch_app(&input.app)
    }

    fn activate_window(&mut self, input: ActivateWindowInput) -> Result<()> {
        if !self.id_to_addr.contains_key(&input.window.id) {
            let _ = self.list_windows();
        }
        let addr = self
            .id_to_addr
            .get(&input.window.id)
            .cloned()
            .ok_or_else(|| anyhow!("window {} not found on Hyprland", input.window.id))?;
        let lua = format!("dispatch hl.dsp.focus({{window=\"address:{addr}\"}})");
        let classic = format!("dispatch focuswindow address:{addr}");
        self.hypr_dispatch_dual(&lua, &classic)?;
        Ok(())
    }

    fn get_screenshot(&mut self, input: GetScreenshotInput) -> Result<ScreenshotRef> {
        let (geometry_arg, origin_x, origin_y) = if let Some(target) = input.window {
            let windows = self.list_windows()?;
            let win = windows
                .into_iter()
                .find(|w| w.id == target.id)
                .ok_or_else(|| anyhow!("window {} not found", target.id))?;
            (
                Some(format!("{},{} {}x{}", win.x, win.y, win.width, win.height)),
                i32::from(win.x),
                i32::from(win.y),
            )
        } else {
            (None, 0, 0)
        };

        let tmp_png = tempfile::Builder::new()
            .suffix(".png")
            .tempfile()
            .context("failed to create temp png for grim")?;
        let mut cmd = Command::new("grim");
        if let Some(ref g) = geometry_arg {
            cmd.arg("-g").arg(g);
        }
        cmd.arg(tmp_png.path());

        let status = cmd
            .status()
            .context("failed to execute `grim` for Wayland screenshot")?;
        if !status.success() {
            bail!("`grim` exited with status {status}");
        }

        let mut rgb = ImageReader::open(tmp_png.path())?
            .decode()
            .context("failed to decode grim PNG")?
            .to_rgb8();

        if input.window.is_none()
            && self.config.mouse_size_px > 0
            && self.virtual_cursor.is_none()
            && let Ok(pos) = self.query_cursor_pos()
        {
            let sprite = render_mouse_pointer(self.config.mouse_size_px);
            composite_rgba_over_rgb(
                &mut rgb,
                &sprite,
                i32::from(pos.x) - origin_x,
                i32::from(pos.y) - origin_y,
            );
        }

        write_temp_jpeg(&rgb)
    }

    fn get_window_state(&mut self, input: GetWindowStateInput) -> Result<WindowStateRaw> {
        let windows = self.list_windows()?;
        let base_window = if let Some(target) = input.window {
            windows
                .iter()
                .find(|w| w.id == target.id)
                .cloned()
                .ok_or_else(|| anyhow!("window {} not found", target.id))?
        } else {
            windows
                .iter()
                .find(|w| w.focused)
                .or_else(|| windows.first())
                .cloned()
                .ok_or_else(|| anyhow!("no active window found"))?
        };

        let mut focused_modal = self.find_focused_modal(&base_window, &windows);
        let effective_window = if input.follow_focused_modal.unwrap_or(false) {
            focused_modal.take().unwrap_or_else(|| base_window.clone())
        } else {
            base_window.clone()
        };

        let pid = self.id_to_pid.get(&effective_window.id).copied();
        let (ax_tree, ax_tree_source) = snapshot_window_tree(
            &effective_window,
            pid,
            input.query.as_deref(),
            self.config.timeout,
        );

        let mut screenshots = Vec::new();
        if input.include_screenshot.unwrap_or(true) {
            screenshots.push(self.get_screenshot(GetScreenshotInput {
                window: Some(effective_window.target()),
            })?);
        }

        Ok(WindowStateRaw {
            window: effective_window,
            focused_modal,
            ax_tree,
            ax_tree_source,
            screenshots,
        })
    }

    fn perform_secondary_action(&mut self, input: PerformSecondaryActionInput) -> Result<()> {
        validate_secondary_action_input(&input)?;
        let action = input.action.trim();
        let mut atspi = AtSpiClient::connect(self.config.timeout)?;
        let performed = atspi.perform_action(&input.element_id, action)?;
        if !performed {
            bail!(
                "action '{action}' failed on element {}",
                input.element_id
            );
        }
        Ok(())
    }

    fn click(&mut self, input: ClickInput) -> Result<()> {
        validate_click_input(&input)?;
        let count = input.click_count.unwrap_or(1);
        if count == 0 {
            return Ok(());
        }

        let btn = input.mouse_button.unwrap_or(MouseButton::Left);
        if let Some(ref elem_id) = input.element_id
            && try_atspi_click(self.config.timeout, elem_id, btn)
        {
            return Ok(());
        }

        let origin = self.resolve_window_origin(input.window)?;
        if let Some(target) = input.window {
            self.activate_window(ActivateWindowInput { window: target })?;
        }
        let dest = if let Some(ref elem_id) = input.element_id {
            Some(self.resolve_element_point(elem_id)?)
        } else if let (Some(x), Some(y)) = (input.x, input.y) {
            Some(Point {
                x: origin.x.saturating_add(x),
                y: origin.y.saturating_add(y),
            })
        } else {
            self.virtual_cursor.as_ref().map(|vc| vc.position())
        };

        let hold_ms = input.duration.unwrap_or(CLICK_HOLD_MS);

        if self.virtual_cursor.is_some() {
            if let Some(pt) = dest
                && let Some(ref vc) = self.virtual_cursor
            {
                vc.move_to_and_wait(pt);
            }
            let saved_real = self.query_cursor_pos().ok();
            let res = (|| -> Result<()> {
                if let Some(pt) = dest {
                    self.move_pointer_abs(pt)?;
                    std::thread::sleep(Duration::from_millis(8));
                }
                self.with_held_chord(input.key.as_deref(), |this| {
                    for _ in 0..count {
                        if let Some(ref vc) = this.virtual_cursor {
                            vc.set_pressed(true);
                            if let Some(pt) = dest {
                                vc.click_pulse(pt);
                            }
                        }
                        this.emit_mouse_button(btn, true)?;
                        std::thread::sleep(Duration::from_millis(hold_ms));
                        this.emit_mouse_button(btn, false)?;
                        if let Some(ref vc) = this.virtual_cursor {
                            vc.set_pressed(false);
                        }
                    }
                    Ok(())
                })
            })();
            if let Some(ref vc) = self.virtual_cursor {
                vc.set_pressed(false);
            }
            if let Some(orig) = saved_real {
                let _ = self.move_pointer_abs(orig);
            }
            res
        } else {
            self.with_held_chord(input.key.as_deref(), |this| {
                if let Some(pt) = dest {
                    this.smooth_move_real(pt)?;
                    std::thread::sleep(Duration::from_millis(10));
                }
                for _ in 0..count {
                    this.emit_mouse_button(btn, true)?;
                    std::thread::sleep(Duration::from_millis(hold_ms));
                    this.emit_mouse_button(btn, false)?;
                }
                Ok(())
            })
        }
    }

    fn move_cursor(&mut self, input: MoveInput) -> Result<()> {
        let origin = self.resolve_window_origin(input.window)?;
        let dest = Point {
            x: origin.x.saturating_add(input.x),
            y: origin.y.saturating_add(input.y),
        };
        if self.virtual_cursor.is_some() {
            self.with_held_chord(input.key.as_deref(), |this| {
                if let Some(ref vc) = this.virtual_cursor {
                    vc.move_to_and_wait(dest);
                }
                Ok(())
            })
        } else {
            self.with_held_chord(input.key.as_deref(), |this| this.smooth_move_real(dest))
        }
    }

    fn move_relative(&mut self, input: MoveRelativeInput) -> Result<()> {
        let vc_pos = self.virtual_cursor.as_ref().map(|vc| vc.position());
        if let Some(cur) = vc_pos {
            let dest = Point {
                x: cur.x.saturating_add(input.dx),
                y: cur.y.saturating_add(input.dy),
            };
            self.with_held_chord(input.key.as_deref(), |this| {
                if let Some(ref vc) = this.virtual_cursor {
                    vc.move_to_and_wait(dest);
                }
                Ok(())
            })
        } else {
            let cur = self.query_cursor_pos()?;
            let dest = Point {
                x: cur.x.saturating_add(input.dx),
                y: cur.y.saturating_add(input.dy),
            };
            self.with_held_chord(input.key.as_deref(), |this| this.smooth_move_real(dest))
        }
    }

    fn drag(&mut self, input: DragInput) -> Result<()> {
        if input.path.len() < 2 {
            bail!("drag path must contain at least two points");
        }
        let origin = self.resolve_window_origin(input.window)?;
        if let Some(target) = input.window {
            self.activate_window(ActivateWindowInput { window: target })?;
        }
        let pts: Vec<Point> = input
            .path
            .iter()
            .map(|p| Point {
                x: origin.x.saturating_add(p.x),
                y: origin.y.saturating_add(p.y),
            })
            .collect();

        if self.virtual_cursor.is_some() {
            if let Some(ref vc) = self.virtual_cursor {
                vc.move_to_and_wait(pts[0]);
            }
            let saved_real = self.query_cursor_pos().ok();
            let res = (|| -> Result<()> {
                self.move_pointer_abs(pts[0])?;
                std::thread::sleep(Duration::from_millis(8));
                self.with_held_chord(input.key.as_deref(), |this| {
                    if let Some(ref vc) = this.virtual_cursor {
                        vc.set_pressed(true);
                    }
                    this.emit_mouse_button(MouseButton::Left, true)?;
                    std::thread::sleep(Duration::from_millis(CLICK_HOLD_MS));
                    let move_res = (|| -> Result<()> {
                        for seg in pts.windows(2) {
                            let steps = path_points(seg[0], seg[1]);
                            for (idx, &step_pt) in steps.iter().enumerate() {
                                if let Some(ref vc) = this.virtual_cursor {
                                    vc.move_to(step_pt);
                                }
                                this.move_pointer_abs(step_pt)?;
                                if idx + 1 < steps.len() {
                                    std::thread::sleep(STEP_INTERVAL);
                                }
                            }
                        }
                        Ok(())
                    })();
                    let _ = this.emit_mouse_button(MouseButton::Left, false);
                    if let Some(ref vc) = this.virtual_cursor {
                        vc.set_pressed(false);
                    }
                    move_res
                })
            })();
            if let Some(ref vc) = self.virtual_cursor {
                vc.set_pressed(false);
            }
            if let Some(orig) = saved_real {
                let _ = self.move_pointer_abs(orig);
            }
            res
        } else {
            self.with_held_chord(input.key.as_deref(), |this| {
                this.smooth_move_real(pts[0])?;
                std::thread::sleep(Duration::from_millis(10));
                this.emit_mouse_button(MouseButton::Left, true)?;
                std::thread::sleep(Duration::from_millis(CLICK_HOLD_MS));
                let res = (|| {
                    for &pt in &pts[1..] {
                        this.smooth_move_real(pt)?;
                    }
                    Ok(())
                })();
                let _ = this.emit_mouse_button(MouseButton::Left, false);
                res
            })
        }
    }

    fn drag_handle(&mut self, input: DragHandleInput) -> Result<()> {
        match input {
            DragHandleInput::Start { x, y } => {
                if self.active_drag.is_some() {
                    bail!("drag_handle already active");
                }
                let pt = Point { x, y };
                if self.virtual_cursor.is_some() {
                    if let Some(ref vc) = self.virtual_cursor {
                        vc.move_to_and_wait(pt);
                    }
                    self.drag_saved_cursor = self.query_cursor_pos().ok();
                    self.move_pointer_abs(pt)?;
                    std::thread::sleep(Duration::from_millis(8));
                    if let Some(ref vc) = self.virtual_cursor {
                        vc.set_pressed(true);
                    }
                } else {
                    self.smooth_move_real(pt)?;
                }
                self.emit_mouse_button(MouseButton::Left, true)?;
                self.active_drag = Some(pt);
                Ok(())
            }
            DragHandleInput::MoveTo { x, y } => {
                let Some(prev) = self.active_drag else {
                    bail!("drag_handle is not active; call start first");
                };
                let pt = Point { x, y };
                if self.virtual_cursor.is_some() {
                    let steps = path_points(prev, pt);
                    for (idx, &step_pt) in steps.iter().enumerate() {
                        if let Some(ref vc) = self.virtual_cursor {
                            vc.move_to(step_pt);
                        }
                        self.move_pointer_abs(step_pt)?;
                        if idx + 1 < steps.len() {
                            std::thread::sleep(STEP_INTERVAL);
                        }
                    }
                } else {
                    self.smooth_move_real(pt)?;
                }
                self.active_drag = Some(pt);
                Ok(())
            }
            DragHandleInput::End => {
                if self.active_drag.take().is_none() {
                    bail!("drag_handle is not active");
                }
                let res = self.emit_mouse_button(MouseButton::Left, false);
                if let Some(ref vc) = self.virtual_cursor {
                    vc.set_pressed(false);
                }
                if let Some(orig) = self.drag_saved_cursor.take() {
                    let _ = self.move_pointer_abs(orig);
                }
                res
            }
        }
    }

    fn scroll(&mut self, input: ScrollInput) -> Result<()> {
        validate_scroll_input(&input)?;
        let dest = if let Some(ref elem_id) = input.element_id {
            Some(self.resolve_element_point(elem_id)?)
        } else if let (Some(x), Some(y)) = (input.x, input.y) {
            let origin = self.resolve_window_origin(input.window)?;
            Some(Point {
                x: origin.x.saturating_add(x),
                y: origin.y.saturating_add(y),
            })
        } else if let Some(target) = input.window {
            let win = self.resolve_window(target)?;
            Some(Point {
                x: win.x.saturating_add((win.width / 2) as i16),
                y: win.y.saturating_add((win.height / 2) as i16),
            })
        } else {
            self.virtual_cursor.as_ref().map(|vc| vc.position())
        };

        let ticks = scroll_ticks(input.pixels);
        let direction = input.direction;

        if self.virtual_cursor.is_some() {
            if let Some(pt) = dest
                && let Some(ref vc) = self.virtual_cursor
            {
                vc.move_to_and_wait(pt);
            }
            let saved_real = self.query_cursor_pos().ok();
            let res = (|| -> Result<()> {
                if let Some(pt) = dest {
                    self.move_pointer_abs(pt)?;
                    std::thread::sleep(Duration::from_millis(8));
                }
                self.with_held_chord(input.key.as_deref(), |this| {
                    for i in 0..ticks {
                        this.emit_scroll_tick(direction)?;
                        if i + 1 < ticks {
                            std::thread::sleep(Duration::from_millis(SCROLL_DELAY_MS));
                        }
                    }
                    Ok(())
                })
            })();
            if let Some(orig) = saved_real {
                let _ = self.move_pointer_abs(orig);
            }
            res
        } else {
            self.with_held_chord(input.key.as_deref(), |this| {
                if let Some(pt) = dest {
                    this.smooth_move_real(pt)?;
                    std::thread::sleep(Duration::from_millis(10));
                }
                for i in 0..ticks {
                    this.emit_scroll_tick(direction)?;
                    if i + 1 < ticks {
                        std::thread::sleep(Duration::from_millis(SCROLL_DELAY_MS));
                    }
                }
                Ok(())
            })
        }
    }

    fn press_key(&mut self, input: PressKeyInput) -> Result<()> {
        if let Some(target) = input.window {
            self.activate_window(ActivateWindowInput { window: target })?;
        }
        let keys = self.resolve_chord_evdev(&input.key)?;
        let hold_ms = press_key_hold_ms(input.duration);

        for &k in &keys {
            self.emit_evdev_key(k, true)?;
        }
        std::thread::sleep(Duration::from_millis(hold_ms));
        for &k in keys.iter().rev() {
            self.emit_evdev_key(k, false)?;
        }
        Ok(())
    }

    fn key_down(&mut self, input: KeyDownInput) -> Result<()> {
        let keys = self.resolve_chord_evdev(&input.key)?;
        for key in keys {
            if self.keyboard.press(None, (key.code() & 0xff) as u8)? {
                self.emit_evdev_key(key, true)?;
            }
        }
        Ok(())
    }

    fn key_up(&mut self, input: KeyUpInput) -> Result<()> {
        let keys = self.resolve_chord_evdev(&input.key)?;
        for key in keys.into_iter().rev() {
            if self.keyboard.release(None, (key.code() & 0xff) as u8) {
                self.emit_evdev_key(key, false)?;
            }
        }
        Ok(())
    }

    fn type_characters(&mut self, input: TypeCharactersInput) -> Result<usize> {
        if let Some(target) = input.window {
            self.activate_window(ActivateWindowInput { window: target })?;
        }
        let chars: Vec<char> = input.text.chars().collect();
        for (idx, ch) in chars.iter().enumerate() {
            let (key, shift) = char_to_evdev_key(*ch)?;
            if shift {
                self.emit_evdev_key(Key::KEY_LEFTSHIFT, true)?;
            }
            self.emit_evdev_key(key, true)?;
            std::thread::sleep(Duration::from_millis(KEY_HOLD_MS));
            self.emit_evdev_key(key, false)?;
            if shift {
                self.emit_evdev_key(Key::KEY_LEFTSHIFT, false)?;
            }
            if idx + 1 < chars.len() {
                std::thread::sleep(Duration::from_millis(CHAR_DELAY_MS));
            }
        }
        Ok(chars.len())
    }

    fn type_text(&mut self, input: TypeTextInput) -> Result<()> {
        validate_type_text_input(&input)?;
        if let Some(ref elem_id) = input.element_id {
            if let Ok(mut atspi) = AtSpiClient::connect(self.config.timeout) {
                let _ = atspi.grab_focus(elem_id);
                if let Ok(true) = atspi.set_or_insert_editable_text(elem_id, &input.text) {
                    return Ok(());
                }
            }
            self.click(ClickInput {
                element_id: Some(elem_id.clone()),
                window: input.window,
                ..Default::default()
            })?;
        } else if let Some(target) = input.window {
            self.activate_window(ActivateWindowInput { window: target })?;
        }

        // For non-ASCII or multiline text, paste safely via wl-copy while restoring prior clipboard
        let needs_paste = input.text.chars().any(|c| !c.is_ascii() || c == '\n' || c == '\r');
        if needs_paste {
            let prev = Command::new("wl-paste")
                .arg("--no-newline")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| o.stdout);
            if let Ok(mut child) = Command::new("wl-copy")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(input.text.as_bytes());
                }
                let _ = child.wait();
                std::thread::sleep(Duration::from_millis(20));
                let paste_res = self.press_key(PressKeyInput {
                    key: "ctrl+v".to_string(),
                    duration: None,
                    window: None,
                });
                std::thread::sleep(Duration::from_millis(40));
                if let Some(prev_bytes) = prev
                    && let Ok(mut restore) = Command::new("wl-copy")
                        .stdin(Stdio::piped())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                {
                    if let Some(mut stdin) = restore.stdin.take() {
                        let _ = stdin.write_all(&prev_bytes);
                    }
                    let _ = restore.wait();
                }
                return paste_res;
            }
        }

        let _ = self.type_characters(TypeCharactersInput {
            text: input.text,
            window: None,
        })?;
        Ok(())
    }

    fn clipboard_read(&mut self, input: ClipboardReadInput) -> Result<ClipboardHandle> {
        if self.clipboard.len() >= MAX_CLIPBOARD_HANDLES {
            bail!("too many clipboard handles; release unused handles");
        }
        let saved = self.read_wayland_clipboard();

        let captured_res = (|| -> Result<ClipboardSnapshot> {
            let _ = Command::new("wl-copy")
                .arg("--clear")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if let Some(target) = input.window {
                self.activate_window(ActivateWindowInput { window: target })?;
                std::thread::sleep(Duration::from_millis(30));
            }
            self.press_key(PressKeyInput {
                key: "ctrl+c".to_string(),
                duration: None,
                window: None,
            })?;

            let deadline = Instant::now() + Duration::from_millis(450);
            let mut snap = ClipboardSnapshot::default();
            while Instant::now() < deadline {
                snap = self.read_wayland_clipboard();
                if !snap.formats.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(snap)
        })();

        let _ = self.write_wayland_clipboard(&saved);
        let captured = captured_res?;
        self.clipboard.insert(captured)
    }

    fn clipboard_write(&mut self, input: ClipboardWriteInput) -> Result<()> {
        let snap = self.clipboard.get(&input.handle)?.clone();
        let saved = self.read_wayland_clipboard();

        let write_res = (|| -> Result<()> {
            self.write_wayland_clipboard(&snap)?;
            std::thread::sleep(Duration::from_millis(25));
            if let Some(target) = input.window {
                self.activate_window(ActivateWindowInput { window: target })?;
                std::thread::sleep(Duration::from_millis(30));
            }
            self.press_key(PressKeyInput {
                key: "ctrl+v".to_string(),
                duration: None,
                window: None,
            })?;
            std::thread::sleep(Duration::from_millis(80));
            Ok(())
        })();

        let _ = self.write_wayland_clipboard(&saved);
        write_res
    }

    fn clipboard_release(&mut self, input: ClipboardReleaseInput) -> Result<()> {
        self.clipboard.release(&input.handle)
    }
}

impl Drop for WaylandClient {
    fn drop(&mut self) {
        if self.active_drag.take().is_some() {
            let _ = self.emit_mouse_button(MouseButton::Left, false);
        }
        if let Some(orig) = self.drag_saved_cursor.take() {
            let _ = self.move_pointer_abs(orig);
        }
        if let Some(ref vc) = self.virtual_cursor {
            vc.set_pressed(false);
            vc.hide();
        }
        self.virtual_cursor.take();
        let held = self.keyboard.drain_reverse_order();
        for (_, kc) in held {
            let _ = self.emit_evdev_key(Key::new(u16::from(kc)), false);
        }
    }
}

fn find_hyprland_socket() -> Option<PathBuf> {
    let sig = env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    if sig.is_empty() {
        return None;
    }
    if let Ok(xdg) = env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(xdg)
            .join("hypr")
            .join(&sig)
            .join(".socket.sock");
        if p.exists() {
            return Some(p);
        }
    }
    let fallback = PathBuf::from("/tmp/hypr").join(&sig).join(".socket.sock");
    if fallback.exists() {
        Some(fallback)
    } else {
        None
    }
}

fn create_uinput_device() -> Result<VirtualDevice> {
    let mut keys = AttributeSet::<Key>::new();
    for code in 1u16..=248 {
        keys.insert(Key::new(code));
    }
    keys.insert(Key::BTN_LEFT);
    keys.insert(Key::BTN_RIGHT);
    keys.insert(Key::BTN_MIDDLE);

    let mut rels = AttributeSet::<RelativeAxisType>::new();
    rels.insert(RelativeAxisType::REL_X);
    rels.insert(RelativeAxisType::REL_Y);
    rels.insert(RelativeAxisType::REL_WHEEL);
    rels.insert(RelativeAxisType::REL_HWHEEL);

    let dev = VirtualDeviceBuilder::new()?
        .name("sky-linux-virtual-input")
        .with_keys(&keys)?
        .with_relative_axes(&rels)?
        .build()?;
    Ok(dev)
}

fn keysym_to_evdev_key_with_shift(sym: u32) -> Result<(Key, bool)> {
    let pair = match sym {
        0x0041 | 0x0061 => (Key::KEY_A, false),
        0x0042 | 0x0062 => (Key::KEY_B, false),
        0x0043 | 0x0063 => (Key::KEY_C, false),
        0x0044 | 0x0064 => (Key::KEY_D, false),
        0x0045 | 0x0065 => (Key::KEY_E, false),
        0x0046 | 0x0066 => (Key::KEY_F, false),
        0x0047 | 0x0067 => (Key::KEY_G, false),
        0x0048 | 0x0068 => (Key::KEY_H, false),
        0x0049 | 0x0069 => (Key::KEY_I, false),
        0x004a | 0x006a => (Key::KEY_J, false),
        0x004b | 0x006b => (Key::KEY_K, false),
        0x004c | 0x006c => (Key::KEY_L, false),
        0x004d | 0x006d => (Key::KEY_M, false),
        0x004e | 0x006e => (Key::KEY_N, false),
        0x004f | 0x006f => (Key::KEY_O, false),
        0x0050 | 0x0070 => (Key::KEY_P, false),
        0x0051 | 0x0071 => (Key::KEY_Q, false),
        0x0052 | 0x0072 => (Key::KEY_R, false),
        0x0053 | 0x0073 => (Key::KEY_S, false),
        0x0054 | 0x0074 => (Key::KEY_T, false),
        0x0055 | 0x0075 => (Key::KEY_U, false),
        0x0056 | 0x0076 => (Key::KEY_V, false),
        0x0057 | 0x0077 => (Key::KEY_W, false),
        0x0058 | 0x0078 => (Key::KEY_X, false),
        0x0059 | 0x0079 => (Key::KEY_Y, false),
        0x005a | 0x007a => (Key::KEY_Z, false),
        0x0030 => (Key::KEY_0, false),
        0x0031 => (Key::KEY_1, false),
        0x0032 => (Key::KEY_2, false),
        0x0033 => (Key::KEY_3, false),
        0x0034 => (Key::KEY_4, false),
        0x0035 => (Key::KEY_5, false),
        0x0036 => (Key::KEY_6, false),
        0x0037 => (Key::KEY_7, false),
        0x0038 => (Key::KEY_8, false),
        0x0039 => (Key::KEY_9, false),
        0x0020 => (Key::KEY_SPACE, false),
        0x0021 => (Key::KEY_1, true),         // !
        0x0022 => (Key::KEY_APOSTROPHE, true), // "
        0x0023 => (Key::KEY_3, true),         // #
        0x0024 => (Key::KEY_4, true),         // $
        0x0025 => (Key::KEY_5, true),         // %
        0x0026 => (Key::KEY_7, true),         // &
        0x0027 => (Key::KEY_APOSTROPHE, false),
        0x0028 => (Key::KEY_9, true),         // (
        0x0029 => (Key::KEY_0, true),         // )
        0x002a => (Key::KEY_8, true),         // *
        0x002b => (Key::KEY_EQUAL, true),     // +
        0x002c => (Key::KEY_COMMA, false),
        0x002d => (Key::KEY_MINUS, false),
        0x002e => (Key::KEY_DOT, false),
        0x002f => (Key::KEY_SLASH, false),
        0x003a => (Key::KEY_SEMICOLON, true), // :
        0x003b => (Key::KEY_SEMICOLON, false),
        0x003c => (Key::KEY_COMMA, true),     // <
        0x003d => (Key::KEY_EQUAL, false),
        0x003e => (Key::KEY_DOT, true),       // >
        0x003f => (Key::KEY_SLASH, true),     // ?
        0x0040 => (Key::KEY_2, true),         // @
        0x005b => (Key::KEY_LEFTBRACE, false),
        0x005c => (Key::KEY_BACKSLASH, false),
        0x005d => (Key::KEY_RIGHTBRACE, false),
        0x005e => (Key::KEY_6, true),         // ^
        0x005f => (Key::KEY_MINUS, true),     // _
        0x0060 => (Key::KEY_GRAVE, false),
        0x007b => (Key::KEY_LEFTBRACE, true), // {
        0x007c => (Key::KEY_BACKSLASH, true), // |
        0x007d => (Key::KEY_RIGHTBRACE, true),// }
        0x007e => (Key::KEY_GRAVE, true),     // ~
        0xff08 => (Key::KEY_BACKSPACE, false),
        0xff09 => (Key::KEY_TAB, false),
        0xff0d => (Key::KEY_ENTER, false),
        0xff13 => (Key::KEY_PAUSE, false),
        0xff14 => (Key::KEY_SCROLLLOCK, false),
        0xff15 => (Key::KEY_SYSRQ, false),
        0xff1b => (Key::KEY_ESC, false),
        0xffff => (Key::KEY_DELETE, false),
        0xff50 => (Key::KEY_HOME, false),
        0xff51 => (Key::KEY_LEFT, false),
        0xff52 => (Key::KEY_UP, false),
        0xff53 => (Key::KEY_RIGHT, false),
        0xff54 => (Key::KEY_DOWN, false),
        0xff55 => (Key::KEY_PAGEUP, false),
        0xff56 => (Key::KEY_PAGEDOWN, false),
        0xff57 => (Key::KEY_END, false),
        0xff63 => (Key::KEY_INSERT, false),
        0xff67 => (Key::KEY_COMPOSE, false),
        0xff7f => (Key::KEY_NUMLOCK, false),
        0xff8d => (Key::KEY_KPENTER, false),
        0xffaa => (Key::KEY_KPASTERISK, false),
        0xffab => (Key::KEY_KPPLUS, false),
        0xffac => (Key::KEY_KPCOMMA, false),
        0xffad => (Key::KEY_KPMINUS, false),
        0xffae => (Key::KEY_KPDOT, false),
        0xffaf => (Key::KEY_KPSLASH, false),
        0xffb0 => (Key::KEY_KP0, false),
        0xffb1 => (Key::KEY_KP1, false),
        0xffb2 => (Key::KEY_KP2, false),
        0xffb3 => (Key::KEY_KP3, false),
        0xffb4 => (Key::KEY_KP4, false),
        0xffb5 => (Key::KEY_KP5, false),
        0xffb6 => (Key::KEY_KP6, false),
        0xffb7 => (Key::KEY_KP7, false),
        0xffb8 => (Key::KEY_KP8, false),
        0xffb9 => (Key::KEY_KP9, false),
        0xffbd => (Key::KEY_KPEQUAL, false),
        0xffbe => (Key::KEY_F1, false),
        0xffbf => (Key::KEY_F2, false),
        0xffc0 => (Key::KEY_F3, false),
        0xffc1 => (Key::KEY_F4, false),
        0xffc2 => (Key::KEY_F5, false),
        0xffc3 => (Key::KEY_F6, false),
        0xffc4 => (Key::KEY_F7, false),
        0xffc5 => (Key::KEY_F8, false),
        0xffc6 => (Key::KEY_F9, false),
        0xffc7 => (Key::KEY_F10, false),
        0xffc8 => (Key::KEY_F11, false),
        0xffc9 => (Key::KEY_F12, false),
        0xffca => (Key::KEY_F13, false),
        0xffcb => (Key::KEY_F14, false),
        0xffcc => (Key::KEY_F15, false),
        0xffcd => (Key::KEY_F16, false),
        0xffce => (Key::KEY_F17, false),
        0xffcf => (Key::KEY_F18, false),
        0xffd0 => (Key::KEY_F19, false),
        0xffd1 => (Key::KEY_F20, false),
        XK_SHIFT_L => (Key::KEY_LEFTSHIFT, false),
        XK_SHIFT_R => (Key::KEY_RIGHTSHIFT, false),
        XK_CONTROL_L => (Key::KEY_LEFTCTRL, false),
        XK_CONTROL_R => (Key::KEY_RIGHTCTRL, false),
        XK_CAPS_LOCK => (Key::KEY_CAPSLOCK, false),
        XK_ALT_L | XK_META_L => (Key::KEY_LEFTALT, false),
        XK_ALT_R | XK_META_R => (Key::KEY_RIGHTALT, false),
        XK_SUPER_L => (Key::KEY_LEFTMETA, false),
        XK_SUPER_R => (Key::KEY_RIGHTMETA, false),
        other => bail!("unsupported Wayland/evdev keysym 0x{other:x}"),
    };
    Ok(pair)
}

fn keysym_to_evdev_key(sym: u32) -> Result<Key> {
    Ok(keysym_to_evdev_key_with_shift(sym)?.0)
}

fn char_to_evdev_key(ch: char) -> Result<(Key, bool)> {
    let pair = match ch {
        'a'..='z' => (keysym_to_evdev_key(ch as u32)?, false),
        'A'..='Z' => (keysym_to_evdev_key(ch as u32)?, true),
        '0'..='9' => (keysym_to_evdev_key(ch as u32)?, false),
        ' ' => (Key::KEY_SPACE, false),
        '\n' | '\r' => (Key::KEY_ENTER, false),
        '\t' => (Key::KEY_TAB, false),
        '-' => (Key::KEY_MINUS, false),
        '_' => (Key::KEY_MINUS, true),
        '=' => (Key::KEY_EQUAL, false),
        '+' => (Key::KEY_EQUAL, true),
        '[' => (Key::KEY_LEFTBRACE, false),
        '{' => (Key::KEY_LEFTBRACE, true),
        ']' => (Key::KEY_RIGHTBRACE, false),
        '}' => (Key::KEY_RIGHTBRACE, true),
        '\\' => (Key::KEY_BACKSLASH, false),
        '|' => (Key::KEY_BACKSLASH, true),
        ';' => (Key::KEY_SEMICOLON, false),
        ':' => (Key::KEY_SEMICOLON, true),
        '\'' => (Key::KEY_APOSTROPHE, false),
        '"' => (Key::KEY_APOSTROPHE, true),
        '`' => (Key::KEY_GRAVE, false),
        '~' => (Key::KEY_GRAVE, true),
        ',' => (Key::KEY_COMMA, false),
        '<' => (Key::KEY_COMMA, true),
        '.' => (Key::KEY_DOT, false),
        '>' => (Key::KEY_DOT, true),
        '/' => (Key::KEY_SLASH, false),
        '?' => (Key::KEY_SLASH, true),
        '!' => (Key::KEY_1, true),
        '@' => (Key::KEY_2, true),
        '#' => (Key::KEY_3, true),
        '$' => (Key::KEY_4, true),
        '%' => (Key::KEY_5, true),
        '^' => (Key::KEY_6, true),
        '&' => (Key::KEY_7, true),
        '*' => (Key::KEY_8, true),
        '(' => (Key::KEY_9, true),
        ')' => (Key::KEY_0, true),
        other => bail!("unsupported character for Wayland uinput typing: {other:?}"),
    };
    Ok(pair)
}
