use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};

use base64::Engine as _;
use serde_json::{Value, json};
use sky_protocol::{
    AccessibilityNode, AxTreeSource, Direction, ListAppsApp, PasteFormat, SkyTarget,
    Win3WindowChangedEvent, Window,
};

use crate::bootstrap::BootstrapEmitter;
use crate::browser::{
    BrowserApi, CreateBrowserTabOptions, TabMentionSource, TabSelector, normalize_browser_url,
    parse_tab_mention,
};
use crate::display::{BoxFuture, NodeReplHost};
use crate::error::CuaError;
use crate::linux_app::{
    LinuxApp, LinuxClickOptions, LinuxObserveOptions, LinuxScrollOptions, LinuxSelectTextOptions,
    LinuxSetValueOptions,
};
use crate::mac_app::{MacApp, MacClickOptions, MacScrollOptions};
use crate::policy::{
    DEFAULT_DOT_CAPTCHA_OFF_POLICY, DEFAULT_DOT_CAPTCHA_ON_POLICY, DOC_AUDIO, DOC_BROWSER_WINDOWS,
    DOC_CONFIRMATIONS, DOC_CORE_CUA_REPL_LINUX, DOC_CORE_CUA_REPL_MAC, DOC_CORE_CUA_REPL_NO_CUA,
    DOC_CORE_CUA_REPL_WINDOWS, DOC_CORE_NODE_REPL_LINUX, DOC_CORE_NODE_REPL_MAC,
    DOC_CORE_NODE_REPL_NO_CUA, DOC_CORE_NODE_REPL_WINDOWS, DOC_OTHER_BROWSER_APIS,
    DOC_WINDOWS_BACKGROUND, DOC_WINDOWS_FOREGROUND, DocTarget, DocumentationLoader,
    MAX_CONFIRMATION_POLICY_BYTES, WindowsDocMode, dot_captcha_confirmation_policy,
};
use crate::state::{BrowserTabInfo, CuaState, linux_apps_to_state, merge_browser_tabs};
use crate::tinysky_alt::{TinySkyAlt, parse_enabled_surfaces};
use crate::validation::{
    duration_seconds, one_screenshot, positive_pixels, require_plain_text, screenshot_bytes,
};
use crate::vision_only::{TinySkyVisionOnly, encode_vision_type_text};
use crate::windows_app::{
    WindowsApp, WindowsObserveOptions, WindowsProtocolVersion, detect_window_protocol,
    windows_scroll_deltas,
};

type RpcHandler = Box<dyn Fn(&str, Value) -> Result<Value, CuaError> + Send + Sync>;

struct MockHost {
    env: StdMutex<HashMap<String, String>>,
    request_meta: StdMutex<Option<Value>>,
    has_write: bool,
    has_emit_audio: bool,
    writes: StdMutex<Vec<(Option<String>, String)>>,
    images: StdMutex<Vec<Vec<u8>>>,
    audios: StdMutex<Vec<String>>,
    rpc_calls: StdMutex<Vec<(String, Value)>>,
    rpc_handler: RpcHandler,
}

impl MockHost {
    fn new<F>(handler: F) -> Arc<Self>
    where
        F: Fn(&str, Value) -> Result<Value, CuaError> + Send + Sync + 'static,
    {
        Arc::new(Self {
            env: StdMutex::new(HashMap::new()),
            request_meta: StdMutex::new(None),
            has_write: true,
            has_emit_audio: false,
            writes: StdMutex::new(Vec::new()),
            images: StdMutex::new(Vec::new()),
            audios: StdMutex::new(Vec::new()),
            rpc_calls: StdMutex::new(Vec::new()),
            rpc_handler: Box::new(handler),
        })
    }

    fn set_env(&self, key: &str, val: &str) {
        self.env
            .lock()
            .unwrap()
            .insert(key.to_string(), val.to_string());
    }

    fn set_request_meta(&self, meta: Option<Value>) {
        *self.request_meta.lock().unwrap() = meta;
    }

    fn writes(&self) -> Vec<(Option<String>, String)> {
        self.writes.lock().unwrap().clone()
    }

    fn images(&self) -> Vec<Vec<u8>> {
        self.images.lock().unwrap().clone()
    }

    fn rpc_calls(&self) -> Vec<(String, Value)> {
        self.rpc_calls.lock().unwrap().clone()
    }
}

impl NodeReplHost for MockHost {
    fn env(&self) -> HashMap<String, String> {
        self.env.lock().unwrap().clone()
    }

    fn request_meta(&self) -> Option<Value> {
        self.request_meta.lock().unwrap().clone()
    }

    fn has_write(&self) -> bool {
        self.has_write
    }

    fn has_emit_audio(&self) -> bool {
        self.has_emit_audio
    }

