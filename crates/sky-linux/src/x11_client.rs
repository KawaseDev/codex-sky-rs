use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use sky_protocol::{
    ActivateWindowInput, ClickInput, ClipboardHandle, ClipboardReadInput, ClipboardReleaseInput,
    ClipboardWriteInput, DragHandleInput, DragInput, GetScreenshotInput, GetWindowStateInput,
    KeyDownInput, KeyUpInput, LaunchAppInput, ListAppsApp, MouseButton, MoveInput,
    MoveRelativeInput, PerformSecondaryActionInput, Point, PressKeyInput, ScreenshotRef,
    ScrollInput, TypeCharactersInput, TypeTextInput, Window, WindowStateRaw,
};
use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError, ReplyOrIdError};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ButtonPressEvent, ButtonReleaseEvent, ClientMessageData, ClientMessageEvent,
    ConfigureWindowAux, ConnectionExt as _, EventMask, InputFocus, KeyButMask, KeyPressEvent,
    KeyReleaseEvent, MapState, Motion, MotionNotifyEvent, StackMode,
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, CLIENT_MESSAGE_EVENT, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::accessibility::{ActionDialog, AtSpiClient, snapshot_window_tree};
use crate::apps;
use crate::clipboard::{
    ClipboardSnapshot, ClipboardState, SelectionReader, X11ClipboardLock,
    acquire_clipboard_lock_window, intern_atom, release_clipboard_lock_window,
};
use crate::keys::{
    KeyboardState, KeysymMap, XK_CONTROL_L, char_to_keysym, keysym_to_x11_mod_mask, parse_key_chord,
};
use crate::move_path::{STEP_INTERVAL, path_points};
use crate::screenshot::{WindowBuffer, capture_x11_screenshot};
use crate::virtual_cursor::{VIRTUAL_CURSOR_ATOM_NAME, VirtualCursor};
use crate::{ClientConfig, DesktopClient};

/// Exact interaction timings matching `sky_linux_x64`.
pub const CLICK_HOLD_MS: u64 = 12;
pub const MULTI_CLICK_DELAY_MS: u64 = 33;
pub const CHAR_DELAY_MS: u64 = 33;
pub const SCROLL_DELAY_MS: u64 = 36;
pub const DEFAULT_SCROLL_PIXELS: u16 = 100;

/// Compute exact scroll wheel tick count from requested pixels (`max(1, round(pixels / 100))`).
pub fn scroll_ticks(pixels: Option<u16>) -> u32 {
    let px = pixels.unwrap_or(DEFAULT_SCROLL_PIXELS);
    (f64::from(px) / 100.0).round().max(1.0) as u32
}

/// Detect fatal X11 connection/IO errors that require restarting the `sky_linux server` daemon.
pub fn is_x11_connection_error(err: &anyhow::Error) -> bool {
    for cause in err.chain() {
        if cause.downcast_ref::<ConnectionError>().is_some() {
            return true;
        }
        if let Some(reply_or_id) = cause.downcast_ref::<ReplyOrIdError>()
            && matches!(reply_or_id, ReplyOrIdError::ConnectionError(_))
        {
            return true;
        }
        if let Some(reply_err) = cause.downcast_ref::<ReplyError>()
            && matches!(reply_err, ReplyError::ConnectionError(_))
        {
            return true;
        }
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>()
            && matches!(
                io_err.kind(),
                std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::NotConnected
            )
        {
            return true;
        }
    }
    false
}

/// Cached EWMH / ICCCM atoms.
struct Atoms {
    net_client_list_stacking: Atom,
    net_client_list: Atom,
    net_active_window: Atom,
    net_wm_name: Atom,
    net_wm_window_type: Atom,
    net_wm_window_type_dialog: Atom,
    net_wm_window_type_menu: Atom,
    net_wm_window_type_popup_menu: Atom,
    net_wm_window_type_dropdown_menu: Atom,
    net_wm_window_type_tooltip: Atom,
    net_wm_window_type_dock: Atom,
    net_wm_window_type_desktop: Atom,
    net_wm_window_type_notification: Atom,
    net_wm_state: Atom,
    net_wm_state_modal: Atom,
    net_wm_state_hidden: Atom,
    net_wm_pid: Atom,
    virtual_cursor: Atom,
}

impl Atoms {
    fn intern(conn: &RustConnection) -> Result<Self> {
        Ok(Self {
            net_client_list_stacking: intern_atom(conn, "_NET_CLIENT_LIST_STACKING")?,
            net_client_list: intern_atom(conn, "_NET_CLIENT_LIST")?,
            net_active_window: intern_atom(conn, "_NET_ACTIVE_WINDOW")?,
            net_wm_name: intern_atom(conn, "_NET_WM_NAME")?,
            net_wm_window_type: intern_atom(conn, "_NET_WM_WINDOW_TYPE")?,
            net_wm_window_type_dialog: intern_atom(conn, "_NET_WM_WINDOW_TYPE_DIALOG")?,
            net_wm_window_type_menu: intern_atom(conn, "_NET_WM_WINDOW_TYPE_MENU")?,
            net_wm_window_type_popup_menu: intern_atom(conn, "_NET_WM_WINDOW_TYPE_POPUP_MENU")?,
            net_wm_window_type_dropdown_menu: intern_atom(
                conn,
                "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
            )?,
            net_wm_window_type_tooltip: intern_atom(conn, "_NET_WM_WINDOW_TYPE_TOOLTIP")?,
            net_wm_window_type_dock: intern_atom(conn, "_NET_WM_WINDOW_TYPE_DOCK")?,
            net_wm_window_type_desktop: intern_atom(conn, "_NET_WM_WINDOW_TYPE_DESKTOP")?,
            net_wm_window_type_notification: intern_atom(
                conn,
                "_NET_WM_WINDOW_TYPE_NOTIFICATION",
            )?,
            net_wm_state: intern_atom(conn, "_NET_WM_STATE")?,
            net_wm_state_modal: intern_atom(conn, "_NET_WM_STATE_MODAL")?,
            net_wm_state_hidden: intern_atom(conn, "_NET_WM_STATE_HIDDEN")?,
            net_wm_pid: intern_atom(conn, "_NET_WM_PID")?,
            virtual_cursor: intern_atom(conn, VIRTUAL_CURSOR_ATOM_NAME)?,
        })
    }
}

