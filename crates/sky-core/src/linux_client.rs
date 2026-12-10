use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};
use sky_protocol::{
    ActivateWindowInput, ClickInput, ClipboardReadInput, ClipboardReleaseInput,
    ClipboardWriteInput, DragHandleInput, DragInput, GetScreenshotInput, GetWindowStateInput,
    KeyDownInput, KeyUpInput, LaunchAppInput, LinuxOptions, ListAppsApp, MediaPayload, MoveInput,
    MoveRelativeInput, PerformSecondaryActionInput, PressKeyInput, ScreenshotRef, ScrollInput,
    SkyError, StartAudioRecordingInput, TypeCharactersInput, TypeTextInput, Window, WindowState,
    WindowStateRaw,
};
use tokio::sync::Mutex as AsyncMutex;

use crate::action_settler::ActionSettler;
use crate::audio::LinuxAudioRecorder;
use crate::element_ids::ElementIds;
use crate::transport::SkyLinuxTransport;

pub const SKY_ENABLE_AUDIO_ENV: &str = "SKY_ENABLE_AUDIO";

pub const FULL_DESKTOP_METHODS: &[&str] = &[
    "list_apps",
    "launch_app",
    "list_windows",
    "activate_window",
    "get_screenshot",
    "get_window_state",
    "perform_secondary_action",
    "click",
    "move",
    "move_relative",
    "drag",
    "drag_handle",
    "scroll",
    "press_key",
    "key_down",
    "key_up",
    "type_characters",
    "type_text",
    "clipboard_read",
    "clipboard_write",
    "clipboard_release",
];