    fn rpc<'a>(
        &'a self,
        service: &'a str,
        request: Value,
    ) -> BoxFuture<'a, Result<Value, CuaError>> {
        Box::pin(async move {
            self.rpc_calls
                .lock()
                .unwrap()
                .push((service.to_string(), request.clone()));
            (self.rpc_handler)(service, request)
        })
    }

    fn write<'a>(
        &'a self,
        text: String,
        item_id: Option<String>,
    ) -> BoxFuture<'a, Result<(), CuaError>> {
        Box::pin(async move {
            self.writes.lock().unwrap().push((item_id, text));
            Ok(())
        })
    }

    fn emit_image<'a>(&'a self, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), CuaError>> {
        Box::pin(async move {
            self.images.lock().unwrap().push(bytes);
            Ok(())
        })
    }

    fn emit_audio<'a>(&'a self, data_url: String) -> BoxFuture<'a, Result<(), CuaError>> {
        Box::pin(async move {
            self.audios.lock().unwrap().push(data_url);
            Ok(())
        })
    }
}

fn sample_window(id: u32, title: &str, modal: bool) -> Window {
    Window {
        id,
        app: "gedit".to_string(),
        title: Some(title.to_string()),
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        focused: true,
        window_type: Some("normal".to_string()),
        modal,
    }
}

fn png_data_url(raw: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
    format!("data:image/png;base64,{encoded}")
}

// ---------------------------------------------------------------------------
// 1. Embedded docs & DocumentationLoader
// ---------------------------------------------------------------------------

#[test]
fn all_14_embedded_docs_are_present() {
    let docs = [
        DOC_CORE_CUA_REPL_LINUX,
        DOC_CORE_CUA_REPL_MAC,
        DOC_CORE_CUA_REPL_WINDOWS,
        DOC_CORE_CUA_REPL_NO_CUA,
        DOC_CORE_NODE_REPL_LINUX,
        DOC_CORE_NODE_REPL_MAC,
        DOC_CORE_NODE_REPL_WINDOWS,
        DOC_CORE_NODE_REPL_NO_CUA,
        DOC_CONFIRMATIONS,
        DOC_AUDIO,
        DOC_BROWSER_WINDOWS,
        DOC_OTHER_BROWSER_APIS,
        DOC_WINDOWS_BACKGROUND,
        DOC_WINDOWS_FOREGROUND,
    ];
    for doc in docs {
        assert!(!doc.trim().is_empty());
    }
}

#[test]
fn documentation_loader_variant_and_browser_confirmations_flag() {
    let default_loader = DocumentationLoader::from_env(&HashMap::new());
    assert_eq!(default_loader.variant(), "core-cua-repl");
    assert!(default_loader.exclude_browser_confirmations());

    let mut env = HashMap::new();
    env.insert(
        "TINYSKY_ALT_INITIALIZE_DOCS".to_string(),
        "core-node-repl".to_string(),
    );
    let node_loader = DocumentationLoader::from_env(&env);
    assert_eq!(node_loader.variant(), "core-node-repl");
    assert!(!node_loader.exclude_browser_confirmations());
}

// ---------------------------------------------------------------------------
// 2. parse_tab_mention
// ---------------------------------------------------------------------------

#[test]
fn parse_tab_mention_valid_variants() {
    for user in ["browser", "chrome", "chrome-dev", "chrome-internal"] {
        let url = format!(
            "plugin://{user}@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=Hello%20World&url=https%3A%2F%2Fexample.com"
        );
        let parsed = parse_tab_mention(&url).expect("should parse valid mention");
        assert_eq!(parsed.user, user);
        assert_eq!(parsed.mention, "tab-v1");
        assert_eq!(parsed.source, TabMentionSource::Iab);
        assert_eq!(parsed.browser_id, "b1");
        assert_eq!(parsed.tab_id, "t1");
        assert_eq!(parsed.title, "Hello World");
        assert_eq!(parsed.url, "https://example.com");
    }

    // Trailing slash pathname and empty title/url are allowed
    let url = "plugin://chrome@openai-bundled/?mention=tab-v1&source=extension&browserId=b2&tabId=t9&title=&url=";
    let parsed = parse_tab_mention(url).expect("should allow slash path and empty title/url");
    assert_eq!(parsed.source, TabMentionSource::Extension);
    assert_eq!(parsed.title, "");
    assert_eq!(parsed.url, "");
}

#[test]
fn parse_tab_mention_rejects_invalid_grammar() {
    let invalid_cases = [
        // Wrong scheme
        "https://browser@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Disallowed user
        "plugin://firefox@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Password present
        "plugin://browser:secret@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Empty password separator
        "plugin://browser:@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Wrong host
        "plugin://browser@other-host?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Port present
        "plugin://browser@openai-bundled:443?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Non-root pathname
        "plugin://browser@openai-bundled/tabs?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Hash present
        "plugin://browser@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b#top",
        // Trailing hash
        "plugin://browser@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a&url=b#",
        // Duplicate query key
        "plugin://browser@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&tabId=t2&title=a&url=b",
        // Wrong mention version
        "plugin://browser@openai-bundled?mention=tab-v2&source=iab&browserId=b1&tabId=t1&title=a&url=b",
        // Invalid source
        "plugin://browser@openai-bundled?mention=tab-v1&source=cdp&browserId=b1&tabId=t1&title=a&url=b",
        // Empty browserId
        "plugin://browser@openai-bundled?mention=tab-v1&source=iab&browserId=&tabId=t1&title=a&url=b",
        // Empty tabId
        "plugin://browser@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=&title=a&url=b",
        // Missing title
        "plugin://browser@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&url=b",
        // Missing url
        "plugin://browser@openai-bundled?mention=tab-v1&source=iab&browserId=b1&tabId=t1&title=a",
    ];

    for case in invalid_cases {
        assert!(
            parse_tab_mention(case).is_err(),
            "expected error for invalid mention: {case}"
        );
    }
}