/// Per-window background interaction session (tracks virtual pointer + XComposite redirect).
struct BackgroundSession {
    cursor_x: i16,
    cursor_y: i16,
    mod_mask: u16,
    buffer: WindowBuffer,
}

impl BackgroundSession {
    fn open(conn: &RustConnection, window: u32) -> Result<Self> {
        let geom = conn
            .get_geometry(window)?
            .reply()
            .with_context(|| format!("window {window} does not exist"))?;
        let buffer = WindowBuffer::redirect(conn, window)?;
        Ok(Self {
            cursor_x: (geom.width / 2) as i16,
            cursor_y: (geom.height / 2) as i16,
            mod_mask: 0,
            buffer,
        })
    }
}

/// Complete X11 full-desktop + targeted background-window automation client.
pub struct X11FullDesktopClient {
    conn: RustConnection,
    screen_num: usize,
    root: u32,
    atoms: Atoms,
    keymap: KeysymMap,
    keyboard: KeyboardState,
    clipboard: ClipboardState,
    bg_sessions: HashMap<u32, BackgroundSession>,
    virtual_cursor: Option<VirtualCursor>,
    active_drag: bool,
    config: ClientConfig,
}

impl X11FullDesktopClient {
    pub fn connect(config: ClientConfig) -> Result<Self> {
        let (conn, screen_num) = RustConnection::connect(None)
            .context("failed to connect to X11 display (is DISPLAY set?)")?;
        let root = conn.setup().roots[screen_num].root;
        let atoms = Atoms::intern(&conn)?;
        let keymap = KeysymMap::from_x11(&conn)?;
        let virtual_cursor = VirtualCursor::start_if_enabled();

        Ok(Self {
            conn,
            screen_num,
            root,
            atoms,
            keymap,
            keyboard: KeyboardState::new(),
            clipboard: ClipboardState::new(),
            bg_sessions: HashMap::new(),
            virtual_cursor,
            active_drag: false,
            config,
        })
    }

    fn ensure_bg_session(&mut self, window: u32) -> Result<&mut BackgroundSession> {
        if !self.bg_sessions.contains_key(&window) {
            let session = BackgroundSession::open(&self.conn, window)?;
            self.bg_sessions.insert(window, session);
        }
        Ok(self.bg_sessions.get_mut(&window).unwrap())
    }