pub const AUDIO_METHODS: &[&str] = &["start_audio_recording", "stop_audio_recording"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragHandleState {
    Idle,
    Dragging,
    Ended,
}

/// Stateful interactive drag handle (`idle` -> `dragging` -> `ended`).
#[derive(Debug)]
pub struct LinuxDragHandle {
    transport: Arc<SkyLinuxTransport>,
    settler: Arc<ActionSettler>,
    state: AsyncMutex<DragHandleState>,
}

impl LinuxDragHandle {
    fn new(transport: Arc<SkyLinuxTransport>, settler: Arc<ActionSettler>) -> Self {
        Self {
            transport,
            settler,
            state: AsyncMutex::new(DragHandleState::Idle),
        }
    }

    pub async fn start(&self, x: i16, y: i16) -> Result<(), SkyError> {
        let mut state = self.state.lock().await;
        if *state != DragHandleState::Idle {
            return Err(SkyError::Validation(
                "drag handle can only be started once".to_string(),
            ));
        }

        self.settler.wait().await;
        let payload = serde_json::to_value(DragHandleInput::Start { x, y })?;
        self.transport.request("drag_handle", payload).await?;
        self.settler.defer();
        *state = DragHandleState::Dragging;
        Ok(())
    }

    pub async fn move_to(&self, x: i16, y: i16) -> Result<(), SkyError> {
        let state = self.state.lock().await;
        if *state != DragHandleState::Dragging {
            return Err(SkyError::Validation(
                "drag handle must be started before moving".to_string(),
            ));
        }

        self.settler.wait().await;
        let payload = serde_json::to_value(DragHandleInput::MoveTo { x, y })?;
        self.transport.request("drag_handle", payload).await?;
        self.settler.defer();
        Ok(())
    }

    pub async fn end(&self) -> Result<(), SkyError> {
        let mut state = self.state.lock().await;
        match *state {
            DragHandleState::Idle => {
                return Err(SkyError::Validation(
                    "drag handle must be started before ending".to_string(),
                ));
            }
            DragHandleState::Ended => return Ok(()),
            DragHandleState::Dragging => {}
        }

        self.settler.wait().await;
        let payload = serde_json::to_value(DragHandleInput::End)?;
        self.transport.request("drag_handle", payload).await?;
        self.settler.defer();
        *state = DragHandleState::Ended;
        Ok(())
    }
}

/// High-level Linux desktop client combining transport, action settling,
/// compact element ID mapping, screenshot hydration, and optional audio recording.
#[derive(Debug)]
pub struct LinuxSkyClient {
    transport: Arc<SkyLinuxTransport>,
    settler: Arc<ActionSettler>,
    element_ids: StdMutex<ElementIds>,
    audio: Option<LinuxAudioRecorder>,
}

impl LinuxSkyClient {
    pub fn new(options: LinuxOptions) -> Self {
        let audio_enabled = std::env::var(SKY_ENABLE_AUDIO_ENV).ok().as_deref() == Some("1");
        Self::with_config(
            SkyLinuxTransport::new(options.mouse_size_px),
            options.post_action_sleep_ms,
            audio_enabled,
        )
    }

    pub fn with_config(
        transport: SkyLinuxTransport,
        post_action_sleep_ms: Option<u64>,
        audio_enabled: bool,
    ) -> Self {
        Self {
            transport: Arc::new(transport),
            settler: Arc::new(ActionSettler::new(post_action_sleep_ms)),
            element_ids: StdMutex::new(ElementIds::new()),
            audio: audio_enabled.then(LinuxAudioRecorder::new),
        }
    }

    pub fn audio_enabled(&self) -> bool {
        self.audio.is_some()
    }

    pub fn methods(&self) -> Vec<String> {
        let mut list: Vec<String> = FULL_DESKTOP_METHODS
            .iter()
            .map(|m| (*m).to_string())
            .collect();
        if self.audio_enabled() {
            list.extend(AUDIO_METHODS.iter().map(|m| (*m).to_string()));
        }
        list
    }

    pub async fn close(&self) {
        self.transport.close().await;
    }

    async fn call_observation(&self, command: &str, input: Value) -> Result<Value, SkyError> {
        self.settler.wait().await;
        self.transport.request(command, input).await
    }

    async fn call_action(&self, command: &str, input: Value) -> Result<Value, SkyError> {
        self.settler.wait().await;
        let result = self.transport.request(command, input).await?;
        self.settler.defer();
        Ok(result)
    }

    // -----------------------------------------------------------------------
    // 21 FullDesktop methods
    // -----------------------------------------------------------------------

    /// 1. `list_apps` (observation: wait-only)
    pub async fn list_apps(&self) -> Result<Vec<ListAppsApp>, SkyError> {
        let val = self.call_observation("list_apps", json!({})).await?;
        Ok(serde_json::from_value(val)?)
    }

    /// 2. `launch_app` (action: wait + defer)
    pub async fn launch_app(&self, input: LaunchAppInput) -> Result<Value, SkyError> {
        self.call_action("launch_app", serde_json::to_value(input)?)
            .await
    }

    /// 3. `list_windows` (observation: wait-only)
    pub async fn list_windows(&self) -> Result<Vec<Window>, SkyError> {
        let val = self.call_observation("list_windows", json!({})).await?;
        Ok(serde_json::from_value(val)?)
    }

    /// 4. `activate_window` (action: wait + defer)
    pub async fn activate_window(&self, input: ActivateWindowInput) -> Result<Value, SkyError> {
        self.call_action("activate_window", serde_json::to_value(input)?)
            .await
    }

    /// 5. `get_screenshot` (observation: wait-only, reads JPEG(s) from disk -> Vec<MediaPayload>)
    pub async fn get_screenshot(
        &self,
        input: GetScreenshotInput,
    ) -> Result<Vec<MediaPayload>, SkyError> {
        let val = self
            .call_observation("get_screenshot", serde_json::to_value(input)?)
            .await?;
        let refs: Vec<ScreenshotRef> = if val.is_array() {
            serde_json::from_value(val)?
        } else {
            vec![serde_json::from_value(val)?]
        };
        let mut out = Vec::with_capacity(refs.len());
        for raw in refs {
            let bytes = tokio::fs::read(&raw.filepath).await?;
            out.push(MediaPayload::from_bytes(raw.filepath, bytes, "image/jpeg"));
        }
        Ok(out)
    }

    /// 6. `get_window_state` (observation: wait-only, ElementIds::assign, hydrates JPEG screenshots)
    pub async fn get_window_state(
        &self,
        input: GetWindowStateInput,
    ) -> Result<WindowState, SkyError> {
        let filtered = input.query.as_deref().is_some_and(|q| !q.is_empty());
        let val = self
            .call_observation("get_window_state", serde_json::to_value(input)?)
            .await?;
        let mut raw: WindowStateRaw = serde_json::from_value(val)?;

        {
            let mut ids = self.element_ids.lock().unwrap_or_else(|e| e.into_inner());
            ids.assign(&mut raw.ax_tree, raw.window.id, filtered);
        }

        let mut screenshots = Vec::with_capacity(raw.screenshots.len());
        for s in raw.screenshots {
            let bytes = tokio::fs::read(&s.filepath).await?;
            screenshots.push(MediaPayload::from_bytes(s.filepath, bytes, "image/jpeg"));
        }

        Ok(WindowState {
            window: raw.window,
            focused_modal: raw.focused_modal,
            ax_tree: raw.ax_tree,
            ax_tree_source: raw.ax_tree_source,
            screenshots,
        })
    }

    /// 7. `perform_secondary_action` (action: wait + defer, resolves element_id)
    pub async fn perform_secondary_action(
        &self,
        mut input: PerformSecondaryActionInput,
    ) -> Result<Value, SkyError> {
        let resolved = {
            let ids = self.element_ids.lock().unwrap_or_else(|e| e.into_inner());
            ids.resolve(input.window.map(|w| w.id), Some(&input.element_id))?
        };
        if let Some(native) = resolved {
            input.element_id = native;
        }
        self.call_action("perform_secondary_action", serde_json::to_value(input)?)
            .await
    }

    /// 8. `click` (action: wait + defer, resolves element_id)
    pub async fn click(&self, mut input: ClickInput) -> Result<Value, SkyError> {
        if input.element_id.is_some() {
            let ids = self.element_ids.lock().unwrap_or_else(|e| e.into_inner());
            input.element_id =
                ids.resolve(input.window.map(|w| w.id), input.element_id.as_deref())?;
        }
        self.call_action("click", serde_json::to_value(input)?)
            .await
    }

    /// 9. `move` (action: wait + defer)
    pub async fn move_cursor(&self, input: MoveInput) -> Result<Value, SkyError> {
        self.call_action("move", serde_json::to_value(input)?).await
    }

    /// 10. `move_relative` (action: wait + defer)
    pub async fn move_relative(&self, input: MoveRelativeInput) -> Result<Value, SkyError> {
        self.call_action("move_relative", serde_json::to_value(input)?)
            .await
    }

    /// 11. `drag` (action: wait + defer)
    pub async fn drag(&self, input: DragInput) -> Result<Value, SkyError> {
        self.call_action("drag", serde_json::to_value(input)?).await
    }

    /// 12. `drag_handle` (stateful interactive drag handle)
    pub fn drag_handle(&self) -> LinuxDragHandle {
        LinuxDragHandle::new(Arc::clone(&self.transport), Arc::clone(&self.settler))
    }

    /// 13. `scroll` (action: wait + defer, resolves element_id)
    pub async fn scroll(&self, mut input: ScrollInput) -> Result<Value, SkyError> {
        if input.element_id.is_some() {
            let ids = self.element_ids.lock().unwrap_or_else(|e| e.into_inner());
            input.element_id =
                ids.resolve(input.window.map(|w| w.id), input.element_id.as_deref())?;
        }
        self.call_action("scroll", serde_json::to_value(input)?)
            .await
    }

    /// 14. `press_key` (action: wait + defer)
    pub async fn press_key(&self, input: PressKeyInput) -> Result<Value, SkyError> {
        self.call_action("press_key", serde_json::to_value(input)?)
            .await
    }

    /// 15. `key_down` (action: wait + defer)
    pub async fn key_down(&self, input: KeyDownInput) -> Result<Value, SkyError> {
        self.call_action("key_down", serde_json::to_value(input)?)
            .await
    }

    /// 16. `key_up` (action: wait + defer)
    pub async fn key_up(&self, input: KeyUpInput) -> Result<Value, SkyError> {
        self.call_action("key_up", serde_json::to_value(input)?)
            .await
    }

    /// 17. `type_characters` (action: wait + defer)
    pub async fn type_characters(&self, input: TypeCharactersInput) -> Result<Value, SkyError> {
        self.call_action("type_characters", serde_json::to_value(input)?)
            .await
    }

    /// 18. `type_text` (action: wait + defer, resolves element_id)
    pub async fn type_text(&self, mut input: TypeTextInput) -> Result<Value, SkyError> {
        if input.element_id.is_some() {
            let ids = self.element_ids.lock().unwrap_or_else(|e| e.into_inner());
            input.element_id =
                ids.resolve(input.window.map(|w| w.id), input.element_id.as_deref())?;
        }
        self.call_action("type_text", serde_json::to_value(input)?)
            .await
    }

    /// 19. `clipboard_read` (observation: wait-only)
    pub async fn clipboard_read(&self, input: ClipboardReadInput) -> Result<Value, SkyError> {
        self.call_observation("clipboard_read", serde_json::to_value(input)?)
            .await
    }

    /// 20. `clipboard_write` (action: wait + defer)
    pub async fn clipboard_write(&self, input: ClipboardWriteInput) -> Result<Value, SkyError> {
        self.call_action("clipboard_write", serde_json::to_value(input)?)
            .await
    }

    /// 21. `clipboard_release` (neither wait nor defer)
    pub async fn clipboard_release(
        &self,
        input: ClipboardReleaseInput,
    ) -> Result<Value, SkyError> {
        self.transport
            .request("clipboard_release", serde_json::to_value(input)?)
            .await
    }

    // -----------------------------------------------------------------------
    // Optional audio methods (enabled only when SKY_ENABLE_AUDIO == "1")
    // -----------------------------------------------------------------------

    pub async fn start_audio_recording(
        &self,
        input: StartAudioRecordingInput,
    ) -> Result<(), SkyError> {
        let recorder = self.audio.as_ref().ok_or_else(|| {
            SkyError::Validation(
                "Sky runtime method is not available: start_audio_recording".to_string(),
            )
        })?;
        self.settler.wait().await;
        recorder.start_audio_recording(input.max_duration_ms).await
    }

    pub async fn stop_audio_recording(&self) -> Result<MediaPayload, SkyError> {
        let recorder = self.audio.as_ref().ok_or_else(|| {
            SkyError::Validation(
                "Sky runtime method is not available: stop_audio_recording".to_string(),
            )
        })?;
        self.settler.wait().await;
        recorder.stop_audio_recording().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn drag_handle_state_machine_and_screenshot_hydration() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let img_path = dir.path().join("shot.jpg");
        fs::write(&img_path, b"\xFF\xD8\xFFmockjpeg").unwrap();

        let script = dir.path().join("mock_sky_linux.sh");
        let body = format!(
            r#"#!/usr/bin/env sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/^{{"id":\([0-9]*\),.*/\1/p')
  if [ -z "$id" ]; then
    id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  fi
  case "$line" in
    *'"command":"get_screenshot"'*)
      printf '{{"id":%s,"ok":true,"output":[{{"filepath":"{}"}}],"error":null,"restart":false}}\n' "$id"
      ;;
    *'"command":"get_window_state"'*)
      printf '{{"id":%s,"ok":true,"output":{{"window":{{"id":10,"app":"demo","title":"Demo","x":0,"y":0,"width":100,"height":100,"focused":true,"modal":false}},"ax_tree":{{"id":"atspi:btn1","role":"push button","name":"OK","children":[]}},"ax_tree_source":"at_spi","screenshots":[{{"filepath":"{}"}}]}},"error":null,"restart":false}}\n' "$id"
      ;;
    *'"command":"click"'*)
      printf '{{"id":%s,"ok":true,"output":%s,"error":null,"restart":false}}\n' "$id" "$line"
      ;;
    *'"command":"drag_handle"'*)
      printf '{{"id":%s,"ok":true,"output":null,"error":null,"restart":false}}\n' "$id"
      ;;
    *)
      printf '{{"id":%s,"ok":true,"output":null,"error":null,"restart":false}}\n' "$id"
      ;;
  esac