// ---------------------------------------------------------------------------
// 3. dot_captcha_confirmation_policy & 7-step precedence
// ---------------------------------------------------------------------------

#[test]
fn dot_captcha_policy_regex_and_branches() {
    let read_override = |key: &str| -> Option<String> {
        match key {
            "dot_captcha_on" => Some("CAPTCHA_ON_POLICY".to_string()),
            "dot_captcha_off" => Some("CAPTCHA_OFF_POLICY".to_string()),
            _ => None,
        }
    };
    let no_override = |_key: &str| -> Option<String> { None };

    let empty_env = HashMap::new();

    // Qualifying >= 6.2 sol/astra + aeon + captcha true
    for model in [
        "gpt-6.2-sol",
        "gpt-6.2-astra",
        "gpt-6.10-sol-2026-01",
        "gpt-7-sol",
        "gpt-7.0-astra-preview",
    ] {
        let meta = json!({
            "x-codex-turn-metadata": {
                "model": model,
                "product_sku": "aeon",
                "dot_tool_confirmation_captcha": "true"
            }
        });
        let res = dot_captcha_confirmation_policy(&empty_env, Some(&meta), read_override);
        assert_eq!(res.as_deref(), Some("CAPTCHA_ON_POLICY"), "model={model}");

        let default_res = dot_captcha_confirmation_policy(&empty_env, Some(&meta), no_override);
        assert_eq!(
            default_res.as_deref(),
            Some(DEFAULT_DOT_CAPTCHA_ON_POLICY),
            "default on policy for model={model}"
        );
    }

    // Captcha off branch (with override and default fallback)
    let meta_off = json!({
        "x-codex-turn-metadata": {
            "model": "gpt-6.2-sol",
            "product_sku": "aeon",
            "dot_tool_confirmation_captcha": "false"
        }
    });
    assert_eq!(
        dot_captcha_confirmation_policy(&empty_env, Some(&meta_off), read_override).as_deref(),
        Some("CAPTCHA_OFF_POLICY")
    );
    assert_eq!(
        dot_captcha_confirmation_policy(&empty_env, Some(&meta_off), no_override).as_deref(),
        Some(DEFAULT_DOT_CAPTCHA_OFF_POLICY)
    );

    // Training env returns Some("")
    let mut training_env = HashMap::new();
    training_env.insert("CUA_REPL_BROWSER_ENV".to_string(), "training".to_string());
    assert_eq!(
        dot_captcha_confirmation_policy(&training_env, Some(&meta_off), read_override).as_deref(),
        Some("")
    );

    // Non-matching versions or SKU
    for (model, sku) in [
        ("gpt-6.1-sol", "aeon"),
        ("gpt-6-sol", "aeon"),
        ("gpt-5.9-astra", "aeon"),
        ("gpt-6.2-solx", "aeon"),
        ("gpt-6.2-turbo", "aeon"),
        ("gpt-6.2-sol", "plus"),
    ] {
        let meta = json!({
            "x-codex-turn-metadata": {
                "model": model,
                "product_sku": sku,
                "dot_tool_confirmation_captcha": "true"
            }
        });
        assert_eq!(
            dot_captcha_confirmation_policy(&empty_env, Some(&meta), read_override),
            None,
            "expected None for model={model} sku={sku}"
        );
    }
}

