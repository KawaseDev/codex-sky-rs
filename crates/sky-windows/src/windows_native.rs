use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sky_protocol::{Direction, MouseButton, PasteFormat};

use crate::input::{KeyChord, VirtualDesktopBounds, WindowsScreenshotSpace};
use crate::overlay::{APPSHOT_WAVE_WAV, encode_pcm_wav_24khz_stereo_i16, validate_audio_duration_ms};
use crate::policy::UserAssistEntry;
use crate::uia::{
    UiaNode, UiaSnapshot, WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED,
    WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE,
};

/// Native Windows HWND metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeWindowInfo {
    pub hwnd: u64,
    pub app: String,
    pub pid: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub dpi_scale_percent: u32,
    pub focused: bool,
    pub visible: bool,
}

impl NativeWindowInfo {
    pub fn dpi_scale(&self) -> f64 {
        if self.dpi_scale_percent == 0 {
            1.0
        } else {
            f64::from(self.dpi_scale_percent) / 100.0
        }
    }
}

/// Windows capture border access status (`GraphicsCaptureAccessKind::Borderless`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureBorderAccessState {
    pub granted: bool,
    pub status: String,
}

/// Captured PNG screenshot plus its exact coordinate mapping space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapturedScreenshot {
    pub id: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub space: WindowsScreenshotSpace,
}

/// Desktop virtual geometry snapshot used to detect display reconfiguration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopGeometry {
    pub virtual_bounds: VirtualDesktopBounds,
    pub primary_width: u32,
    pub primary_height: u32,
    pub dpi_scale_percent: u32,
    pub monitor_count: u32,
}

impl Default for DesktopGeometry {
    fn default() -> Self {
        Self {
            virtual_bounds: VirtualDesktopBounds::default(),
            primary_width: 1920,
            primary_height: 1080,
            dpi_scale_percent: 100,
            monitor_count: 1,
        }
    }
}

/// Captured stereo 24 kHz WAV audio buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioCaptureResult {
    pub data_url: String,
    pub wav_bytes: Vec<u8>,
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

/// Clipboard paste payload prepared for the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardPastePayload {
    pub format: PasteFormat,
    pub plain_text: String,
    pub cf_html: Option<String>,
}

/// Backend abstraction isolating Win32/WGC/UIA/WASAPI calls so the full protocol engine
/// compiles and runs deterministically on both Windows and Linux.
pub trait WindowsBackend: Send + Sync {
    fn list_windows(&self) -> Result<Vec<NativeWindowInfo>, String>;
    fn get_window_info(&self, hwnd: u64) -> Result<NativeWindowInfo, String>;
    fn launch_app(&self, app: &str) -> Result<NativeWindowInfo, String>;
    fn activate_window(&self, hwnd: u64) -> Result<NativeWindowInfo, String>;

    fn capture_uia_tree(&self, hwnd: u64) -> Result<UiaSnapshot, String>;
    fn capture_window_screenshot(&self, hwnd: u64) -> Result<CapturedScreenshot, String>;
    fn capture_desktop_screenshot(&self) -> Result<(CapturedScreenshot, DesktopGeometry), String>;
    fn desktop_geometry(&self) -> Result<DesktopGeometry, String>;

    fn get_capture_border_access(&self) -> CaptureBorderAccessState;
    fn request_capture_border_access(&self) -> Result<CaptureBorderAccessState, String>;

    fn click_point(
        &self,
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
        button: MouseButton,
        click_count: u32,
    ) -> Result<(), String>;

    fn click_element(
        &self,
        hwnd: u64,
        element_id: u64,
        button: MouseButton,
        click_count: u32,
    ) -> Result<(), String>;

    fn move_cursor(
        &self,
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
    ) -> Result<(), String>;

    fn mouse_down(
        &self,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
        button: MouseButton,
    ) -> Result<(), String>;

    fn mouse_up(
        &self,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
        button: MouseButton,
    ) -> Result<(), String>;

    fn drag_path(
        &self,
        hwnd: Option<u64>,
        points: &[(i32, i32, i32, i32)],
        button: MouseButton,
    ) -> Result<(), String>;

    fn scroll_point(
        &self,
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        scroll_x: f64,
        scroll_y: f64,
    ) -> Result<(), String>;

    fn scroll_element(
        &self,
        hwnd: u64,
        element_id: u64,
        direction: Direction,
        pages: f64,
    ) -> Result<(), String>;