done
"#,
            img_path.display(),
            img_path.display()
        );
        fs::write(&script, body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let client = LinuxSkyClient::with_config(
            SkyLinuxTransport::with_binary(script, None),
            Some(0),
            false,
        );

        assert_eq!(client.methods().len(), 21);
        assert!(!client.audio_enabled());

        // Screenshot hydration
        let shots = client
            .get_screenshot(GetScreenshotInput::default())
            .await
            .unwrap();
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0].bytes, b"\xFF\xD8\xFFmockjpeg");
        assert!(shots[0].data_url.starts_with("data:image/jpeg;base64,"));

        // Window state assigns compact ID and resolves on click
        let state = client
            .get_window_state(GetWindowStateInput::default())
            .await
            .unwrap();
        assert_eq!(state.ax_tree.id, "0");
        assert_eq!(state.ax_tree.native_id.as_deref(), Some("atspi:btn1"));
        assert_eq!(state.screenshots.len(), 1);

        let click_echo = client
            .click(ClickInput {
                element_id: Some("0".to_string()),
                window: Some(state.window.target()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(click_echo["input"]["element_id"], "atspi:btn1");

        // Drag handle state machine errors
        let handle = client.drag_handle();
        assert_eq!(
            handle.move_to(5, 5).await.unwrap_err().to_string(),
            "drag handle must be started before moving"
        );
        assert_eq!(
            handle.end().await.unwrap_err().to_string(),
            "drag handle must be started before ending"
        );
        handle.start(1, 2).await.unwrap();
        assert_eq!(
            handle.start(3, 4).await.unwrap_err().to_string(),
            "drag handle can only be started once"
        );
        handle.move_to(10, 20).await.unwrap();
        handle.end().await.unwrap();
        assert_eq!(
            handle.move_to(10, 20).await.unwrap_err().to_string(),
            "drag handle must be started before moving"
        );
        assert_eq!(
            handle.start(1, 2).await.unwrap_err().to_string(),
            "drag handle can only be started once"
        );

        client.close().await;
    }
}