#[test]
fn seven_step_confirmation_policy_precedence() {
    let loader = DocumentationLoader::new("core-cua-repl");

    let full_meta = json!({
        "x-codex-turn-metadata": {
            "model": "gpt-6.2-sol",
            "product_sku": "aeon",
            "dot_tool_confirmation_captcha": "true"
        },
        "openai/confirmation_policies": {
            "computer_use": "META_COMPUTER_USE_POLICY"
        }
    });

    // Step 1: orbit -> "" overrides everything
    let mut env = HashMap::new();
    env.insert("CUA_REPL_BROWSER_ENV".to_string(), "orbit".to_string());
    env.insert(
        "CUA_REPL_CONFIRMATION_POLICY_CONFIG".to_string(),
        json!({ "dot_captcha_on": "DOT_ON" }).to_string(),
    );
    assert_eq!(
        loader.resolve_confirmation_policy(&env, Some(&full_meta)),
        ""
    );

    // Step 2: CUA_REPL_OMIT_CONFIRMATION_POLICY[product_sku] === true -> ""
    env.remove("CUA_REPL_BROWSER_ENV");
    env.insert(
        "CUA_REPL_OMIT_CONFIRMATION_POLICY".to_string(),
        json!({ "aeon": true }).to_string(),
    );
    assert_eq!(
        loader.resolve_confirmation_policy(&env, Some(&full_meta)),
        ""
    );

    // Step 3 & 4: dot_captcha_confirmation_policy uses CUA_REPL_CONFIRMATION_POLICY_CONFIG override
    env.insert(
        "CUA_REPL_OMIT_CONFIRMATION_POLICY".to_string(),
        json!({ "aeon": false }).to_string(),
    );
    env.insert(
        "CUA_REPL_CONFIRMATION_POLICY_CONFIG".to_string(),
        json!({ "dot_captcha_on": "  DOT_ON_OVERRIDE  " }).to_string(),
    );
    assert_eq!(
        loader.resolve_confirmation_policy(&env, Some(&full_meta)),
        "  DOT_ON_OVERRIDE  "
    );

    // Oversized (> 20000 bytes) override is ignored, falling back to DEFAULT_DOT_CAPTCHA_ON_POLICY
    let huge = "x".repeat(MAX_CONFIRMATION_POLICY_BYTES + 1);
    env.insert(
        "CUA_REPL_CONFIRMATION_POLICY_CONFIG".to_string(),
        json!({ "dot_captcha_on": huge }).to_string(),
    );
    assert_eq!(
        loader.resolve_confirmation_policy(&env, Some(&full_meta)),
        DEFAULT_DOT_CAPTCHA_ON_POLICY
    );

    // Step 4 fallback to requestMeta["openai/confirmation_policies"]["computer_use"] when dot_captcha doesn't match
    env.remove("CUA_REPL_CONFIRMATION_POLICY_CONFIG");
    let meta_non_dot = json!({
        "x-codex-turn-metadata": {
            "model": "gpt-5-turbo",
            "product_sku": "pro"
        },
        "openai/confirmation_policies": {
            "computer_use": "META_COMPUTER_USE_POLICY"
        }
    });
    assert_eq!(
        loader.resolve_confirmation_policy(&env, Some(&meta_non_dot)),
        "META_COMPUTER_USE_POLICY"
    );

    // Step 6: training -> "" when unresolved
    let mut train_env = HashMap::new();
    train_env.insert("CUA_REPL_BROWSER_ENV".to_string(), "training".to_string());
    assert_eq!(loader.resolve_confirmation_policy(&train_env, None), "");

    // Step 7: default tinysky-alt-confirmations.md (verbatim, joined with single '\n')
    let default_policy = loader.resolve_confirmation_policy(&HashMap::new(), None);
    assert_eq!(default_policy, DOC_CONFIRMATIONS);

    let core_doc = loader.read_core(DocTarget::Linux, &HashMap::new(), None);
    assert_eq!(
        core_doc,
        format!("{DOC_CORE_CUA_REPL_LINUX}\n{DOC_CONFIRMATIONS}")
    );

    // core-node-repl does NOT append confirmation policy (exclude_browser_confirmations == false)
    let node_loader = DocumentationLoader::new("core-node-repl");
    assert_eq!(
        node_loader.read_core(DocTarget::Linux, &HashMap::new(), None),
        DOC_CORE_NODE_REPL_LINUX
    );

    // Windows background + audio ordering matches create_documentation.js + create_bootstrap_emitter.js
    let win_audio_loader = DocumentationLoader::new("core-cua-repl")
        .with_windows_mode(Some(WindowsDocMode::Background))
        .with_audio(true);
    assert_eq!(
        win_audio_loader.read_core(DocTarget::Windows, &HashMap::new(), None),
        format!(
            "{DOC_CORE_CUA_REPL_WINDOWS}\n{DOC_CONFIRMATIONS}\n{DOC_WINDOWS_BACKGROUND}\n{DOC_AUDIO}"
        )
    );
}

// ---------------------------------------------------------------------------
// 4. BootstrapEmitter order & same-turn dedupe
// ---------------------------------------------------------------------------

#[tokio::test]
async fn bootstrap_emitter_order_and_rewrite_dedupe() {
    let host = MockHost::new(|_, _| Ok(json!({})));
    host.set_request_meta(Some(json!({ "turn": 1 })));

    let loader = DocumentationLoader::new("core-cua-repl");
    let emitter = BootstrapEmitter::new(host.clone(), loader, DocTarget::Linux);
    emitter
        .register_browser_doc("chrome", "# Chrome Doc".to_string())
        .await;

    emitter
        .emit(Some(json!({ "apps": [], "browsers": [] })))
        .await
        .expect("emit should succeed");

    let item_ids: Vec<Option<String>> = host.writes().into_iter().map(|(id, _)| id).collect();
    assert_eq!(
        item_ids,
        vec![
            Some("cua.core".to_string()),
            Some("cua.browser.chrome".to_string()),
            Some("cua.state".to_string()),
        ]
    );

    // Same request_meta -> deduped (no writes)
    let rewritten = emitter
        .rewrite_documentation()
        .await
        .expect("rewrite should succeed");
    assert!(!rewritten);
    assert_eq!(host.writes().len(), 3);

    // New request_meta -> re-emits cua.core and cua.browser.chrome
    host.set_request_meta(Some(json!({ "turn": 2 })));
    let rewritten = emitter
        .rewrite_documentation()
        .await
        .expect("rewrite should succeed");
    assert!(rewritten);

    let item_ids: Vec<Option<String>> = host.writes().into_iter().map(|(id, _)| id).collect();
    assert_eq!(
        item_ids,
        vec![
            Some("cua.core".to_string()),
            Some("cua.browser.chrome".to_string()),
            Some("cua.state".to_string()),
            Some("cua.core".to_string()),
            Some("cua.browser.chrome".to_string()),
        ]
    );

    // Repeated call on same turn 2 -> deduped again
    assert!(!emitter.rewrite_documentation().await.unwrap());
    assert_eq!(host.writes().len(), 5);
}

