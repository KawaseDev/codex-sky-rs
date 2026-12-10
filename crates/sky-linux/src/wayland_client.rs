use std::collections::{HashMap, HashSet};
use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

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

use crate::accessibility::{ActionDialog, AtSpiClient, snapshot_window_tree};
use crate::apps;
use crate::clipboard::{ClipboardFormat, ClipboardSnapshot, ClipboardState};
use crate::keys::{
    KeyboardState, XK_ALT_L, XK_ALT_R, XK_CAPS_LOCK, XK_CONTROL_L, XK_CONTROL_R, XK_META_L,
    XK_META_R, XK_SHIFT_L, XK_SHIFT_R, XK_SUPER_L, XK_SUPER_R, parse_key_chord,
};
use crate::move_path::{STEP_INTERVAL, path_points};
use crate::screenshot::{
    composite_rgba_over_rgb, render_mouse_pointer, write_temp_jpeg,
};
use crate::x11_client::{
    CHAR_DELAY_MS, CLICK_HOLD_MS, MULTI_CLICK_DELAY_MS, SCROLL_DELAY_MS, scroll_ticks,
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
    wayland_connected: bool,
    addr_to_id: HashMap<String, u32>,
    id_to_addr: HashMap<u32, String>,
    id_to_pid: HashMap<u32, u32>,
    uinput: Option<VirtualDevice>,
    keyboard: KeyboardState,
    clipboard: ClipboardState,
    active_drag: Option<Point>,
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

        Ok(Self {
            hypr_socket,
            wayland_connected,
            addr_to_id: HashMap::new(),
            id_to_addr: HashMap::new(),
            id_to_pid: HashMap::new(),
            uinput,
            keyboard: KeyboardState::new(),
            clipboard: ClipboardState::new(),
            active_drag: None,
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

    fn move_pointer_abs(&mut self, target: Point) -> Result<()> {
        if self.hypr_socket.is_some() {
            let _ = self.hypr_ipc(&format!("dispatch movecursor {} {}", target.x, target.y));
            return Ok(());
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

    fn smooth_move(&mut self, end: Point) -> Result<()> {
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
                    None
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
        let _ = self.hypr_ipc(&format!("dispatch focuswindow address:{addr}"))?;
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

        if self.config.mouse_size_px > 0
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
        let win = if let Some(target) = input.window {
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

        let pid = self.id_to_pid.get(&win.id).copied();
        let (ax_tree, ax_tree_source) =
            snapshot_window_tree(&win, pid, input.query.as_deref(), self.config.timeout);

        let mut screenshots = Vec::new();
        if input.include_screenshot.unwrap_or(false) {
            screenshots.push(self.get_screenshot(GetScreenshotInput {
                window: Some(win.target()),
            })?);
        }

        Ok(WindowStateRaw {
            window: win,
            focused_modal: None,
            ax_tree,
            ax_tree_source,
            screenshots,
        })
    }

    fn perform_secondary_action(
        &mut self,
        input: PerformSecondaryActionInput,
    ) -> Result<serde_json::Value> {
        let before: HashSet<u32> = self
            .list_windows()
            .unwrap_or_default()
            .into_iter()
            .map(|w| w.id)
            .collect();
        let mut atspi = AtSpiClient::connect(self.config.timeout)?;
        let performed = atspi.perform_action(&input.element_id, &input.action)?;
        std::thread::sleep(Duration::from_millis(80));
        let dialog = self
            .list_windows()
            .unwrap_or_default()
            .into_iter()
            .find(|w| !before.contains(&w.id));

        let mut out = serde_json::Map::new();
        out.insert("performed".to_string(), serde_json::Value::Bool(performed));
        if let Some(win) = dialog {
            out.insert(
                "dialog".to_string(),
                serde_json::to_value(ActionDialog { window: win })?,
            );
        }
        Ok(serde_json::Value::Object(out))
    }

    fn click(&mut self, input: ClickInput) -> Result<()> {
        if input.element_id.is_some() && (input.x.is_some() || input.y.is_some()) {
            bail!("click cannot specify both element_id and x/y coordinates");
        }
        if input.x.is_some() != input.y.is_some() {
            bail!("click requires both x and y when specifying coordinates");
        }
        let count = input.click_count.unwrap_or(1);
        if count == 0 {
            bail!("click_count must be at least 1");
        }
        if let Some(target) = input.window {
            self.activate_window(ActivateWindowInput { window: target })?;
        }
        if let Some(ref elem_id) = input.element_id {
            let pt = self.resolve_element_point(elem_id)?;
            self.smooth_move(pt)?;
        } else if let (Some(x), Some(y)) = (input.x, input.y) {
            self.smooth_move(Point { x, y })?;
        }

        let hold_ms = input.duration.unwrap_or(CLICK_HOLD_MS);
        let btn = input.mouse_button.unwrap_or(MouseButton::Left);

        for i in 0..count {
            self.emit_mouse_button(btn, true)?;
            std::thread::sleep(Duration::from_millis(hold_ms));
            self.emit_mouse_button(btn, false)?;
            if i + 1 < count {
                std::thread::sleep(Duration::from_millis(MULTI_CLICK_DELAY_MS));
            }
        }
        Ok(())
    }

    fn move_cursor(&mut self, input: MoveInput) -> Result<()> {
        self.smooth_move(Point {
            x: input.x,
            y: input.y,
        })
    }

    fn move_relative(&mut self, input: MoveRelativeInput) -> Result<()> {
        let cur = self.query_cursor_pos()?;
        self.smooth_move(Point {
            x: cur.x.saturating_add(input.dx),
            y: cur.y.saturating_add(input.dy),
        })
    }

    fn drag(&mut self, input: DragInput) -> Result<()> {
        if input.path.len() < 2 {
            bail!("drag requires a path with at least 2 points");
        }
        self.smooth_move(input.path[0])?;
        self.emit_mouse_button(MouseButton::Left, true)?;
        std::thread::sleep(Duration::from_millis(CLICK_HOLD_MS));
        for &pt in &input.path[1..] {
            self.smooth_move(pt)?;
        }
        self.emit_mouse_button(MouseButton::Left, false)?;
        Ok(())
    }

    fn drag_handle(&mut self, input: DragHandleInput) -> Result<()> {
        match input {
            DragHandleInput::Start { x, y } => {
                if self.active_drag.is_some() {
                    bail!("drag_handle already active");
                }
                let pt = Point { x, y };
                self.smooth_move(pt)?;
                self.emit_mouse_button(MouseButton::Left, true)?;
                self.active_drag = Some(pt);
                Ok(())
            }
            DragHandleInput::MoveTo { x, y } => {
                if self.active_drag.is_none() {
                    bail!("drag_handle is not active; call start first");
                }
                let pt = Point { x, y };
                self.smooth_move(pt)?;
                self.active_drag = Some(pt);
                Ok(())
            }
            DragHandleInput::End => {
                if self.active_drag.take().is_none() {
                    bail!("drag_handle is not active");
                }
                self.emit_mouse_button(MouseButton::Left, false)?;
                Ok(())
            }
        }
    }

    fn scroll(&mut self, input: ScrollInput) -> Result<()> {
        if input.element_id.is_some() && (input.x.is_some() || input.y.is_some()) {
            bail!("scroll cannot specify both element_id and x/y coordinates");
        }
        if let Some(ref elem_id) = input.element_id {
            let pt = self.resolve_element_point(elem_id)?;
            self.smooth_move(pt)?;
        } else if let (Some(x), Some(y)) = (input.x, input.y) {
            self.smooth_move(Point { x, y })?;
        }

        let ticks = scroll_ticks(input.pixels);
        for i in 0..ticks {
            self.emit_scroll_tick(input.direction)?;
            if i + 1 < ticks {
                std::thread::sleep(Duration::from_millis(SCROLL_DELAY_MS));
            }
        }
        Ok(())
    }

    fn press_key(&mut self, input: PressKeyInput) -> Result<()> {
        if let Some(target) = input.window {
            self.activate_window(ActivateWindowInput { window: target })?;
        }
        let syms = parse_key_chord(&input.key)?;
        let keys: Vec<Key> = syms
            .iter()
            .map(|&s| keysym_to_evdev_key(s))
            .collect::<Result<_>>()?;
        let hold_ms = input.duration.unwrap_or(CLICK_HOLD_MS);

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
        let syms = parse_key_chord(&input.key)?;
        for sym in syms {
            let key = keysym_to_evdev_key(sym)?;
            if self.keyboard.press(None, (key.code() & 0xff) as u8)? {
                self.emit_evdev_key(key, true)?;
            }
        }
        Ok(())
    }

    fn key_up(&mut self, input: KeyUpInput) -> Result<()> {
        let syms = parse_key_chord(&input.key)?;
        for sym in syms.into_iter().rev() {
            let key = keysym_to_evdev_key(sym)?;
            if self.keyboard.release(None, (key.code() & 0xff) as u8) {
                self.emit_evdev_key(key, false)?;
            }
        }
        Ok(())
    }

    fn type_characters(&mut self, input: TypeCharactersInput) -> Result<()> {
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
            std::thread::sleep(Duration::from_millis(CLICK_HOLD_MS));
            self.emit_evdev_key(key, false)?;
            if shift {
                self.emit_evdev_key(Key::KEY_LEFTSHIFT, false)?;
            }
            if idx + 1 < chars.len() {
                std::thread::sleep(Duration::from_millis(CHAR_DELAY_MS));
            }
        }
        Ok(())
    }

    fn type_text(&mut self, input: TypeTextInput) -> Result<()> {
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
        }
        self.type_characters(TypeCharactersInput {
            text: input.text,
            window: input.window,
        })
    }

    fn clipboard_read(&mut self, _input: ClipboardReadInput) -> Result<ClipboardHandle> {
        let output = Command::new("wl-paste")
            .arg("--no-newline")
            .output()
            .context("failed to execute `wl-paste`")?;
        let snap = if output.status.success() {
            ClipboardSnapshot {
                formats: vec![ClipboardFormat {
                    name: "text/plain;charset=utf-8".to_string(),
                    data: output.stdout,
                }],
            }
        } else {
            ClipboardSnapshot::default()
        };
        self.clipboard.insert(snap)
    }

    fn clipboard_write(&mut self, input: ClipboardWriteInput) -> Result<()> {
        let snap = self.clipboard.get(&input.handle)?.clone();
        let bytes = snap
            .plain_text()
            .map(|s| s.into_bytes())
            .or_else(|| snap.formats.first().map(|f| f.data.clone()))
            .unwrap_or_default();

        let mut child = Command::new("wl-copy")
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

    fn clipboard_release(&mut self, input: ClipboardReleaseInput) -> Result<()> {
        self.clipboard.release(&input.handle)
    }
}

impl Drop for WaylandClient {
    fn drop(&mut self) {
        if self.active_drag.take().is_some() {
            let _ = self.emit_mouse_button(MouseButton::Left, false);
        }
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

fn keysym_to_evdev_key(sym: u32) -> Result<Key> {
    let key = match sym {
        0x0041 | 0x0061 => Key::KEY_A,
        0x0042 | 0x0062 => Key::KEY_B,
        0x0043 | 0x0063 => Key::KEY_C,
        0x0044 | 0x0064 => Key::KEY_D,
        0x0045 | 0x0065 => Key::KEY_E,
        0x0046 | 0x0066 => Key::KEY_F,
        0x0047 | 0x0067 => Key::KEY_G,
        0x0048 | 0x0068 => Key::KEY_H,
        0x0049 | 0x0069 => Key::KEY_I,
        0x004a | 0x006a => Key::KEY_J,
        0x004b | 0x006b => Key::KEY_K,
        0x004c | 0x006c => Key::KEY_L,
        0x004d | 0x006d => Key::KEY_M,
        0x004e | 0x006e => Key::KEY_N,
        0x004f | 0x006f => Key::KEY_O,
        0x0050 | 0x0070 => Key::KEY_P,
        0x0051 | 0x0071 => Key::KEY_Q,
        0x0052 | 0x0072 => Key::KEY_R,
        0x0053 | 0x0073 => Key::KEY_S,
        0x0054 | 0x0074 => Key::KEY_T,
        0x0055 | 0x0075 => Key::KEY_U,
        0x0056 | 0x0076 => Key::KEY_V,
        0x0057 | 0x0077 => Key::KEY_W,
        0x0058 | 0x0078 => Key::KEY_X,
        0x0059 | 0x0079 => Key::KEY_Y,
        0x005a | 0x007a => Key::KEY_Z,
        0x0030 => Key::KEY_0,
        0x0031 => Key::KEY_1,
        0x0032 => Key::KEY_2,
        0x0033 => Key::KEY_3,
        0x0034 => Key::KEY_4,
        0x0035 => Key::KEY_5,
        0x0036 => Key::KEY_6,
        0x0037 => Key::KEY_7,
        0x0038 => Key::KEY_8,
        0x0039 => Key::KEY_9,
        0x0020 => Key::KEY_SPACE,
        0x002d => Key::KEY_MINUS,
        0x003d => Key::KEY_EQUAL,
        0x005b => Key::KEY_LEFTBRACE,
        0x005d => Key::KEY_RIGHTBRACE,
        0x005c => Key::KEY_BACKSLASH,
        0x003b => Key::KEY_SEMICOLON,
        0x0027 => Key::KEY_APOSTROPHE,
        0x0060 => Key::KEY_GRAVE,
        0x002c => Key::KEY_COMMA,
        0x002e => Key::KEY_DOT,
        0x002f => Key::KEY_SLASH,
        0xff08 => Key::KEY_BACKSPACE,
        0xff09 => Key::KEY_TAB,
        0xff0d => Key::KEY_ENTER,
        0xff1b => Key::KEY_ESC,
        0xffff => Key::KEY_DELETE,
        0xff50 => Key::KEY_HOME,
        0xff51 => Key::KEY_LEFT,
        0xff52 => Key::KEY_UP,
        0xff53 => Key::KEY_RIGHT,
        0xff54 => Key::KEY_DOWN,
        0xff55 => Key::KEY_PAGEUP,
        0xff56 => Key::KEY_PAGEDOWN,
        0xff57 => Key::KEY_END,
        0xff63 => Key::KEY_INSERT,
        0xffbe => Key::KEY_F1,
        0xffbf => Key::KEY_F2,
        0xffc0 => Key::KEY_F3,
        0xffc1 => Key::KEY_F4,
        0xffc2 => Key::KEY_F5,
        0xffc3 => Key::KEY_F6,
        0xffc4 => Key::KEY_F7,
        0xffc5 => Key::KEY_F8,
        0xffc6 => Key::KEY_F9,
        0xffc7 => Key::KEY_F10,
        0xffc8 => Key::KEY_F11,
        0xffc9 => Key::KEY_F12,
        XK_SHIFT_L => Key::KEY_LEFTSHIFT,
        XK_SHIFT_R => Key::KEY_RIGHTSHIFT,
        XK_CONTROL_L => Key::KEY_LEFTCTRL,
        XK_CONTROL_R => Key::KEY_RIGHTCTRL,
        XK_CAPS_LOCK => Key::KEY_CAPSLOCK,
        XK_ALT_L | XK_META_L => Key::KEY_LEFTALT,
        XK_ALT_R | XK_META_R => Key::KEY_RIGHTALT,
        XK_SUPER_L => Key::KEY_LEFTMETA,
        XK_SUPER_R => Key::KEY_RIGHTMETA,
        other => bail!("unsupported Wayland/evdev keysym 0x{other:x}"),
    };
    Ok(key)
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
