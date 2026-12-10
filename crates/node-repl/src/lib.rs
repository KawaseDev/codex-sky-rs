pub mod config;
pub mod host_services;
pub mod mcp;
pub mod media;
pub mod native_pipe;
pub mod protocol;
pub mod worker;

pub use config::{
    CliArgs, ConfigError, NodeReplConfig, RuntimeMode, ServerAndToolInfoOverrides,
    ToolInfoOverride, resolve_node,
};
pub use host_services::{
    ActiveExecGuard, ActiveExecRegistry, AuthenticatedFetch, ComputerUseElicitationInterceptor,
    ConfigManager, ElicitationDecision, ElicitationOutcome, SandboxConfig,
};
pub use mcp::{
    AUDIO_JS_TOOL_DESCRIPTION_SUFFIX, DEFAULT_JS_TOOL_DESCRIPTION, DEFAULT_SERVER_INSTRUCTIONS,
    JS_RESET_RESULT_TEXT, McpServer, SANDBOX_CHANGED_RESET_TEXT, STRICT_AUTO_REVIEW_MAX_BYTES,
};
pub use media::{
    ParsedMedia, build_audio_content, build_image_content, parse_emitted_audio,
    parse_emitted_image,
};
pub use native_pipe::NativePipeBroker;
pub use protocol::{
    ActiveExecRecord, AuthenticatedFetchRequest, AuthenticatedFetchResponse, ConfigAction,
    ConfigBatchWriteEdit, FetchHeader, HostToKernel, KernelToHost, NativePipeRequestOp,
    OtelLogRecord, OutputEvent, TrustedWorkerRequest, TrustedWorkerToHost, WorkerOutputEvent,
};
pub use worker::{
    ElicitationCallback, ExecOutput, IDLE_RESET_ERROR, JsRuntimeManager, ServiceFuture,
    TrustedServiceHandler,
};