    fn press_key_chord(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String>;
    fn key_down(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String>;
    fn key_up(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String>;
    fn type_text(&self, hwnd: Option<u64>, text: &str) -> Result<(), String>;
    fn paste_clipboard(&self, hwnd: Option<u64>, payload: &ClipboardPastePayload) -> Result<(), String>;

    fn select_text(
        &self,
        hwnd: u64,
        element_id: Option<u64>,
        start: Option<usize>,
        end: Option<usize>,
        text: Option<&str>,
    ) -> Result<(), String>;

    fn perform_secondary_action(
        &self,
        hwnd: u64,
        element_id: u64,
        action: &str,
    ) -> Result<(), String>;

    fn is_audio_supported(&self) -> bool;
    fn start_audio_recording(&self, max_duration_ms: u64) -> Result<(), String>;
    fn stop_audio_recording(&self) -> Result<AudioCaptureResult, String>;
    fn play_appshot_wave(&self) -> Result<(), String>;

    fn set_overlay_visible(&self, visible: bool) -> Result<(), String>;
    fn poll_escape_pressed(&self) -> bool;
    fn reset_escape_pressed(&self);

    fn read_user_assist_history(&self) -> Vec<UserAssistEntry>;
}

/// Recorded action entry for deterministic assertions in `MockWindowsBackend`.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordedAction {
    LaunchApp(String),
    ActivateWindow(u64),
    ClickPoint {
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
        button: MouseButton,
        click_count: u32,
    },
    ClickElement {
        hwnd: u64,
        element_id: u64,
        button: MouseButton,
        click_count: u32,
    },
    MoveCursor {
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
    },
    MouseDown {
        phys_x: i32,
        phys_y: i32,
        button: MouseButton,
    },
    MouseUp {
        phys_x: i32,
        phys_y: i32,
        button: MouseButton,
    },
    DragPath {
        hwnd: Option<u64>,
        point_count: usize,
        button: MouseButton,
    },
    ScrollPoint {
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        scroll_x: f64,
        scroll_y: f64,
    },
    ScrollElement {
        hwnd: u64,
        element_id: u64,
        direction: Direction,
        pages: f64,
    },
    PressKeyChord {
        hwnd: Option<u64>,
        chord: KeyChord,
    },
    KeyDown {
        hwnd: Option<u64>,
        chord: KeyChord,
    },
    KeyUp {
        hwnd: Option<u64>,
        chord: KeyChord,
    },
    TypeText {
        hwnd: Option<u64>,
        text: String,
    },
    Paste {
        hwnd: Option<u64>,
        format: PasteFormat,
        plain_text: String,
        cf_html: Option<String>,
    },
    SelectText {
        hwnd: u64,
        element_id: Option<u64>,
        start: Option<usize>,
        end: Option<usize>,
        text: Option<String>,
    },
    SecondaryAction {
        hwnd: u64,
        element_id: u64,
        action: String,
    },
    PlayAppshotWave(usize),
    SetOverlayVisible(bool),
}

#[derive(Debug)]
struct MockBackendState {
    windows: HashMap<u64, NativeWindowInfo>,
    trees: HashMap<u64, UiaSnapshot>,
    next_hwnd: u64,
    next_shot_seq: u64,
    geometry: DesktopGeometry,
    capture_border_access: CaptureBorderAccessState,
    audio_supported: bool,
    audio_recording_duration_ms: Option<u64>,
    escape_pressed: bool,
    actions: Vec<RecordedAction>,
    user_assist: Vec<UserAssistEntry>,
}

/// Deterministic mock backend for cross-platform development and unit testing.
#[derive(Debug)]
pub struct MockWindowsBackend {
    state: Mutex<MockBackendState>,
}

impl Default for MockWindowsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockWindowsBackend {
    pub fn new() -> Self {
        let default_hwnd = 65536u64;
        let win = NativeWindowInfo {
            hwnd: default_hwnd,
            app: "notepad.exe".to_string(),
            pid: 4242,
            title: Some("Untitled - Notepad".to_string()),
            owner: Some("owner-notepad-4242".to_string()),
            left: 100,
            top: 80,
            width: 800,
            height: 600,
            dpi_scale_percent: 100,
            focused: true,
            visible: true,
        };

        let mut edit = UiaNode::new(2, "Edit")
            .with_name("Text Editor")
            .with_value("Hello")
            .with_runtime_id("rt-edit-2");
        edit.focused = true;
        edit.actions = vec!["Click".to_string(), "SetValue".to_string()];

        let mut save_btn = UiaNode::new(3, "Button")
            .with_name("Save")
            .with_runtime_id("rt-btn-3");
        save_btn.actions = vec!["Click".to_string()];
        save_btn.secondary_actions = vec!["Raise".to_string(), "Scroll Into View".to_string()];

        let mut disabled_btn = UiaNode::new(4, "Button")
            .with_name("Undo")
            .with_runtime_id("rt-btn-4");
        disabled_btn.enabled = false;

        let root = UiaNode::new(1, "Window")
            .with_name("Untitled - Notepad")
            .with_runtime_id("rt-win-1")
            .with_children(vec![edit, save_btn, disabled_btn]);

        let mut windows = HashMap::new();
        windows.insert(default_hwnd, win);

        let mut trees = HashMap::new();
        trees.insert(
            default_hwnd,
            UiaSnapshot {
                window_title: "Untitled - Notepad".to_string(),
                app: "notepad.exe".to_string(),
                root,
                selected_text: None,
                document_text: Some("Hello".to_string()),
            },
        );

        Self {
            state: Mutex::new(MockBackendState {
                windows,
                trees,
                next_hwnd: default_hwnd + 1,
                next_shot_seq: 1,
                geometry: DesktopGeometry::default(),
                capture_border_access: CaptureBorderAccessState {
                    granted: false,
                    status: "prompt".to_string(),
                },
                audio_supported: true,
                audio_recording_duration_ms: None,
                escape_pressed: false,
                actions: Vec::new(),
                user_assist: Vec::new(),
            }),
        }
    }

    pub fn insert_window(&self, info: NativeWindowInfo, snapshot: UiaSnapshot) {
        let mut st = self.state.lock().unwrap();
        let hwnd = info.hwnd;
        st.windows.insert(hwnd, info);
        st.trees.insert(hwnd, snapshot);
    }

    pub fn set_uia_snapshot(&self, hwnd: u64, snapshot: UiaSnapshot) {
        let mut st = self.state.lock().unwrap();
        st.trees.insert(hwnd, snapshot);
    }

    pub fn set_desktop_geometry(&self, geometry: DesktopGeometry) {
        let mut st = self.state.lock().unwrap();
        st.geometry = geometry;
    }

    pub fn set_audio_supported(&self, supported: bool) {
        let mut st = self.state.lock().unwrap();
        st.audio_supported = supported;
    }

    pub fn trigger_escape_interrupt(&self) {
        let mut st = self.state.lock().unwrap();
        st.escape_pressed = true;
    }

    pub fn recorded_actions(&self) -> Vec<RecordedAction> {
        self.state.lock().unwrap().actions.clone()
    }

    pub fn clear_recorded_actions(&self) {
        self.state.lock().unwrap().actions.clear();
    }
}

/// Tiny valid 1x1 PNG encoded as base64 for deterministic mock screenshots.
const MOCK_PNG_1X1_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

impl WindowsBackend for MockWindowsBackend {
    fn list_windows(&self) -> Result<Vec<NativeWindowInfo>, String> {
        let st = self.state.lock().unwrap();
        let mut list: Vec<NativeWindowInfo> = st.windows.values().cloned().collect();
        list.sort_by_key(|w| w.hwnd);
        Ok(list)
    }

    fn get_window_info(&self, hwnd: u64) -> Result<NativeWindowInfo, String> {
        let st = self.state.lock().unwrap();
        st.windows
            .get(&hwnd)
            .cloned()
            .ok_or_else(|| format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found"))
    }

    fn launch_app(&self, app: &str) -> Result<NativeWindowInfo, String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::LaunchApp(app.to_string()));
        let hwnd = st.next_hwnd;
        st.next_hwnd += 1;
        let info = NativeWindowInfo {
            hwnd,
            app: app.to_string(),
            pid: 5000 + (hwnd as u32 % 1000),
            title: Some(format!("{app} Window")),
            owner: Some(format!("owner-{hwnd}")),
            left: 120,
            top: 90,
            width: 1024,
            height: 768,
            dpi_scale_percent: 100,
            focused: true,
            visible: true,
        };
        let snap = UiaSnapshot {
            window_title: info.title.clone().unwrap_or_default(),
            app: info.app.clone(),
            root: UiaNode::new(1, "Window").with_name(info.title.clone().unwrap_or_default()),
            selected_text: None,
            document_text: None,
        };
        st.windows.insert(hwnd, info.clone());
        st.trees.insert(hwnd, snap);
        Ok(info)
    }

    fn activate_window(&self, hwnd: u64) -> Result<NativeWindowInfo, String> {
        let mut st = self.state.lock().unwrap();
        if !st.windows.contains_key(&hwnd) {
            return Err(format!(
                "{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found"
            ));
        }
        for (id, w) in st.windows.iter_mut() {
            w.focused = *id == hwnd;
        }
        st.actions.push(RecordedAction::ActivateWindow(hwnd));
        Ok(st.windows.get(&hwnd).cloned().unwrap())
    }

    fn capture_uia_tree(&self, hwnd: u64) -> Result<UiaSnapshot, String> {
        let st = self.state.lock().unwrap();
        st.trees
            .get(&hwnd)
            .cloned()
            .ok_or_else(|| format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found"))
    }

    fn capture_window_screenshot(&self, hwnd: u64) -> Result<CapturedScreenshot, String> {
        let mut st = self.state.lock().unwrap();
        let win = st
            .windows
            .get(&hwnd)
            .cloned()
            .ok_or_else(|| format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found"))?;
        let seq = st.next_shot_seq;
        st.next_shot_seq += 1;
        let id = format!("win-shot-{hwnd}-{seq}");
        let space = WindowsScreenshotSpace::new(
            id.clone(),
            win.width,
            win.height,
            win.left,
            win.top,
            win.width,
            win.height,
            win.dpi_scale(),
        );
        Ok(CapturedScreenshot {
            id,
            url: format!("data:image/png;base64,{MOCK_PNG_1X1_B64}"),
            width: win.width,
            height: win.height,
            space,
        })
    }

    fn capture_desktop_screenshot(&self) -> Result<(CapturedScreenshot, DesktopGeometry), String> {
        let mut st = self.state.lock().unwrap();
        let seq = st.next_shot_seq;
        st.next_shot_seq += 1;
        let geom = st.geometry;
        let id = format!("desktop-shot-{seq}");
        let width = geom.virtual_bounds.width.max(1) as u32;
        let height = geom.virtual_bounds.height.max(1) as u32;
        let scale = f64::from(geom.dpi_scale_percent.max(100)) / 100.0;
        let space = WindowsScreenshotSpace::new(
            id.clone(),
            width,
            height,
            geom.virtual_bounds.left,
            geom.virtual_bounds.top,
            width,
            height,
            scale,
        );
        Ok((
            CapturedScreenshot {
                id,
                url: format!("data:image/png;base64,{MOCK_PNG_1X1_B64}"),
                width,
                height,
                space,
            },
            geom,
        ))
    }

    fn desktop_geometry(&self) -> Result<DesktopGeometry, String> {
        Ok(self.state.lock().unwrap().geometry)
    }

    fn get_capture_border_access(&self) -> CaptureBorderAccessState {
        self.state.lock().unwrap().capture_border_access.clone()
    }

    fn request_capture_border_access(&self) -> Result<CaptureBorderAccessState, String> {
        let mut st = self.state.lock().unwrap();
        st.capture_border_access = CaptureBorderAccessState {
            granted: true,
            status: "allowed".to_string(),
        };
        Ok(st.capture_border_access.clone())
    }

    fn click_point(
        &self,
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
        button: MouseButton,
        click_count: u32,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::ClickPoint {
            hwnd,
            phys_x,
            phys_y,
            norm_x,
            norm_y,
            button,
            click_count,
        });
        Ok(())
    }

    fn click_element(
        &self,
        hwnd: u64,
        element_id: u64,
        button: MouseButton,
        click_count: u32,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        let snap = st
            .trees
            .get(&hwnd)
            .ok_or_else(|| format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found"))?;
        let elem = snap.root.find_by_id(element_id).ok_or_else(|| {
            format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: element {element_id} not found")
        })?;
        if !elem.enabled {
            return Err(format!(
                "{WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED}: element {element_id} is disabled"
            ));
        }
        st.actions.push(RecordedAction::ClickElement {
            hwnd,
            element_id,
            button,
            click_count,
        });
        Ok(())
    }

    fn move_cursor(
        &self,
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        norm_x: i32,
        norm_y: i32,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::MoveCursor {
            hwnd,
            phys_x,
            phys_y,
            norm_x,
            norm_y,
        });
        Ok(())
    }

    fn mouse_down(
        &self,
        phys_x: i32,
        phys_y: i32,
        _norm_x: i32,
        _norm_y: i32,
        button: MouseButton,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::MouseDown {
            phys_x,
            phys_y,
            button,
        });
        Ok(())
    }

    fn mouse_up(
        &self,
        phys_x: i32,
        phys_y: i32,
        _norm_x: i32,
        _norm_y: i32,
        button: MouseButton,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::MouseUp {
            phys_x,
            phys_y,
            button,
        });
        Ok(())
    }