// ---------------------------------------------------------------------------
// 5. Validation utilities
// ---------------------------------------------------------------------------

#[test]
fn validation_helpers_exact_messages() {
    assert_eq!(positive_pixels(120.5).unwrap(), 120.5);
    for bad in [0.0, -5.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            positive_pixels(bad).unwrap_err().to_string(),
            "pixels must be a positive finite number."
        );
    }

    assert_eq!(duration_seconds(0).unwrap(), 0.0);
    assert_eq!(duration_seconds(250).unwrap(), 0.25);
    assert_eq!(duration_seconds(30_000).unwrap(), 30.0);
    for bad in [-1, 30_001] {
        assert_eq!(
            duration_seconds(bad).unwrap_err().to_string(),
            "durationMs must be an integer from 0 to 30000 milliseconds."
        );
    }

    assert_eq!(one_screenshot::<u8>(vec![], 7).unwrap(), None);
    assert_eq!(one_screenshot(vec![42u8], 7).unwrap(), Some(42));
    assert_eq!(
        one_screenshot(vec![1u8, 2u8], 42).unwrap_err().to_string(),
        "Window 42 has multiple screenshot regions; a single screenshot is unavailable."
    );

    assert!(require_plain_text(None, "Linux").is_ok());
    assert!(require_plain_text(Some(PasteFormat::Text), "Linux").is_ok());
    assert_eq!(
        require_plain_text(Some(PasteFormat::Html), "Linux")
            .unwrap_err()
            .to_string(),
        "Linux paste supports only text format."
    );

    let data_url = png_data_url(b"hello-png");
    assert_eq!(screenshot_bytes(&data_url).unwrap(), b"hello-png");

    let tmp_path = std::env::temp_dir().join("cua_core_test_shot.bin");
    std::fs::write(&tmp_path, b"file-bytes").unwrap();
    let file_url = url::Url::from_file_path(&tmp_path).unwrap().to_string();
    assert_eq!(screenshot_bytes(&file_url).unwrap(), b"file-bytes");
    let _ = std::fs::remove_file(&tmp_path);
}

// ---------------------------------------------------------------------------
// 6. State helpers
// ---------------------------------------------------------------------------

#[test]
fn state_linux_apps_and_tab_dedupe_and_error_omission() {
    let apps = linux_apps_to_state(vec![
        ListAppsApp {
            id: "gedit".to_string(),
            name: "Text Editor".to_string(),
            windows: vec![sample_window(10, "Doc", false)],
        },
        ListAppsApp {
            id: "calc".to_string(),
            name: "Calculator".to_string(),
            windows: vec![],
        },
    ])
    .unwrap();

    assert_eq!(apps[0].id, "gedit");
    assert_eq!(apps[0].display_name, "Text Editor");
    assert!(apps[0].is_running);
    assert_eq!(apps[0].windows.len(), 1);
    assert!(!apps[1].is_running);

    let merged = merge_browser_tabs(
        vec![
            BrowserTabInfo {
                id: "t1".into(),
                browser_id: Some("chrome".into()),
                title: "User Title".into(),
                url: "https://user.example".into(),
                managed: false,
                active: None,
                window_id: None,
            },
            BrowserTabInfo {
                id: "t2".into(),
                browser_id: Some("chrome".into()),
                title: "User Only".into(),
                url: "https://u2.example".into(),
                managed: false,
                active: None,
                window_id: None,
            },
        ],
        vec![
            BrowserTabInfo {
                id: "t1".into(),
                browser_id: Some("chrome".into()),
                title: "Managed Title".into(),
                url: "https://managed.example".into(),
                managed: true,
                active: Some(true),
                window_id: None,
            },
            BrowserTabInfo {
                id: "t3".into(),
                browser_id: Some("chrome".into()),
                title: "Managed Only".into(),
                url: "https://m3.example".into(),
                managed: true,
                active: None,
                window_id: None,
            },
        ],
    );

    assert_eq!(merged.len(), 3);
    assert_eq!(merged[0].id, "t1");
    assert!(merged[0].managed);
    assert_eq!(merged[0].title, "Managed Title");
    assert_eq!(merged[1].id, "t2");
    assert!(!merged[1].managed);
    assert_eq!(merged[2].id, "t3");
    assert!(merged[2].managed);

    let clean_state = CuaState::default();
    let val = serde_json::to_value(&clean_state).unwrap();
    assert!(val.get("errors").is_none());

    let err_state = CuaState {
        errors: vec!["boom".into()],
        ..Default::default()
    };
    let err_val = serde_json::to_value(&err_state).unwrap();
    assert_eq!(err_val["errors"], json!(["boom"]));
}

