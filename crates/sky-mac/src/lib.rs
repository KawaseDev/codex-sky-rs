//! 1:1 Rust port of macOS `Codex Computer Use.app` (`SkyComputerUseService`).

pub mod audio;
pub mod ax_tree;
pub mod intervention;
pub mod ipc;
pub mod keys;
pub mod macos_native;
pub mod overlay;
pub mod policy;
pub mod service;

pub use audio::{
    AUDIO_BITS_PER_SAMPLE, AUDIO_BYTE_RATE, AUDIO_CHANNELS, AUDIO_SAMPLE_RATE,
    AudioRecorderManager, AudioRecordingOwner, AudioRecordingResult, AudioRecordingStarted,
    DEFAULT_RECORDING_DURATION_MS, MAX_RECORDING_DURATION_MS, MIN_RECORDING_DURATION_MS,
    WAV_HEADER_BYTES, encode_wav_24khz_stereo_i16, encode_wav_from_pcm_bytes,
    validate_recording_duration_ms,
};
pub use ax_tree::{
    ElementFrame, IdentityMatch, MacUiElement, SPOTIFY_BUNDLE_ID, SPOTIFY_LINK_NOTE,
    UIElementRenderDifference, UIElementTreeRevision, UIElementTreeTransformation,
};
pub use intervention::{USER_INTERACTION_DEBOUNCE_DURATION, UserInterventionTracker};
pub use ipc::{
    ActionTarget, AppGetSkyshotRequest, AppModifyOperation, AppModifyRequest,
    AppPerformActionRequest, AppPolicyRequest, AppStartRequest, AppStopRequest, ClickAction,
    CodexTurnEndedRequest, ComputerUseIPCAction, CoordinatePayload, DEFAULT_SOCKET_REL_PATH,
    DragAction, ENV_NATIVE_PIPE_PATH, ElementIdPayload, IPC_PROTOCOL_VERSION, IpcRequestHandler,
    JsonRpcErrorObject, JsonRpcRequest, JsonRpcResponse, ListAppsRequest, MAX_FRAME_BYTES,
    MacIpcError, MacServerErrorCode, PasteAction, PerformSecondaryAction, PressKeyAction,
    ScrollAction, SelectTextAction, SetValueAction, SocketGuard, StartAudioRecordingRequest,
    StopAudioRecordingRequest, TextSelectionMode, TypeAction, read_frame, resolve_socket_path,
    resolve_socket_path_with, write_frame,
};
#[cfg(unix)]
pub use ipc::IpcServer;
pub use keys::{
    CG_EVENT_FLAG_MASK_ALTERNATE, CG_EVENT_FLAG_MASK_COMMAND, CG_EVENT_FLAG_MASK_CONTROL,
    CG_EVENT_FLAG_MASK_SHIFT, KeyChordError, MacModifiers, ParsedKeyChord, lookup_keysym,
    parse_key_chord, supported_keysym_count,
};
pub use macos_native::{
    CapturedScreenshot, MacBackend, MockMacBackend, NativeMacBackend, RecordedMockAction,
    RunningAppInfo,
};
pub use overlay::{
    APPSHOT_WAV, CursorMotionPath, FogCursorAnimation, ICON_COMPUTER_HISTORY_PAUSE_SVG,
    ICON_COMPUTER_HISTORY_RESUME_SVG, ICON_COMPUTER_HISTORY_SVG, ICON_COMPUTER_USE_SVG,
    LENS_FRAME_COUNT, LENS_SEQUENCE_FRAMES, SIMULATION_HZ, ScootStretch,
};
pub use policy::{
    AppInstructionCatalog, AppInstructionDeliveryState, AppPolicyDecision, AppPolicyEngine,
    FORBIDDEN_BUNDLE_IDS, HIGH_RISK_APP_WARNING_SUBTITLE, HIGH_RISK_TERMINAL_BUNDLE_IDS,
    MAX_OBSERVED_HOSTNAMES, UrlShortener, extract_observed_hostnames,
};
pub use service::{SkyMacDaemon, SkyMacDaemonConfig};