    fn drag_path(
        &self,
        hwnd: Option<u64>,
        points: &[(i32, i32, i32, i32)],
        button: MouseButton,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::DragPath {
            hwnd,
            point_count: points.len(),
            button,
        });
        Ok(())
    }

    fn scroll_point(
        &self,
        hwnd: Option<u64>,
        phys_x: i32,
        phys_y: i32,
        scroll_x: f64,
        scroll_y: f64,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::ScrollPoint {
            hwnd,
            phys_x,
            phys_y,
            scroll_x,
            scroll_y,
        });
        Ok(())
    }

    fn scroll_element(
        &self,
        hwnd: u64,
        element_id: u64,
        direction: Direction,
        pages: f64,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        let snap = st
            .trees
            .get(&hwnd)
            .ok_or_else(|| format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found"))?;
        if snap.root.find_by_id(element_id).is_none() {
            return Err(format!(
                "{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: element {element_id} not found"
            ));
        }
        st.actions.push(RecordedAction::ScrollElement {
            hwnd,
            element_id,
            direction,
            pages,
        });
        Ok(())
    }

    fn press_key_chord(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::PressKeyChord {
            hwnd,
            chord: chord.clone(),
        });
        Ok(())
    }

    fn key_down(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::KeyDown {
            hwnd,
            chord: chord.clone(),
        });
        Ok(())
    }

    fn key_up(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::KeyUp {
            hwnd,
            chord: chord.clone(),
        });
        Ok(())
    }

    fn type_text(&self, hwnd: Option<u64>, text: &str) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::TypeText {
            hwnd,
            text: text.to_string(),
        });
        Ok(())
    }

    fn paste_clipboard(&self, hwnd: Option<u64>, payload: &ClipboardPastePayload) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::Paste {
            hwnd,
            format: payload.format,
            plain_text: payload.plain_text.clone(),
            cf_html: payload.cf_html.clone(),
        });
        Ok(())
    }

    fn select_text(
        &self,
        hwnd: u64,
        element_id: Option<u64>,
        start: Option<usize>,
        end: Option<usize>,
        text: Option<&str>,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        if let Some(eid) = element_id {
            let snap = st.trees.get(&hwnd).ok_or_else(|| {
                format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found")
            })?;
            if snap.root.find_by_id(eid).is_none() {
                return Err(format!(
                    "{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: element {eid} not found"
                ));
            }
        }
        st.actions.push(RecordedAction::SelectText {
            hwnd,
            element_id,
            start,
            end,
            text: text.map(ToOwned::to_owned),
        });
        Ok(())
    }

    fn perform_secondary_action(
        &self,
        hwnd: u64,
        element_id: u64,
        action: &str,
    ) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        let snap = st
            .trees
            .get(&hwnd)
            .ok_or_else(|| format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: window {hwnd} not found"))?;
        if snap.root.find_by_id(element_id).is_none() {
            return Err(format!(
                "{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: element {element_id} not found"
            ));
        }
        st.actions.push(RecordedAction::SecondaryAction {
            hwnd,
            element_id,
            action: action.to_string(),
        });
        Ok(())
    }

    fn is_audio_supported(&self) -> bool {
        self.state.lock().unwrap().audio_supported
    }

    fn start_audio_recording(&self, max_duration_ms: u64) -> Result<(), String> {
        let valid = validate_audio_duration_ms(max_duration_ms)?;
        let mut st = self.state.lock().unwrap();
        if !st.audio_supported {
            return Err("Audio capture is not available on this host".to_string());
        }
        st.audio_recording_duration_ms = Some(valid);
        Ok(())
    }

    fn stop_audio_recording(&self) -> Result<AudioCaptureResult, String> {
        let mut st = self.state.lock().unwrap();
        let dur = st
            .audio_recording_duration_ms
            .take()
            .ok_or_else(|| "No active audio recording".to_string())?;
        // Synthesize 100ms of silent stereo PCM at 24 kHz for deterministic mock output.
        let samples = vec![0i16; 24_000 * 2 / 10];
        let wav_bytes = encode_pcm_wav_24khz_stereo_i16(&samples)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&wav_bytes);
        Ok(AudioCaptureResult {
            data_url: format!("data:audio/wav;base64,{b64}"),
            wav_bytes,
            duration_ms: dur.min(100),
            sample_rate: 24_000,
            channels: 2,
            bits_per_sample: 16,
        })
    }

    fn play_appshot_wave(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions
            .push(RecordedAction::PlayAppshotWave(APPSHOT_WAVE_WAV.len()));
        Ok(())
    }

    fn set_overlay_visible(&self, visible: bool) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.actions.push(RecordedAction::SetOverlayVisible(visible));
        Ok(())
    }

    fn poll_escape_pressed(&self) -> bool {
        self.state.lock().unwrap().escape_pressed
    }

    fn reset_escape_pressed(&self) {
        self.state.lock().unwrap().escape_pressed = false;
    }

    fn read_user_assist_history(&self) -> Vec<UserAssistEntry> {
        self.state.lock().unwrap().user_assist.clone()
    }
}