// ---------------------------------------------------------------------------
// 7. LinuxApp, MacApp, WindowsApp
// ---------------------------------------------------------------------------

#[tokio::test]
async fn linux_app_observe_and_validation_errors() {
    let main_win = sample_window(10, "Editor", false);
    let modal_win = sample_window(11, "Save Dialog", true);
    let shot_url = png_data_url(b"PNGDATA");

    let host = MockHost::new(move |_service, req| {
        let method = req["method"].as_str().unwrap_or("");
        match method {
            "get_window_state" => {
                assert_eq!(req["args"][0]["follow_focused_modal"], json!(true));
                Ok(json!({
                    "window": main_win,
                    "focused_modal": modal_win,
                    "ax_tree": AccessibilityNode {
                        id: "e1".into(),
                        native_id: None,
                        role: "dialog".into(),
                        name: Some("Save".into()),
                        description: None,
                        value: None,
                        states: None,
                        actions: Some(vec!["click".into()]),
                        children: vec![],
                    },
                    "ax_tree_source": AxTreeSource::AtSpi,
                    "screenshots": [{
                        "filepath": "/tmp/s.png",
                        "data_url": shot_url,
                    }]
                }))
            }
            _ => Ok(json!({})),
        }
    });

    let app = LinuxApp::new(
        host.clone(),
        "gedit",
        Some(sample_window(10, "Editor", false)),
        None,
    );

    let observed = app
        .observe(LinuxObserveOptions::default())
        .await
        .expect("observe should succeed");
    assert!(observed.text.starts_with("Accessibility source: at_spi\n"));
    assert_eq!(app.current_window().await.unwrap().id, 11);
    assert_eq!(host.images(), vec![b"PNGDATA".to_vec()]);

    // Unavailable actions (exact bind_linux_app.js messages)
    assert_eq!(
        app.select_text(LinuxSelectTextOptions::default())
            .await
            .unwrap_err()
            .to_string(),
        "selectText is unavailable on Linux."
    );
    assert_eq!(
        app.set_value(LinuxSetValueOptions {
            element_id: Some("e1".into()),
            value: "x".into(),
        })
        .await
        .unwrap_err()
        .to_string(),
        "setValue is unavailable on Linux; use click, pressKey, and typeText."
    );

    // Click with duration or key requires window-relative coordinates (exact messages)
    assert_eq!(
        app.click(LinuxClickOptions {
            element_id: Some("e1".into()),
            duration: Some(100),
            ..Default::default()
        })
        .await
        .unwrap_err()
        .to_string(),
        "Linux timed clicks require window-relative coordinates."
    );
    assert_eq!(
        app.click(LinuxClickOptions {
            element_id: Some("e1".into()),
            key: Some("shift".into()),
            ..Default::default()
        })
        .await
        .unwrap_err()
        .to_string(),
        "Linux clicks with key require window-relative coordinates."
    );

    // Scroll rejects pages (exact message)
    assert_eq!(
        app.scroll(LinuxScrollOptions {
            direction: Direction::Down,
            pixels: None,
            pages: Some(1.0),
            x: None,
            y: None,
            element_id: None,
            key: None,
        })
        .await
        .unwrap_err()
        .to_string(),
        "Linux scroll accepts { pixels }, not pages."
    );

    // type_characters returns charactersSent
    let typed = app.type_characters("hello".into()).await.unwrap();
    assert_eq!(typed.characters_sent, 5);

    // paste rejects markdown, accepts text and calls type_text
    assert_eq!(
        app.paste("hi".into(), Some(PasteFormat::Md), None)
            .await
            .unwrap_err()
            .to_string(),
        "Linux paste supports only text format."
    );
    app.paste("hi".into(), Some(PasteFormat::Text), None)
        .await
        .unwrap();
    assert_eq!(
        host.rpc_calls().last().unwrap().1["method"],
        json!("type_text")
    );
}