    fn get_property_u32_list(&self, window: u32, prop: Atom) -> Result<Vec<u32>> {
        let reply = self
            .conn
            .get_property(false, window, prop, AtomEnum::ANY, 0, 1024)?
            .reply()?;
        if reply.format != 32 || reply.value.len() % 4 != 0 {
            return Ok(Vec::new());
        }
        Ok(reply
            .value
            .chunks_exact(4)
            .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }

    fn get_property_string(&self, window: u32, prop: Atom) -> Result<Option<String>> {
        let reply = self
            .conn
            .get_property(false, window, prop, AtomEnum::ANY, 0, 1024)?
            .reply()?;
        if reply.value.is_empty() {
            return Ok(None);
        }
        let s = String::from_utf8_lossy(&reply.value)
            .trim_end_matches('\0')
            .to_string();
        if s.is_empty() { Ok(None) } else { Ok(Some(s)) }
    }

    fn get_wm_class(&self, window: u32) -> Result<String> {
        let reply = self
            .conn
            .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?
            .reply()?;
        if reply.value.is_empty() {
            return Ok(String::new());
        }
        let parts: Vec<String> = reply
            .value
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        // WM_CLASS contains [instance, class]; prefer class name, fallback to instance
        Ok(parts
            .get(1)
            .or_else(|| parts.first())
            .cloned()
            .unwrap_or_default())
    }

    fn get_window_pid(&self, window: u32) -> Option<u32> {
        self.get_property_u32_list(window, self.atoms.net_wm_pid)
            .ok()?
            .into_iter()
            .next()
    }

    fn is_virtual_cursor_window(&self, window: u32) -> bool {
        self.get_property_u32_list(window, self.atoms.virtual_cursor)
            .ok()
            .and_then(|v| v.first().copied())
            .is_some_and(|v| v != 0)
    }

    fn active_window_id(&self) -> Option<u32> {
        self.get_property_u32_list(self.root, self.atoms.net_active_window)
            .ok()?
            .into_iter()
            .next()
            .filter(|&w| w != 0)
    }

    fn describe_window(&self, wid: u32, active_id: Option<u32>) -> Result<Option<Window>> {
        if wid == 0 || wid == self.root || self.is_virtual_cursor_window(wid) {
            return Ok(None);
        }

        let Ok(attrs) = self.conn.get_window_attributes(wid)?.reply() else {
            return Ok(None);
        };
        if attrs.map_state != MapState::VIEWABLE {
            return Ok(None);
        }

        let states = self
            .get_property_u32_list(wid, self.atoms.net_wm_state)
            .unwrap_or_default();
        if states.contains(&self.atoms.net_wm_state_hidden) {
            return Ok(None);
        }
        let modal = states.contains(&self.atoms.net_wm_state_modal);

        let types = self
            .get_property_u32_list(wid, self.atoms.net_wm_window_type)
            .unwrap_or_default();
        if types.contains(&self.atoms.net_wm_window_type_dock)
            || types.contains(&self.atoms.net_wm_window_type_desktop)
            || types.contains(&self.atoms.net_wm_window_type_notification)
        {
            return Ok(None);
        }

        let window_type = if types.contains(&self.atoms.net_wm_window_type_dialog) {
            Some("dialog".to_string())
        } else if types.contains(&self.atoms.net_wm_window_type_popup_menu) {
            Some("popup_menu".to_string())
        } else if types.contains(&self.atoms.net_wm_window_type_dropdown_menu) {
            Some("dropdown_menu".to_string())
        } else if types.contains(&self.atoms.net_wm_window_type_menu) {
            Some("menu".to_string())
        } else if types.contains(&self.atoms.net_wm_window_type_tooltip) {
            Some("tooltip".to_string())
        } else {
            None
        };

        let Ok(geom) = self.conn.get_geometry(wid)?.reply() else {
            return Ok(None);
        };
        if geom.width == 0 || geom.height == 0 {
            return Ok(None);
        }
        let trans = self.conn.translate_coordinates(wid, self.root, 0, 0)?.reply()?;

        let title = self
            .get_property_string(wid, self.atoms.net_wm_name)
            .ok()
            .flatten()
            .or_else(|| {
                self.get_property_string(wid, AtomEnum::WM_NAME.into())
                    .ok()
                    .flatten()
            });
        let app = self.get_wm_class(wid).unwrap_or_default();

        Ok(Some(Window {
            id: wid,
            app,
            title,
            x: trans.dst_x,
            y: trans.dst_y,
            width: geom.width,
            height: geom.height,
            focused: active_id == Some(wid),
            window_type,
            modal,
        }))
    }

    fn query_pointer_root(&self) -> Result<Point> {
        let reply = self.conn.query_pointer(self.root)?.reply()?;
        Ok(Point {
            x: reply.root_x,
            y: reply.root_y,
        })
    }

    fn window_origin(&self, window: u32) -> Result<(i16, i16)> {
        let trans = self
            .conn
            .translate_coordinates(window, self.root, 0, 0)?
            .reply()?;
        Ok((trans.dst_x, trans.dst_y))
    }

    fn raw_move_foreground(&self, pt: Point) -> Result<()> {
        self.conn.xtest_fake_input(
            MOTION_NOTIFY_EVENT,
            0,
            x11rb::CURRENT_TIME,
            self.root,
            pt.x,
            pt.y,
            0,
        )?;
        self.conn.flush()?;
        Ok(())
    }

    fn raw_button_foreground(&self, button: u8, pressed: bool) -> Result<()> {
        let ev_type = if pressed {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        self.conn
            .xtest_fake_input(ev_type, button, x11rb::CURRENT_TIME, self.root, 0, 0, 0)?;
        self.conn.flush()?;
        Ok(())
    }

    fn raw_key_foreground(&self, keycode: u8, pressed: bool) -> Result<()> {
        let ev_type = if pressed {
            KEY_PRESS_EVENT
        } else {
            KEY_RELEASE_EVENT
        };
        self.conn
            .xtest_fake_input(ev_type, keycode, x11rb::CURRENT_TIME, self.root, 0, 0, 0)?;
        self.conn.flush()?;
        Ok(())
    }

    fn raw_move_background(&mut self, window: u32, pt: Point) -> Result<()> {
        let (ox, oy) = self.window_origin(window)?;
        let session = self.ensure_bg_session(window)?;
        session.cursor_x = pt.x;
        session.cursor_y = pt.y;
        let state = KeyButMask::from(session.mod_mask);
        let root_x = ox.saturating_add(pt.x);
        let root_y = oy.saturating_add(pt.y);

        let ev = MotionNotifyEvent {
            response_type: MOTION_NOTIFY_EVENT,
            detail: Motion::NORMAL,
            sequence: 0,
            time: x11rb::CURRENT_TIME,
            root: self.root,
            event: window,
            child: x11rb::NONE,
            root_x,
            root_y,
            event_x: pt.x,
            event_y: pt.y,
            state,
            same_screen: true,
        };
        self.conn
            .send_event(true, window, EventMask::POINTER_MOTION, ev)?;
        self.conn.flush()?;

        if let Some(ref vc) = self.virtual_cursor {
            vc.move_to(root_x, root_y);
        }
        Ok(())
    }

    fn raw_button_background(&mut self, window: u32, button: u8, pressed: bool) -> Result<()> {
        let (ox, oy) = self.window_origin(window)?;
        let (cx, cy, mod_mask) = {
            let session = self.ensure_bg_session(window)?;
            (session.cursor_x, session.cursor_y, session.mod_mask)
        };
        let root_x = ox.saturating_add(cx);
        let root_y = oy.saturating_add(cy);
        let state = KeyButMask::from(mod_mask);

        if pressed {
            let ev = ButtonPressEvent {
                response_type: BUTTON_PRESS_EVENT,
                detail: button,
                sequence: 0,
                time: x11rb::CURRENT_TIME,
                root: self.root,
                event: window,
                child: x11rb::NONE,
                root_x,
                root_y,
                event_x: cx,
                event_y: cy,
                state,
                same_screen: true,
            };
            self.conn
                .send_event(true, window, EventMask::BUTTON_PRESS, ev)?;
            if let Some(ref vc) = self.virtual_cursor {
                vc.click_pulse();
            }
        } else {
            let ev = ButtonReleaseEvent {
                response_type: BUTTON_RELEASE_EVENT,
                detail: button,
                sequence: 0,
                time: x11rb::CURRENT_TIME,
                root: self.root,
                event: window,
                child: x11rb::NONE,
                root_x,
                root_y,
                event_x: cx,
                event_y: cy,
                state,
                same_screen: true,
            };
            self.conn
                .send_event(true, window, EventMask::BUTTON_RELEASE, ev)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn raw_key_background(&mut self, window: u32, keycode: u8, pressed: bool) -> Result<()> {
        let (ox, oy) = self.window_origin(window)?;
        let (cx, cy, mod_mask) = {
            let session = self.ensure_bg_session(window)?;
            (session.cursor_x, session.cursor_y, session.mod_mask)
        };
        let root_x = ox.saturating_add(cx);
        let root_y = oy.saturating_add(cy);
        let state = KeyButMask::from(mod_mask);

        if pressed {
            let ev = KeyPressEvent {
                response_type: KEY_PRESS_EVENT,
                detail: keycode,
                sequence: 0,
                time: x11rb::CURRENT_TIME,
                root: self.root,
                event: window,
                child: x11rb::NONE,
                root_x,
                root_y,
                event_x: cx,
                event_y: cy,
                state,
                same_screen: true,
            };
            self.conn
                .send_event(true, window, EventMask::KEY_PRESS, ev)?;
        } else {
            let ev = KeyReleaseEvent {
                response_type: KEY_RELEASE_EVENT,
                detail: keycode,
                sequence: 0,
                time: x11rb::CURRENT_TIME,
                root: self.root,
                event: window,
                child: x11rb::NONE,
                root_x,
                root_y,
                event_x: cx,
                event_y: cy,
                state,
                same_screen: true,
            };
            self.conn
                .send_event(true, window, EventMask::KEY_RELEASE, ev)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn smooth_move(&mut self, window: Option<u32>, end: Point) -> Result<()> {
        let start = if let Some(wid) = window {
            let session = self.ensure_bg_session(wid)?;
            Point {
                x: session.cursor_x,
                y: session.cursor_y,
            }
        } else {
            self.query_pointer_root()?
        };

        let pts = path_points(start, end);
        for (idx, pt) in pts.iter().enumerate() {
            if let Some(wid) = window {
                self.raw_move_background(wid, *pt)?;
            } else {
                self.raw_move_foreground(*pt)?;
            }
            if idx + 1 < pts.len() {
                std::thread::sleep(STEP_INTERVAL);
            }
        }
        Ok(())
    }

    fn resolve_chord_keycodes(&self, chord: &str) -> Result<Vec<(u8, u16)>> {
        let keysyms = parse_key_chord(chord)?;
        let mut codes = Vec::with_capacity(keysyms.len());
        for sym in keysyms {
            let resolved = self
                .keymap
                .resolve_chord(sym)
                .ok_or_else(|| anyhow!("no keycode mapped for keysym 0x{sym:x} in chord={chord}"))?;
            if resolved.needs_shift
                && let Some(shift_kc) = self.keymap.shift_keycode()
            {
                codes.push((shift_kc, 1 << 0));
            }
            codes.push((resolved.keycode, keysym_to_x11_mod_mask(sym)));
        }
        Ok(codes)
    }

    fn with_held_chord<F>(&mut self, chord: Option<&str>, window: Option<u32>, f: F) -> Result<()>
    where
        F: FnOnce(&mut Self) -> Result<()>,
    {
        let Some(chord_str) = chord else {
            return f(self);
        };
        let codes = self.resolve_chord_keycodes(chord_str)?;
        let mut pressed = Vec::with_capacity(codes.len());
        for &(kc, mod_bit) in &codes {
            if let Some(wid) = window {
                if mod_bit != 0 {
                    self.ensure_bg_session(wid)?.mod_mask |= mod_bit;
                }
                if self.keyboard.press(Some(wid), kc)? {
                    self.raw_key_background(wid, kc, true)?;
                }
            } else if self.keyboard.press(None, kc)? {
                self.raw_key_foreground(kc, true)?;
            }
            pressed.push((kc, mod_bit));
        }

        let res = f(self);

        for &(kc, mod_bit) in pressed.iter().rev() {
            if let Some(wid) = window {
                if self.keyboard.release(Some(wid), kc) {
                    let _ = self.raw_key_background(wid, kc, false);
                }
                if let Some(s) = self.bg_sessions.get_mut(&wid) {
                    s.mod_mask &= !mod_bit;
                }
            } else if self.keyboard.release(None, kc) {
                let _ = self.raw_key_foreground(kc, false);
            }
        }

        res
    }

    fn resolve_element_point(&self, element_id: &str, window: Option<u32>) -> Result<Point> {
        let mut atspi = AtSpiClient::connect(self.config.timeout)?;
        let bounds = atspi.get_element_bounds(element_id)?;
        let (sx, sy) = bounds.center();
        if let Some(wid) = window {
            let (ox, oy) = self.window_origin(wid)?;
            Ok(Point {
                x: sx.saturating_sub(ox),
                y: sy.saturating_sub(oy),
            })
        } else {
            Ok(Point { x: sx, y: sy })
        }
    }

    fn find_focused_modal(&self, parent: &Window, all_windows: &[Window]) -> Option<Window> {
        // Check for a focused modal or transient dialog belonging to the same app
        all_windows
            .iter()
            .find(|w| {
                w.id != parent.id
                    && w.focused
                    && (w.modal || w.window_type.as_deref() == Some("dialog"))
                    && w.app == parent.app
            })
            .cloned()
    }

    fn try_verified_paste(&mut self, text: &str, window: Option<u32>) -> Result<()> {
        let lock_win =
            acquire_clipboard_lock_window(&self.conn, self.screen_num, self.config.timeout)?;
        let saved = SelectionReader::new(&self.conn, self.screen_num)
            .and_then(|reader| reader.read_all(Duration::from_secs(2)))
            .unwrap_or_default();

        let paste_snap = ClipboardSnapshot::from_utf8_text(text);
        let paste_res = self.clipboard.spawn_owner(&paste_snap).and_then(|()| {
            std::thread::sleep(Duration::from_millis(40));
            // Send Ctrl+V
            let res = self.press_key(PressKeyInput {
                key: "ctrl+v".to_string(),
                duration: None,
                window: window.map(|id| sky_protocol::Target { id }),
            });
            std::thread::sleep(Duration::from_millis(60));
            res
        });

        // Restore previous clipboard content
        if !saved.formats.is_empty() {
            let _ = self.clipboard.spawn_owner(&saved);
        } else {
            self.clipboard.stop_owner();
        }
        release_clipboard_lock_window(&self.conn, lock_win);

        paste_res
    }
}

impl DesktopClient for X11FullDesktopClient {
    fn list_windows(&mut self) -> Result<Vec<Window>> {
        let active_id = self.active_window_id();
        let mut ids = self
            .get_property_u32_list(self.root, self.atoms.net_client_list_stacking)
            .unwrap_or_default();
        if ids.is_empty() {
            ids = self
                .get_property_u32_list(self.root, self.atoms.net_client_list)
                .unwrap_or_default();
        }
        if ids.is_empty() {
            let tree = self.conn.query_tree(self.root)?.reply()?;
            ids = tree.children;
        }

        let mut windows = Vec::new();
        for wid in ids {
            if let Ok(Some(w)) = self.describe_window(wid, active_id) {
                windows.push(w);
            }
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
        let wid = input.window.id;
        // Verify window exists
        let _ = self
            .conn
            .get_geometry(wid)?
            .reply()
            .with_context(|| format!("window {wid} not found"))?;

        // Send EWMH _NET_ACTIVE_WINDOW ClientMessage to root
        let msg = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: wid,
            type_: self.atoms.net_active_window,
            data: ClientMessageData::from([2u32, x11rb::CURRENT_TIME, 0, 0, 0]),
        };
        self.conn.send_event(
            false,
            self.root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            msg,
        )?;
        let _ = self
            .conn
            .configure_window(wid, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        let _ = self
            .conn
            .set_input_focus(InputFocus::POINTER_ROOT, wid, x11rb::CURRENT_TIME);
        self.conn.flush()?;
        Ok(())
    }

    fn get_screenshot(&mut self, input: GetScreenshotInput) -> Result<ScreenshotRef> {
        let target_wid = input.window.map(|t| t.id);
        let override_pos = target_wid.and_then(|wid| {
            self.bg_sessions.get(&wid).and_then(|s| {
                self.window_origin(wid)
                    .ok()
                    .map(|(ox, oy)| (i32::from(ox) + i32::from(s.cursor_x), i32::from(oy) + i32::from(s.cursor_y)))
            })
        });
        capture_x11_screenshot(
            &self.conn,
            self.screen_num,
            target_wid,
            self.config.mouse_size_px,
            override_pos,
        )
    }

    fn get_window_state(&mut self, input: GetWindowStateInput) -> Result<WindowStateRaw> {
        let all_windows = self.list_windows()?;
        let base_window = if let Some(target) = input.window {
            all_windows
                .iter()
                .find(|w| w.id == target.id)
                .cloned()
                .or_else(|| {
                    let active = self.active_window_id();
                    self.describe_window(target.id, active).ok().flatten()
                })
                .ok_or_else(|| anyhow!("window {} not found", target.id))?
        } else {
            all_windows
                .iter()
                .find(|w| w.focused)
                .or_else(|| all_windows.last())
                .cloned()
                .ok_or_else(|| anyhow!("no active window found"))?
        };

        let focused_modal = self.find_focused_modal(&base_window, &all_windows);
        let effective_window = if input.follow_focused_modal.unwrap_or(false) {
            focused_modal.clone().unwrap_or_else(|| base_window.clone())
        } else {
            base_window.clone()
        };

        let pid = self.get_window_pid(effective_window.id);
        let (ax_tree, ax_tree_source) = snapshot_window_tree(
            &effective_window,
            pid,
            input.query.as_deref(),
            self.config.timeout,
        );

        let mut screenshots = Vec::new();
        if input.include_screenshot.unwrap_or(false) {
            let shot = self.get_screenshot(GetScreenshotInput {
                window: Some(effective_window.target()),
            })?;
            screenshots.push(shot);
        }

        Ok(WindowStateRaw {
            window: effective_window,
            focused_modal,
            ax_tree,
            ax_tree_source,
            screenshots,
        })
    }

    fn perform_secondary_action(
        &mut self,
        input: PerformSecondaryActionInput,
    ) -> Result<serde_json::Value> {
        let before_ids: HashSet<u32> = self
            .list_windows()
            .unwrap_or_default()
            .into_iter()
            .map(|w| w.id)
            .collect();

        let mut atspi = AtSpiClient::connect(self.config.timeout)?;
        let performed = atspi.perform_action(&input.element_id, &input.action)?;

        // Brief settle to detect if performing the secondary action opened a modal/dialog
        std::thread::sleep(Duration::from_millis(80));
        let after_windows = self.list_windows().unwrap_or_default();
        let dialog = after_windows.into_iter().find(|w| {
            !before_ids.contains(&w.id)
                && (w.modal || w.window_type.as_deref() == Some("dialog") || w.focused)
        });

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
        let click_count = input.click_count.unwrap_or(1);
        if click_count == 0 {
            bail!("click_count must be at least 1");
        }

        let button = input.mouse_button.unwrap_or(MouseButton::Left).x11_button();
        let hold_ms = input.duration.unwrap_or(CLICK_HOLD_MS);
        let window = input.window.map(|t| t.id);

        let target_pt = if let Some(ref elem_id) = input.element_id {
            Some(self.resolve_element_point(elem_id, window)?)
        } else if let (Some(x), Some(y)) = (input.x, input.y) {
            Some(Point { x, y })
        } else {
            None
        };

        let key = input.key.clone();
        self.with_held_chord(key.as_deref(), window, |this| {
            if let Some(pt) = target_pt {
                this.smooth_move(window, pt)?;
            }
            for i in 0..click_count {
                if let Some(wid) = window {
                    this.raw_button_background(wid, button, true)?;
                    std::thread::sleep(Duration::from_millis(hold_ms));
                    this.raw_button_background(wid, button, false)?;
                } else {
                    this.raw_button_foreground(button, true)?;
                    std::thread::sleep(Duration::from_millis(hold_ms));
                    this.raw_button_foreground(button, false)?;
                }
                if i + 1 < click_count {
                    std::thread::sleep(Duration::from_millis(MULTI_CLICK_DELAY_MS));
                }
            }
            Ok(())
        })
    }

    fn move_cursor(&mut self, input: MoveInput) -> Result<()> {
        let window = input.window.map(|t| t.id);
        let key = input.key.clone();
        let pt = Point {
            x: input.x,
            y: input.y,
        };
        self.with_held_chord(key.as_deref(), window, |this| this.smooth_move(window, pt))
    }

    fn move_relative(&mut self, input: MoveRelativeInput) -> Result<()> {
        let window = input.window.map(|t| t.id);
        let current = if let Some(wid) = window {
            let s = self.ensure_bg_session(wid)?;
            Point {
                x: s.cursor_x,
                y: s.cursor_y,
            }
        } else {
            self.query_pointer_root()?
        };
        let end = Point {
            x: current.x.saturating_add(input.dx),
            y: current.y.saturating_add(input.dy),
        };
        let key = input.key.clone();
        self.with_held_chord(key.as_deref(), window, |this| this.smooth_move(window, end))
    }

    fn drag(&mut self, input: DragInput) -> Result<()> {
        if input.path.len() < 2 {
            bail!("drag requires a path with at least 2 points");
        }
        let window = input.window.map(|t| t.id);
        let key = input.key.clone();
        let path = input.path;

        self.with_held_chord(key.as_deref(), window, |this| {
            this.smooth_move(window, path[0])?;
            let btn = MouseButton::Left.x11_button();
            if let Some(wid) = window {
                this.raw_button_background(wid, btn, true)?;
            } else {
                this.raw_button_foreground(btn, true)?;
            }
            std::thread::sleep(Duration::from_millis(CLICK_HOLD_MS));

            let mut move_res = Ok(());
            for &pt in &path[1..] {
                if let Err(e) = this.smooth_move(window, pt) {
                    move_res = Err(e);
                    break;
                }
            }

            let rel_res = if let Some(wid) = window {
                this.raw_button_background(wid, btn, false)
            } else {
                this.raw_button_foreground(btn, false)
            };
            move_res.and(rel_res)
        })
    }

    fn drag_handle(&mut self, input: DragHandleInput) -> Result<()> {
        let btn = MouseButton::Left.x11_button();
        match input {
            DragHandleInput::Start { x, y } => {
                if self.active_drag {
                    bail!("drag_handle already active");
                }
                let pt = Point { x, y };
                self.smooth_move(None, pt)?;
                self.raw_button_foreground(btn, true)?;
                self.active_drag = true;
                Ok(())
            }
            DragHandleInput::MoveTo { x, y } => {
                if !self.active_drag {
                    bail!("drag_handle is not active; call start first");
                }
                let pt = Point { x, y };
                self.smooth_move(None, pt)?;
                Ok(())
            }
            DragHandleInput::End => {
                if !self.active_drag {
                    bail!("drag_handle is not active");
                }
                self.active_drag = false;
                self.raw_button_foreground(btn, false)?;
                Ok(())
            }
        }
    }

    fn scroll(&mut self, input: ScrollInput) -> Result<()> {
        if input.element_id.is_some() && (input.x.is_some() || input.y.is_some()) {
            bail!("scroll cannot specify both element_id and x/y coordinates");
        }
        if input.x.is_some() != input.y.is_some() {
            bail!("scroll requires both x and y when specifying coordinates");
        }

        let window = input.window.map(|t| t.id);
        let target_pt = if let Some(ref elem_id) = input.element_id {
            Some(self.resolve_element_point(elem_id, window)?)
        } else if let (Some(x), Some(y)) = (input.x, input.y) {
            Some(Point { x, y })
        } else {
            None
        };

        let ticks = scroll_ticks(input.pixels);
        let button = input.direction.x11_button();
        let key = input.key.clone();

        self.with_held_chord(key.as_deref(), window, |this| {
            if let Some(pt) = target_pt {
                this.smooth_move(window, pt)?;
            }
            for i in 0..ticks {
                if let Some(wid) = window {
                    this.raw_button_background(wid, button, true)?;
                    this.raw_button_background(wid, button, false)?;
                } else {
                    this.raw_button_foreground(button, true)?;
                    this.raw_button_foreground(button, false)?;
                }
                if i + 1 < ticks {
                    std::thread::sleep(Duration::from_millis(SCROLL_DELAY_MS));
                }
            }
            Ok(())
        })
    }

    fn press_key(&mut self, input: PressKeyInput) -> Result<()> {
        let window = input.window.map(|t| t.id);
        let codes = self.resolve_chord_keycodes(&input.key)?;
        let hold_ms = input.duration.unwrap_or(CLICK_HOLD_MS);

        for &(kc, mod_bit) in &codes {
            if let Some(wid) = window {
                if mod_bit != 0 {
                    self.ensure_bg_session(wid)?.mod_mask |= mod_bit;
                }
                self.raw_key_background(wid, kc, true)?;
            } else {
                self.raw_key_foreground(kc, true)?;
            }
        }

        std::thread::sleep(Duration::from_millis(hold_ms));

        for &(kc, mod_bit) in codes.iter().rev() {
            if let Some(wid) = window {
                self.raw_key_background(wid, kc, false)?;
                if let Some(s) = self.bg_sessions.get_mut(&wid) {
                    s.mod_mask &= !mod_bit;
                }
            } else {
                self.raw_key_foreground(kc, false)?;
            }
        }
        Ok(())
    }

    fn key_down(&mut self, input: KeyDownInput) -> Result<()> {
        let window = input.window.map(|t| t.id);
        let codes = self.resolve_chord_keycodes(&input.key)?;
        for &(kc, mod_bit) in &codes {
            if let Some(wid) = window {
                if mod_bit != 0 {
                    self.ensure_bg_session(wid)?.mod_mask |= mod_bit;
                }
                if self.keyboard.press(Some(wid), kc)? {
                    self.raw_key_background(wid, kc, true)?;
                }
            } else if self.keyboard.press(None, kc)? {
                self.raw_key_foreground(kc, true)?;
            }
        }
        Ok(())
    }

    fn key_up(&mut self, input: KeyUpInput) -> Result<()> {
        let window = input.window.map(|t| t.id);
        let codes = self.resolve_chord_keycodes(&input.key)?;
        for &(kc, mod_bit) in codes.iter().rev() {
            if let Some(wid) = window {
                if self.keyboard.release(Some(wid), kc) {
                    self.raw_key_background(wid, kc, false)?;
                }
                if let Some(s) = self.bg_sessions.get_mut(&wid) {
                    s.mod_mask &= !mod_bit;
                }
            } else if self.keyboard.release(None, kc) {
                self.raw_key_foreground(kc, false)?;
            }
        }
        Ok(())
    }

    fn type_characters(&mut self, input: TypeCharactersInput) -> Result<usize> {
        let window = input.window.map(|t| t.id);
        let shift_kc = self.keymap.shift_keycode();
        let chars: Vec<char> = input.text.chars().collect();

        for (idx, ch) in chars.iter().enumerate() {
            let keysym = char_to_keysym(*ch)
                .ok_or_else(|| anyhow!("unsupported character in type_characters: {ch:?}"))?;
            if let Some(resolved) = self.keymap.resolve_literal(keysym) {
                if resolved.needs_shift
                    && let Some(skc) = shift_kc
                {
                    if let Some(wid) = window {
                        self.ensure_bg_session(wid)?.mod_mask |= 1 << 0;
                        self.raw_key_background(wid, skc, true)?;
                    } else {
                        self.raw_key_foreground(skc, true)?;
                    }
                }

                if let Some(wid) = window {
                    self.raw_key_background(wid, resolved.keycode, true)?;
                    std::thread::sleep(Duration::from_millis(CLICK_HOLD_MS));
                    self.raw_key_background(wid, resolved.keycode, false)?;
                } else {
                    self.raw_key_foreground(resolved.keycode, true)?;
                    std::thread::sleep(Duration::from_millis(CLICK_HOLD_MS));
                    self.raw_key_foreground(resolved.keycode, false)?;
                }

                if resolved.needs_shift
                    && let Some(skc) = shift_kc
                {
                    if let Some(wid) = window {
                        self.raw_key_background(wid, skc, false)?;
                        if let Some(s) = self.bg_sessions.get_mut(&wid) {
                            s.mod_mask &= !(1 << 0);
                        }
                    } else {
                        self.raw_key_foreground(skc, false)?;
                    }
                }
            } else {
                // Non-keymap Unicode character: paste single character safely
                let single = ch.to_string();
                self.try_verified_paste(&single, window)?;
            }

            if idx + 1 < chars.len() {
                std::thread::sleep(Duration::from_millis(CHAR_DELAY_MS));
            }
        }
        Ok(chars.len())
    }

    fn type_text(&mut self, input: TypeTextInput) -> Result<()> {
        let window = input.window.map(|t| t.id);

        if let Some(ref elem_id) = input.element_id {
            // 1. Try direct AT-SPI2 EditableText insertion first
            if let Ok(mut atspi) = AtSpiClient::connect(self.config.timeout) {
                let _ = atspi.grab_focus(elem_id);
                if let Ok(true) = atspi.set_or_insert_editable_text(elem_id, &input.text) {
                    return Ok(());
                }
            }
            // 2. Focus element via click before typing/pasting
            self.click(ClickInput {
                element_id: Some(elem_id.clone()),
                window: input.window,
                ..Default::default()
            })?;
            std::thread::sleep(Duration::from_millis(30));
        }

        // For multi-char or non-ASCII text, attempt verified clipboard paste (if Ctrl is mapped)
        let is_ascii_simple = input
            .text
            .chars()
            .all(|c| (' '..='~').contains(&c) || c == '\n' || c == '\t');

        if (!is_ascii_simple || input.text.len() > 32)
            && self.keymap.resolve_chord(XK_CONTROL_L).is_some()
        {
            if let Some(ref elem_id) = input.element_id
                && let Ok(mut atspi) = AtSpiClient::connect(self.config.timeout)
            {
                let before = atspi.read_element_text(elem_id).ok();
                if self.try_verified_paste(&input.text, window).is_ok() {
                    let after = atspi.read_element_text(elem_id).ok();
                    if before != after || after.as_deref().is_some_and(|a| a.contains(&input.text))
                    {
                        return Ok(());
                    }
                }
            } else if self.try_verified_paste(&input.text, window).is_ok() {
                return Ok(());
            }
        }

        // Fallback: literal character typing
        self.type_characters(TypeCharactersInput {
            text: input.text,
            window: input.window,
        })
        .map(|_| ())
    }

    fn clipboard_read(&mut self, _input: ClipboardReadInput) -> Result<ClipboardHandle> {
        let _lock = X11ClipboardLock::acquire(&self.conn, self.screen_num, self.config.timeout)?;
        let reader = SelectionReader::new(&self.conn, self.screen_num)?;
        let snapshot = reader.read_all(self.config.timeout)?;
        self.clipboard.insert(snapshot)
    }

    fn clipboard_write(&mut self, input: ClipboardWriteInput) -> Result<()> {
        let _lock = X11ClipboardLock::acquire(&self.conn, self.screen_num, self.config.timeout)?;
        let snapshot = self.clipboard.get(&input.handle)?.clone();
        self.clipboard.spawn_owner(&snapshot)?;
        Ok(())
    }

    fn clipboard_release(&mut self, input: ClipboardReleaseInput) -> Result<()> {
        self.clipboard.release(&input.handle)
    }
}

impl Drop for X11FullDesktopClient {
    fn drop(&mut self) {
        // 1. Release all held keys in reverse monotonic order
        let held = self.keyboard.drain_reverse_order();
        for (win, kc) in held {
            if let Some(wid) = win {
                let _ = self.raw_key_background(wid, kc, false);
            } else {
                let _ = self.raw_key_foreground(kc, false);
            }
        }

        // 2. End any active drag handle
        if self.active_drag {
            self.active_drag = false;
            let _ = self.raw_button_foreground(MouseButton::Left.x11_button(), false);
        }

        // 3. Unredirect all XComposite background sessions
        let mut sessions = std::mem::take(&mut self.bg_sessions);
        for (_, mut session) in sessions.drain() {
            session.buffer.release(&self.conn);
        }

        // 4. Shut down virtual cursor overlay and clipboard owner subprocess
        self.virtual_cursor.take();
        self.clipboard.stop_owner();
        let _ = self.conn.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_ticks_matches_rounding_formula() {
        assert_eq!(scroll_ticks(None), 1);
        assert_eq!(scroll_ticks(Some(0)), 1);
        assert_eq!(scroll_ticks(Some(50)), 1);
        assert_eq!(scroll_ticks(Some(149)), 1);
        assert_eq!(scroll_ticks(Some(150)), 2);
        assert_eq!(scroll_ticks(Some(350)), 4);
    }

    #[test]
    fn connection_error_detection() {
        let io_err: anyhow::Error =
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "broken").into();
        assert!(is_x11_connection_error(&io_err));

        let val_err = anyhow!("unsupported key=foo");
        assert!(!is_x11_connection_error(&val_err));
    }
}