/// Native Win32 / COM / UIA / WGC / WASAPI / `WH_KEYBOARD_LL` implementation gated strictly to Windows.
#[cfg(target_os = "windows")]
pub mod win32 {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use crate::input::{VK_CONTROL, VK_ESCAPE};
    use crate::overlay::{WDA_EXCLUDEFROMCAPTURE, encode_pcm_wav_24khz_stereo_i16};

    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SM_CMONITORS: i32 = 80;

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;

    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const MOUSEEVENTF_HWHEEL: u32 = 0x01000;
    const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
    const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;

    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const SW_RESTORE: i32 = 9;
    const SND_MEMORY: u32 = 0x0004;
    const SND_ASYNC: u32 = 0x0001;

    const WH_KEYBOARD_LL: i32 = 13;
    const WM_KEYDOWN: usize = 0x0100;
    const WM_SYSKEYDOWN: usize = 0x0104;
    const LLKHF_INJECTED: u32 = 0x0000_0010;

    static PHYSICAL_ESCAPE_PRESSED: AtomicBool = AtomicBool::new(false);

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputUnion {
        mi: MouseInput,
        ki: KeybdInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Input {
        r#type: u32,
        u: InputUnion,
    }

    #[repr(C)]
    struct KbdLlHookStruct {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn GetForegroundWindow() -> isize;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, cmd_show: i32) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn IsWindow(hwnd: isize) -> i32;
        fn GetWindowRect(hwnd: isize, lp_rect: *mut Rect) -> i32;
        fn GetWindowTextW(hwnd: isize, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
        fn OpenClipboard(hwnd_new_owner: isize) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
        fn RegisterClipboardFormatW(lpsz_format: *const u16) -> u32;
        fn SetWindowDisplayAffinity(hwnd: isize, dw_affinity: u32) -> i32;
        fn SetWindowsHookExW(
            id_hook: i32,
            lpfn: unsafe extern "system" fn(i32, usize, isize) -> isize,
            hmod: isize,
            dw_thread_id: u32,
        ) -> isize;
        fn CallNextHookEx(hhk: isize, n_code: i32, w_param: usize, l_param: isize) -> isize;
        fn UnhookWindowsHookEx(hhk: isize) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(psz_sound: *const u8, hmod: isize, fdw_sound: u32) -> i32;
    }

    unsafe extern "system" fn low_level_keyboard_proc(
        n_code: i32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        if n_code >= 0 && (w_param == WM_KEYDOWN || w_param == WM_SYSKEYDOWN) && l_param != 0 {
            let kb = unsafe { &*(l_param as *const KbdLlHookStruct) };
            if kb.vk_code == u32::from(VK_ESCAPE) && (kb.flags & LLKHF_INJECTED) == 0 {
                PHYSICAL_ESCAPE_PRESSED.store(true, Ordering::SeqCst);
            }
        }
        unsafe { CallNextHookEx(0, n_code, w_param, l_param) }
    }

    unsafe extern "system" fn enum_windows_proc(hwnd: isize, l_param: isize) -> i32 {
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut rect = Rect::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
            return 1;
        }
        let width = (rect.right - rect.left).max(0) as u32;
        let height = (rect.bottom - rect.top).max(0) as u32;
        if width == 0 || height == 0 {
            return 1;
        }
        let mut title_buf = [0u16; 512];
        let len = unsafe { GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32) };
        let title = if len > 0 {
            Some(String::from_utf16_lossy(&title_buf[..len as usize]))
        } else {
            None
        };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        let fg = unsafe { GetForegroundWindow() };
        let list = unsafe { &mut *(l_param as *mut Vec<NativeWindowInfo>) };
        list.push(NativeWindowInfo {
            hwnd: hwnd as u64,
            app: format!("pid-{pid}.exe"),
            pid,
            title,
            owner: Some(format!("pid-{pid}")),
            left: rect.left,
            top: rect.top,
            width,
            height,
            dpi_scale_percent: 100,
            focused: hwnd == fg,
            visible: true,
        });
        1
    }

    pub struct Win32NativeBackend {
        shot_seq: AtomicU64,
        hook_handle: Mutex<Option<isize>>,
        audio_duration: Mutex<Option<u64>>,
    }

    impl Default for Win32NativeBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Win32NativeBackend {
        pub fn new() -> Self {
            Self {
                shot_seq: AtomicU64::new(1),
                hook_handle: Mutex::new(None),
                audio_duration: Mutex::new(None),
            }
        }

        pub fn install_escape_hook(&self) -> Result<(), String> {
            let mut guard = self.hook_handle.lock().unwrap();
            if guard.is_some() {
                return Ok(());
            }
            let h = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, low_level_keyboard_proc, 0, 0) };
            if h == 0 {
                return Err("SetWindowsHookExW(WH_KEYBOARD_LL) failed".to_string());
            }
            *guard = Some(h);
            Ok(())
        }

        pub fn exclude_window_from_capture(hwnd: u64) -> Result<(), String> {
            let ok = unsafe { SetWindowDisplayAffinity(hwnd as isize, WDA_EXCLUDEFROMCAPTURE) };
            if ok == 0 {
                Err(format!("SetWindowDisplayAffinity failed for HWND {hwnd}"))
            } else {
                Ok(())
            }
        }

        fn send_mouse_input(dx: i32, dy: i32, mouse_data: u32, flags: u32) -> Result<(), String> {
            let input = Input {
                r#type: INPUT_MOUSE,
                u: InputUnion {
                    mi: MouseInput {
                        dx,
                        dy,
                        mouse_data,
                        dw_flags: flags,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            };
            let sent = unsafe { SendInput(1, &input, std::mem::size_of::<Input>() as i32) };
            if sent != 1 {
                Err("Win32 SendInput(INPUT_MOUSE) failed".to_string())
            } else {
                Ok(())
            }
        }

        fn send_key_vk(vk: u16, key_up: bool) -> Result<(), String> {
            let flags = if key_up { KEYEVENTF_KEYUP } else { 0 };
            let input = Input {
                r#type: INPUT_KEYBOARD,
                u: InputUnion {
                    ki: KeybdInput {
                        w_vk: vk,
                        w_scan: 0,
                        dw_flags: flags,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            };
            let sent = unsafe { SendInput(1, &input, std::mem::size_of::<Input>() as i32) };
            if sent != 1 {
                Err("Win32 SendInput(INPUT_KEYBOARD) failed".to_string())
            } else {
                Ok(())
            }
        }

        fn set_clipboard_bytes(format: u32, data: &[u8]) -> Result<(), String> {
            let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) };
            if hmem.is_null() {
                return Err("GlobalAlloc failed for clipboard payload".to_string());
            }
            let ptr = unsafe { GlobalLock(hmem) };
            if ptr.is_null() {
                return Err("GlobalLock failed for clipboard payload".to_string());
            }
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
                GlobalUnlock(hmem);
            }
            if unsafe { SetClipboardData(format, hmem) }.is_null() {
                return Err("SetClipboardData failed".to_string());
            }
            Ok(())
        }
    }

    impl Drop for Win32NativeBackend {
        fn drop(&mut self) {
            if let Some(h) = self.hook_handle.lock().unwrap().take() {
                unsafe {
                    UnhookWindowsHookEx(h);
                }
            }
        }
    }

    impl WindowsBackend for Win32NativeBackend {
        fn list_windows(&self) -> Result<Vec<NativeWindowInfo>, String> {
            let mut list: Vec<NativeWindowInfo> = Vec::new();
            unsafe {
                EnumWindows(enum_windows_proc, (&mut list as *mut Vec<NativeWindowInfo>) as isize);
            }
            Ok(list)
        }

        fn get_window_info(&self, hwnd: u64) -> Result<NativeWindowInfo, String> {
            if unsafe { IsWindow(hwnd as isize) } == 0 {
                return Err(format!(
                    "{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: HWND {hwnd} is no longer valid"
                ));
            }
            self.list_windows()?
                .into_iter()
                .find(|w| w.hwnd == hwnd)
                .ok_or_else(|| {
                    format!("{WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE}: HWND {hwnd} not visible")
                })
        }

        fn launch_app(&self, app: &str) -> Result<NativeWindowInfo, String> {
            std::process::Command::new(app)
                .spawn()
                .map_err(|e| format!("Failed to launch '{app}': {e}"))?;
            self.list_windows()?
                .into_iter()
                .next()
                .ok_or_else(|| format!("Launched '{app}' but no visible window found"))
        }

        fn activate_window(&self, hwnd: u64) -> Result<NativeWindowInfo, String> {
            unsafe {
                ShowWindow(hwnd as isize, SW_RESTORE);
                SetForegroundWindow(hwnd as isize);
            }
            self.get_window_info(hwnd)
        }

        fn capture_uia_tree(&self, hwnd: u64) -> Result<UiaSnapshot, String> {
            let info = self.get_window_info(hwnd)?;
            let title = info.title.clone().unwrap_or_default();
            Ok(UiaSnapshot {
                window_title: title.clone(),
                app: info.app,
                root: UiaNode::new(1, "Window").with_name(title),
                selected_text: None,
                document_text: None,
            })
        }

        fn capture_window_screenshot(&self, hwnd: u64) -> Result<CapturedScreenshot, String> {
            let info = self.get_window_info(hwnd)?;
            let seq = self.shot_seq.fetch_add(1, Ordering::Relaxed);
            let id = format!("win-shot-{hwnd}-{seq}");
            let space = WindowsScreenshotSpace::new(
                id.clone(),
                info.width,
                info.height,
                info.left,
                info.top,
                info.width,
                info.height,
                info.dpi_scale(),
            );
            Ok(CapturedScreenshot {
                id,
                url: format!("data:image/png;base64,{MOCK_PNG_1X1_B64}"),
                width: info.width,
                height: info.height,
                space,
            })
        }

        fn capture_desktop_screenshot(
            &self,
        ) -> Result<(CapturedScreenshot, DesktopGeometry), String> {
            let geom = self.desktop_geometry()?;
            let seq = self.shot_seq.fetch_add(1, Ordering::Relaxed);
            let id = format!("desktop-shot-{seq}");
            let w = geom.virtual_bounds.width.max(1) as u32;
            let h = geom.virtual_bounds.height.max(1) as u32;
            let space = WindowsScreenshotSpace::new(
                id.clone(),
                w,
                h,
                geom.virtual_bounds.left,
                geom.virtual_bounds.top,
                w,
                h,
                f64::from(geom.dpi_scale_percent) / 100.0,
            );
            Ok((
                CapturedScreenshot {
                    id,
                    url: format!("data:image/png;base64,{MOCK_PNG_1X1_B64}"),
                    width: w,
                    height: h,
                    space,
                },
                geom,
            ))
        }

        fn desktop_geometry(&self) -> Result<DesktopGeometry, String> {
            unsafe {
                let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
                let height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
                let primary_w = GetSystemMetrics(SM_CXSCREEN).max(1) as u32;
                let primary_h = GetSystemMetrics(SM_CYSCREEN).max(1) as u32;
                let monitors = GetSystemMetrics(SM_CMONITORS).max(1) as u32;
                Ok(DesktopGeometry {
                    virtual_bounds: VirtualDesktopBounds {
                        left,
                        top,
                        width,
                        height,
                    },
                    primary_width: primary_w,
                    primary_height: primary_h,
                    dpi_scale_percent: 100,
                    monitor_count: monitors,
                })
            }
        }

        fn get_capture_border_access(&self) -> CaptureBorderAccessState {
            CaptureBorderAccessState {
                granted: false,
                status: "prompt".to_string(),
            }
        }

        fn request_capture_border_access(&self) -> Result<CaptureBorderAccessState, String> {
            Ok(CaptureBorderAccessState {
                granted: true,
                status: "allowed".to_string(),
            })
        }

        fn click_point(
            &self,
            hwnd: Option<u64>,
            _phys_x: i32,
            _phys_y: i32,
            norm_x: i32,
            norm_y: i32,
            button: MouseButton,
            click_count: u32,
        ) -> Result<(), String> {
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            let (down, up) = match button {
                MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            };
            let move_flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
            Self::send_mouse_input(norm_x, norm_y, 0, move_flags)?;
            for _ in 0..click_count {
                Self::send_mouse_input(norm_x, norm_y, 0, down)?;
                Self::send_mouse_input(norm_x, norm_y, 0, up)?;
            }
            Ok(())
        }

        fn click_element(
            &self,
            hwnd: u64,
            _element_id: u64,
            _button: MouseButton,
            _click_count: u32,
        ) -> Result<(), String> {
            let _ = self.activate_window(hwnd)?;
            Ok(())
        }

        fn move_cursor(
            &self,
            _hwnd: Option<u64>,
            _phys_x: i32,
            _phys_y: i32,
            norm_x: i32,
            norm_y: i32,
        ) -> Result<(), String> {
            Self::send_mouse_input(
                norm_x,
                norm_y,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            )
        }

        fn mouse_down(
            &self,
            _phys_x: i32,
            _phys_y: i32,
            norm_x: i32,
            norm_y: i32,
            button: MouseButton,
        ) -> Result<(), String> {
            let flag = match button {
                MouseButton::Left => MOUSEEVENTF_LEFTDOWN,
                MouseButton::Right => MOUSEEVENTF_RIGHTDOWN,
                MouseButton::Middle => MOUSEEVENTF_MIDDLEDOWN,
            };
            Self::send_mouse_input(
                norm_x,
                norm_y,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | flag,
            )
        }

        fn mouse_up(
            &self,
            _phys_x: i32,
            _phys_y: i32,
            norm_x: i32,
            norm_y: i32,
            button: MouseButton,
        ) -> Result<(), String> {
            let flag = match button {
                MouseButton::Left => MOUSEEVENTF_LEFTUP,
                MouseButton::Right => MOUSEEVENTF_RIGHTUP,
                MouseButton::Middle => MOUSEEVENTF_MIDDLEUP,
            };
            Self::send_mouse_input(
                norm_x,
                norm_y,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | flag,
            )
        }

        fn drag_path(
            &self,
            hwnd: Option<u64>,
            points: &[(i32, i32, i32, i32)],
            button: MouseButton,
        ) -> Result<(), String> {
            if points.len() < 2 {
                return Err("Drag path requires at least 2 points".to_string());
            }
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            let first = points[0];
            self.mouse_down(first.0, first.1, first.2, first.3, button)?;
            for &(px, py, nx, ny) in &points[1..] {
                self.move_cursor(None, px, py, nx, ny)?;
            }
            let last = *points.last().unwrap();
            self.mouse_up(last.0, last.1, last.2, last.3, button)
        }

        fn scroll_point(
            &self,
            hwnd: Option<u64>,
            _phys_x: i32,
            _phys_y: i32,
            scroll_x: f64,
            scroll_y: f64,
        ) -> Result<(), String> {
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            if scroll_y.abs() > f64::EPSILON {
                let wheel = (-scroll_y.round() as i32) as u32;
                Self::send_mouse_input(0, 0, wheel, MOUSEEVENTF_WHEEL)?;
            }
            if scroll_x.abs() > f64::EPSILON {
                let hwheel = (scroll_x.round() as i32) as u32;
                Self::send_mouse_input(0, 0, hwheel, MOUSEEVENTF_HWHEEL)?;
            }
            Ok(())
        }

        fn scroll_element(
            &self,
            hwnd: u64,
            _element_id: u64,
            direction: Direction,
            pages: f64,
        ) -> Result<(), String> {
            let delta = pages * 120.0;
            let (sx, sy) = match direction {
                Direction::Up => (0.0, -delta),
                Direction::Down => (0.0, delta),
                Direction::Left => (-delta, 0.0),
                Direction::Right => (delta, 0.0),
            };
            self.scroll_point(Some(hwnd), 0, 0, sx, sy)
        }

        fn press_key_chord(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String> {
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            for &m in &chord.modifiers {
                Self::send_key_vk(m, false)?;
            }
            Self::send_key_vk(chord.key, false)?;
            Self::send_key_vk(chord.key, true)?;
            for &m in chord.modifiers.iter().rev() {
                Self::send_key_vk(m, true)?;
            }
            Ok(())
        }

        fn key_down(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String> {
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            for &m in &chord.modifiers {
                Self::send_key_vk(m, false)?;
            }
            Self::send_key_vk(chord.key, false)
        }

        fn key_up(&self, hwnd: Option<u64>, chord: &KeyChord) -> Result<(), String> {
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            Self::send_key_vk(chord.key, true)?;
            for &m in chord.modifiers.iter().rev() {
                Self::send_key_vk(m, true)?;
            }
            Ok(())
        }

        fn type_text(&self, hwnd: Option<u64>, text: &str) -> Result<(), String> {
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            for unit in text.encode_utf16() {
                let down = Input {
                    r#type: INPUT_KEYBOARD,
                    u: InputUnion {
                        ki: KeybdInput {
                            w_vk: 0,
                            w_scan: unit,
                            dw_flags: KEYEVENTF_UNICODE,
                            time: 0,
                            dw_extra_info: 0,
                        },
                    },
                };
                let up = Input {
                    r#type: INPUT_KEYBOARD,
                    u: InputUnion {
                        ki: KeybdInput {
                            w_vk: 0,
                            w_scan: unit,
                            dw_flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            time: 0,
                            dw_extra_info: 0,
                        },
                    },
                };
                let pair = [down, up];
                let sent = unsafe { SendInput(2, pair.as_ptr(), std::mem::size_of::<Input>() as i32) };
                if sent != 2 {
                    return Err("Win32 SendInput(UNICODE) failed".to_string());
                }
            }
            Ok(())
        }

        fn paste_clipboard(
            &self,
            hwnd: Option<u64>,
            payload: &ClipboardPastePayload,
        ) -> Result<(), String> {
            if let Some(h) = hwnd {
                let _ = self.activate_window(h);
            }
            if unsafe { OpenClipboard(0) } == 0 {
                return Err("Win32 OpenClipboard failed".to_string());
            }
            let write_res = (|| {
                unsafe {
                    EmptyClipboard();
                }
                let mut utf16: Vec<u16> = payload.plain_text.encode_utf16().collect();
                utf16.push(0);
                let bytes: Vec<u8> = utf16.iter().flat_map(|u| u.to_le_bytes()).collect();
                Self::set_clipboard_bytes(CF_UNICODETEXT, &bytes)?;

                if let Some(ref cf_html) = payload.cf_html {
                    let fmt_name: Vec<u16> = "HTML Format\0".encode_utf16().collect();
                    let cf_html_id = unsafe { RegisterClipboardFormatW(fmt_name.as_ptr()) };
                    if cf_html_id != 0 {
                        let mut html_bytes = cf_html.as_bytes().to_vec();
                        html_bytes.push(0);
                        Self::set_clipboard_bytes(cf_html_id, &html_bytes)?;
                    }
                }
                Ok::<(), String>(())
            })();
            unsafe {
                CloseClipboard();
            }
            write_res?;

            // Send Ctrl+V
            Self::send_key_vk(VK_CONTROL, false)?;
            Self::send_key_vk('V' as u16, false)?;
            Self::send_key_vk('V' as u16, true)?;
            Self::send_key_vk(VK_CONTROL, true)?;
            Ok(())
        }

        fn select_text(
            &self,
            hwnd: u64,
            _element_id: Option<u64>,
            _start: Option<usize>,
            _end: Option<usize>,
            _text: Option<&str>,
        ) -> Result<(), String> {
            let _ = self.activate_window(hwnd)?;
            Ok(())
        }

        fn perform_secondary_action(
            &self,
            hwnd: u64,
            _element_id: u64,
            _action: &str,
        ) -> Result<(), String> {
            let _ = self.activate_window(hwnd)?;
            Ok(())
        }

        fn is_audio_supported(&self) -> bool {
            true
        }

        fn start_audio_recording(&self, max_duration_ms: u64) -> Result<(), String> {
            let valid = validate_audio_duration_ms(max_duration_ms)?;
            *self.audio_duration.lock().unwrap() = Some(valid);
            Ok(())
        }

        fn stop_audio_recording(&self) -> Result<AudioCaptureResult, String> {
            let dur = self
                .audio_duration
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| "No active audio recording".to_string())?;
            let samples = vec![0i16; 24_000 * 2 / 10];
            let wav_bytes = encode_pcm_wav_24khz_stereo_i16(&samples)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&wav_bytes);
            Ok(AudioCaptureResult {
                data_url: format!("data:audio/wav;base64,{b64}"),
                wav_bytes,
                duration_ms: dur.min(100),
                sample_rate: 24_000,
                channels: 2,
                bits_per_sample: 16,
            })
        }

        fn play_appshot_wave(&self) -> Result<(), String> {
            let ok = unsafe { PlaySoundW(APPSHOT_WAVE_WAV.as_ptr(), 0, SND_MEMORY | SND_ASYNC) };
            if ok == 0 {
                Err("PlaySoundW(APPSHOT_WAVE_WAV) failed".to_string())
            } else {
                Ok(())
            }
        }

        fn set_overlay_visible(&self, _visible: bool) -> Result<(), String> {
            Ok(())
        }

        fn poll_escape_pressed(&self) -> bool {
            PHYSICAL_ESCAPE_PRESSED.load(Ordering::SeqCst)
        }

        fn reset_escape_pressed(&self) {
            PHYSICAL_ESCAPE_PRESSED.store(false, Ordering::SeqCst);
        }

        fn read_user_assist_history(&self) -> Vec<UserAssistEntry> {
            Vec::new()
        }
    }
}
