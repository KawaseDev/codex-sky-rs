pub mod input;
pub mod overlay;
pub mod policy;
pub mod protocol;
pub mod uia;
pub mod windows_native;

pub use input::{
    KeyChord, RIGHT_DOUBLE_CLICK_ERROR, VALID_SECONDARY_ACTIONS, VirtualDesktopBounds,
    WindowsScreenshotSpace, build_cf_html, markdown_to_html, parse_key_chord, validate_click,
    validate_scroll_element_pages, validate_secondary_action,
};
pub use overlay::{
    APPSHOT_WAVE_WAV, AUDIO_AVG_BYTES_PER_SEC, AUDIO_BITS_PER_SAMPLE, AUDIO_BLOCK_ALIGN,
    AUDIO_CHANNELS, AUDIO_MAX_DURATION_MS, AUDIO_MIN_DURATION_MS, AUDIO_SAMPLE_RATE,
    CursorPathSegment, EX_STYLE_DCOMP_OVERLAY, EX_STYLE_LAYERED_OVERLAY, EX_STYLE_WINDOW_CURSOR,
    OverlayConfig, STYLE_POPUP, VIRTUAL_CURSOR_PATH, WDA_EXCLUDEFROMCAPTURE,
    encode_pcm_wav_24khz_stereo_i16, scaled_virtual_cursor_path, validate_audio_duration_ms,
};
pub use policy::{
    AppPolicyDecision, AppPolicyEngine, UserAssistEntry, blocked_app_category,
    display_name_for_app, filetime_to_iso8601, is_blocked_app, normalize_app_key,
    parse_user_assist_entry, rot13_decode,
};
pub use protocol::{
    BoundedStdoutQueue, DESKTOP_GEOMETRY_CHANGED_ERROR, DESKTOP_SCREENSHOT_REQUIRED_ERROR,
    DispatchOutcome, ESCAPE_INTERRUPT_ERROR_MESSAGE, EXIT_CODE_ESCAPE_INTERRUPT, IncomingRequest,
    MAX_STDIN_LINE_BYTES, MAX_STDOUT_QUEUE_BYTES, MAX_WINDOW_CHANGED_EVENT_BYTES,
    META_APPROVED_APP_KEY, NATIVE_PIPE_MAX_RX_BYTES, NATIVE_PIPE_MAX_TX_BYTES, ProtocolConfig,
    WindowsProtocolServer, clear_interrupt_marker, handle_native_pipe_exchange,
    has_interrupt_marker, interrupt_marker_path, read_native_pipe_frame, run_ndjson_loop,
    sanitize_path_segment, serialize_window_changed_event, write_interrupt_marker,
    write_native_pipe_frame,
};
pub use uia::{
    AccessibilityTreeTransformation, CHILD_LIMIT, FormattedUiaTree, MAX_DEPTH,
    RevisionRenderOutput, TruncationNotice, UiaNode, UiaSnapshot,
    WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED, WINDOWS_ACCESSIBILITY_INTERRUPTED,
    WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE, WINDOWS_ACCESSIBILITY_TIMEOUT,
    WINDOWS_ACCESSIBILITY_UNAVAILABLE, WindowsAccessibilityTreeRevision, format_accessibility_tree,
    traverse_uia_tree,
};
pub use windows_native::{
    AudioCaptureResult, CaptureBorderAccessState, CapturedScreenshot, ClipboardPastePayload,
    DesktopGeometry, MockWindowsBackend, NativeWindowInfo, RecordedAction, WindowsBackend,
};

#[cfg(test)]
mod tests;