#[tokio::test]
async fn mac_app_validations() {
    let host = MockHost::new(|_, _| Ok(json!({})));
    let app = MacApp::new(host.clone(), "com.apple.Notes", None);

    assert!(
        app.scroll(MacScrollOptions {
            direction: Direction::Down,
            pages: None,
            pixels: Some(100.0),
            element_index: None,
            x: None,
            y: None,
        })
        .await
        .is_err()
    );

    assert!(app.type_text("abc".into(), Some(3)).await.is_err());

    assert_eq!(
        app.click(MacClickOptions {
            duration_ms: Some(40_000),
            ..Default::default()
        })
        .await
        .unwrap_err()
        .to_string(),
        "durationMs must be an integer from 0 to 30000 milliseconds."
    );

    app.click(MacClickOptions {
        duration_ms: Some(500),
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(
        host.rpc_calls().last().unwrap().1["args"][0]["duration"],
        json!(0.5)
    );
}

#[tokio::test]
async fn windows_app_protocol_observations_captions_scroll_and_expiry() {
    assert_eq!(
        detect_window_protocol(&json!({ "app": "notepad", "id": 1234 })).unwrap(),
        WindowsProtocolVersion::Window2
    );
    assert_eq!(
        detect_window_protocol(&json!({ "app": "notepad", "id": "win-1", "owner": "p1" })).unwrap(),
        WindowsProtocolVersion::Window3
    );

    assert_eq!(windows_scroll_deltas(Direction::Up, 120.0).unwrap(), (0.0, -120.0));
    assert_eq!(windows_scroll_deltas(Direction::Down, 120.0).unwrap(), (0.0, 120.0));
    assert_eq!(windows_scroll_deltas(Direction::Left, 80.0).unwrap(), (-80.0, 0.0));
    assert_eq!(windows_scroll_deltas(Direction::Right, 80.0).unwrap(), (80.0, 0.0));

    let shot1 = png_data_url(b"IMG1");
    let shot2 = png_data_url(b"IMG2");
    let counter = Arc::new(StdMutex::new(0usize));
    let counter_clone = counter.clone();

    let host = MockHost::new(move |_svc, req| {
        if req["method"] == "get_window_state" {
            let mut n = counter_clone.lock().unwrap();
            *n += 1;
            if *n == 1 {
                // Multi-screenshot observation
                return Ok(json!({
                    "window": { "app": "notepad", "id": "w3-1", "owner": "procA" },
                    "accessibility": { "tree": "root" },
                    "screenshots": [
                        { "id": "s1", "url": shot1, "width": 800, "height": 600 },
                        { "id": "s2", "url": shot2, "width": 400, "height": 300 }
                    ]
                }));
            }
            // Identity changed on 2nd observe
            return Ok(json!({
                "window": { "app": "notepad", "id": "w3-1", "owner": "procB" },
                "accessibility": null,
                "screenshots": []
            }));
        }
        Ok(json!({}))
    });

    let app = WindowsApp::new(
        host.clone(),
        json!({ "app": "notepad", "id": "w3-1", "owner": "procA" }),
        None,
    )
    .unwrap();

    // emit: false rejected for screenshots
    assert_eq!(
        app.observe(WindowsObserveOptions {
            include_screenshot: Some(true),
            emit: Some(false),
            ..Default::default()
        })
        .await
        .unwrap_err()
        .to_string(),
        "Windows screenshots do not support emit: false."
    );

    // Multi-screenshot observe emits captions and both images
    app.observe(WindowsObserveOptions::default()).await.unwrap();
    assert_eq!(host.images(), vec![b"IMG1".to_vec(), b"IMG2".to_vec()]);
    assert!(
        host.writes()
            .iter()
            .any(|(_, text)| text.contains("Screenshot 1/2 (screenshotId: s1, 800x600)"))
    );
    assert!(
        host.writes()
            .iter()
            .any(|(_, text)| text.contains("Screenshot 2/2 (screenshotId: s2, 400x300)"))
    );

    // resolve_screenshot_id requires explicit id when multiple screenshots exist
    assert!(app.resolve_screenshot_id(None).await.is_err());
    assert_eq!(app.resolve_screenshot_id(Some("s2")).await.unwrap(), "s2");
    assert!(app.resolve_screenshot_id(Some("unknown")).await.is_err());

    // Identity change expires binding
    assert!(app.observe(WindowsObserveOptions::default()).await.is_err());
    assert!(app.is_expired().await);
    assert!(app.press_key("Return".into()).await.is_err());

    // Window3 windowChanged event expiry test
    let app2 = WindowsApp::new(
        host.clone(),
        json!({ "app": "notepad", "id": "w3-2", "owner": "procA" }),
        None,
    )
    .unwrap();
    let mut payload = serde_json::Map::new();
    payload.insert("id".into(), json!("w3-2"));
    payload.insert("closed".into(), json!(true));
    app2.handle_window_changed(&Win3WindowChangedEvent {
        event: "windowChanged".into(),
        window_protocol_version: 3,
        payload,
    })
    .await;
    assert!(app2.is_expired().await);
}

// ---------------------------------------------------------------------------
// 8. TinySkyAlt & BrowserApi
// ---------------------------------------------------------------------------

#[test]
fn enabled_surfaces_validation() {
    let empty = HashMap::new();
    assert_eq!(
        parse_enabled_surfaces(&empty).unwrap_err().to_string(),
        "CUA_REPL_ENABLED_SURFACES is required"
    );

    let mut bad = HashMap::new();
    bad.insert(
        "CUA_REPL_ENABLED_SURFACES".into(),
        "computer,invalid_surface".into(),
    );
    assert_eq!(
        parse_enabled_surfaces(&bad).unwrap_err().to_string(),
        "unknown CUA_REPL_ENABLED_SURFACES surface=invalid_surface"
    );

    let mut ok = HashMap::new();
    ok.insert("CUA_REPL_ENABLED_SURFACES".into(), "computer, browser".into());
    let parsed = parse_enabled_surfaces(&ok).unwrap();
    assert!(parsed.computer);
    assert!(parsed.browser);

    let mut blank = HashMap::new();
    blank.insert("CUA_REPL_ENABLED_SURFACES".into(), " , ".into());
    let parsed_blank = parse_enabled_surfaces(&blank).unwrap();
    assert!(!parsed_blank.computer);
    assert!(!parsed_blank.browser);
}

#[tokio::test]
async fn tinysky_alt_init_and_browser_api_claim_and_staleness() {
    let host = MockHost::new(|service, req| match service {
        "sky" => match req["type"].as_str() {
            Some("setup") => Ok(json!({
                "target": "linux",
                "methods": ["list_apps", "list_windows"]
            })),
            Some("execute") => Ok(json!([])),
            _ => Ok(json!({})),
        },
        "browser" => match req["type"].as_str() {
            Some("list_browsers") => Ok(json!([{
                "id": "chrome",
                "name": "Chrome",
                "doc": "# Chrome Browser Docs",
                "tabs": [
                    { "id": "t1", "browserId": "chrome", "title": "User Tab", "url": "https://example.com", "managed": false }
                ]
            }])),
            Some("list_tabs") => Ok(json!({
                "user": [
                    { "id": "t1", "browserId": "chrome", "title": "User Tab", "url": "https://example.com", "managed": false }
                ],
                "managed": []
            })),
            Some("claim_tab") => Ok(json!({
                "id": "t1",
                "browserId": "chrome",
                "title": "User Tab",
                "url": "https://example.com",
                "managed": true
            })),
            Some("create_tab") => Ok(json!({
                "id": "t-new",
                "browserId": "chrome",
                "title": "New Tab",
                "url": req.get("url").and_then(Value::as_str).unwrap_or("about:blank"),
                "managed": true
            })),
            _ => Ok(json!({})),
        },
        _ => Err(CuaError::Rpc("unknown service".into())),
    });
    host.set_env("CUA_REPL_ENABLED_SURFACES", "computer,browser");

    let alt = TinySkyAlt::init(host.clone()).await.expect("init should succeed");
    assert_eq!(alt.sky_target(), Some(SkyTarget::Linux));

    let item_ids: Vec<Option<String>> = host.writes().into_iter().map(|(id, _)| id).collect();
    assert_eq!(
        item_ids,
        vec![
            Some("cua.core".into()),
            Some("cua.browser.chrome".into()),
            Some("cua.state".into()),
        ]
    );

    // URL normalization
    assert_eq!(
        normalize_browser_url("example.com/docs").unwrap(),
        "https://example.com/docs"
    );

    let api = BrowserApi::new(host.clone(), None);
    let created = api
        .create_browser_tab(CreateBrowserTabOptions {
            browser_id: Some("chrome".into()),
            url: Some("openai.com".into()),
            window: Some("current".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(created.url, "https://openai.com/");

    // Claim unmanaged tab via mention
    let mention = "plugin://chrome@openai-bundled?mention=tab-v1&source=extension&browserId=chrome&tabId=t1&title=User%20Tab&url=https%3A%2F%2Fexample.com";
    let bound = api.get_tab_from_str(mention).await.unwrap();
    assert!(bound.managed);
    assert!(
        host.rpc_calls()
            .iter()
            .any(|(s, r)| s == "browser" && r["type"] == "claim_tab")
    );

    // Stale mention errors
    let stale = "plugin://chrome@openai-bundled?mention=tab-v1&source=extension&browserId=chrome&tabId=missing&title=Old&url=https%3A%2F%2Fold.example";
    assert!(api.get_tab_from_str(stale).await.is_err());

    // newtab special case
    let newtab = api.get_tab(TabSelector::NewTab).await.unwrap();
    assert_eq!(newtab.tab_id, "t-new");
}

// ---------------------------------------------------------------------------
// 9. TinySkyVisionOnly
// ---------------------------------------------------------------------------

#[tokio::test]
async fn vision_only_requires_linux_and_maps_type_text() {
    let mac_host = MockHost::new(|_, _| {
        Ok(json!({
            "target": "mac",
            "methods": []
        }))
    });
    assert!(TinySkyVisionOnly::init(mac_host).await.is_err());

    assert_eq!(
        encode_vision_type_text("Hi +!").unwrap(),
        vec!["shift+H", "i", "space", "plus", "!"]
    );
    assert!(encode_vision_type_text("hi\n").is_err());
    assert!(encode_vision_type_text("café").is_err());

    let linux_host = MockHost::new(|_, req| {
        if req["type"] == "setup" {
            return Ok(json!({ "target": "linux", "methods": ["press_key"] }));
        }
        Ok(json!({}))
    });
    let vision = TinySkyVisionOnly::init(linux_host.clone()).await.unwrap();
    vision.type_text("A +z").await.unwrap();

    let sent_keys: Vec<String> = linux_host
        .rpc_calls()
        .into_iter()
        .filter(|(_, r)| r["type"] == "execute" && r["method"] == "press_key")
        .map(|(_, r)| r["args"][0]["key"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(sent_keys, vec!["shift+A", "space", "plus", "z"]);

    // Non-ASCII rejects before emitting any key RPCs
    let before = linux_host.rpc_calls().len();
    assert!(vision.type_text("ok\tno").await.is_err());
    assert_eq!(linux_host.rpc_calls().len(), before);
}
