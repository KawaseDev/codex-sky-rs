use std::io::Cursor;
use std::sync::Arc;

use serde_json::{Value, json};
use sky_protocol::{Direction, MouseButton, PasteFormat, Win3WindowChangedEvent};

use crate::input::{
    RIGHT_DOUBLE_CLICK_ERROR, VK_CONTROL, VK_DOWN, VK_F1, VK_F20, VK_LEFT, VK_LWIN, VK_NEXT,
    VK_NUMPAD0, VK_NUMPAD9, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
    VirtualDesktopBounds, WindowsScreenshotSpace, build_cf_html, markdown_to_html, parse_key_chord,
    validate_click, validate_scroll_element_pages, validate_secondary_action,
};
use crate::overlay::{
    APPSHOT_WAVE_WAV, AUDIO_AVG_BYTES_PER_SEC, AUDIO_BITS_PER_SAMPLE, AUDIO_BLOCK_ALIGN,
    AUDIO_CHANNELS, AUDIO_SAMPLE_RATE, CursorPathSegment, EX_STYLE_DCOMP_OVERLAY,
    EX_STYLE_LAYERED_OVERLAY, EX_STYLE_WINDOW_CURSOR, OverlayConfig, STYLE_POPUP,
    VIRTUAL_CURSOR_PATH, WDA_EXCLUDEFROMCAPTURE, encode_pcm_wav_24khz_stereo_i16,
    scaled_virtual_cursor_path, validate_audio_duration_ms,
};
use crate::policy::{
    filetime_to_iso8601, is_blocked_app, parse_user_assist_entry, rot13_decode,
};
use crate::protocol::{
    BoundedStdoutQueue, DESKTOP_GEOMETRY_CHANGED_ERROR, DESKTOP_SCREENSHOT_REQUIRED_ERROR,
    ESCAPE_INTERRUPT_ERROR_MESSAGE, EXIT_CODE_ESCAPE_INTERRUPT, MAX_STDIN_LINE_BYTES,
    MAX_WINDOW_CHANGED_EVENT_BYTES, META_APPROVED_APP_KEY, NATIVE_PIPE_MAX_RX_BYTES,
    NATIVE_PIPE_MAX_TX_BYTES, ProtocolConfig, WindowsProtocolServer, handle_native_pipe_exchange,
    has_interrupt_marker, interrupt_marker_path, read_native_pipe_frame, run_ndjson_loop,
    serialize_window_changed_event, write_native_pipe_frame,
};
use crate::uia::{
    AccessibilityTreeTransformation, CHILD_LIMIT, MAX_DEPTH, TruncationNotice, UiaNode,
    UiaSnapshot, WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED, WindowsAccessibilityTreeRevision,
    format_accessibility_tree, traverse_uia_tree,
};
use crate::windows_native::{DesktopGeometry, MockWindowsBackend, RecordedAction};

fn test_server(
    full_desktop: bool,
    require_approval: bool,
) -> (
    tempfile::TempDir,
    Arc<MockWindowsBackend>,
    WindowsProtocolServer,
) {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(MockWindowsBackend::new());
    let config = ProtocolConfig {
        full_desktop_enabled: full_desktop,
        codex_home: dir.path().to_path_buf(),
        session_id: "sess/alpha:1".to_string(),
        turn_id: "turn/beta:2".to_string(),
        uia_page_max_chars: 48_000,
        require_approval,
    };
    let server = WindowsProtocolServer::new(backend.clone(), config);
    (dir, backend, server)
}

#[test]
fn window2_ndjson_dispatch_click_scroll_validation_and_disabled_error() {
    let (_dir, backend, mut server) = test_server(false, false);

    // list_windows in Window2 mode (window_protocol_version omitted) returns integer id
    let list_out = server.handle_ndjson_line(r#"{"id":1,"method":"list_windows","params":{}}"#);
    assert_eq!(list_out.response["ok"], true);
    let win = &list_out.response["result"][0];
    assert_eq!(win["id"], json!(65536));
    assert_eq!(win["app"], "notepad.exe");

    // click_element succeeds on enabled element 3
    let click_ok = server.handle_ndjson_line(
        r#"{"id":2,"method":"click_element","params":{"window":{"id":65536},"element_id":3}}"#,
    );
    assert_eq!(click_ok.response["ok"], true);

    // click_element fails on disabled element 4 with WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED
    let click_dis = server.handle_ndjson_line(
        r#"{"id":3,"method":"click_element","params":{"window":{"id":65536},"element_id":4}}"#,
    );
    assert_eq!(click_dis.response["ok"], false);
    assert!(
        click_dis.response["error"]
            .as_str()
            .unwrap()
            .contains(WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED)
    );

    // Right double click rejected with exact canonical string
    let right_dbl = server.handle_ndjson_line(
        r#"{"id":4,"method":"click","params":{"window":{"id":65536},"x":10,"y":10,"mouse_button":"right","click_count":2}}"#,
    );
    assert_eq!(right_dbl.response["ok"], false);
    assert_eq!(right_dbl.response["error"], RIGHT_DOUBLE_CLICK_ERROR);

    // scroll_element validates pages in (0, 10]
    let scroll_ok = server.handle_ndjson_line(
        r#"{"id":5,"method":"scroll_element","params":{"window":{"id":65536},"element_id":2,"direction":"down","pages":2.5}}"#,
    );
    assert_eq!(scroll_ok.response["ok"], true);

    let scroll_bad = server.handle_ndjson_line(
        r#"{"id":6,"method":"scroll_element","params":{"window":{"id":65536},"element_id":2,"direction":"down","pages":10.5}}"#,
    );
    assert_eq!(scroll_bad.response["ok"], false);

    // Window2 paste rejects rich md format
    let paste_md = server.handle_ndjson_line(
        r#"{"id":7,"method":"paste","params":{"window":{"id":65536},"text":"**hi**","format":"md"}}"#,
    );
    assert_eq!(paste_md.response["ok"], false);

    // Secondary action validation
    let sec_ok = server.handle_ndjson_line(
        r#"{"id":8,"method":"perform_secondary_action","params":{"window":{"id":65536},"element_id":3,"action":"Scroll Into View"}}"#,
    );
    assert_eq!(sec_ok.response["ok"], true);
    let sec_bad = server.handle_ndjson_line(
        r#"{"id":9,"method":"perform_secondary_action","params":{"window":{"id":65536},"element_id":3,"action":"Explode"}}"#,
    );
    assert_eq!(sec_bad.response["ok"], false);

    assert!(backend.recorded_actions().iter().any(|a| matches!(
        a,
        RecordedAction::ScrollElement {
            hwnd: 65536,
            element_id: 2,
            direction: Direction::Down,
            ..
        }
    )));
}

#[test]
fn window3_service_info_window_changed_move_paste_and_select_text() {
    let (_dir, backend, mut server) = test_server(false, false);

    // service_info includes standard + conditional computer_audio_v1 (and excludes full_desktop_* when disabled)
    let info = server.handle_ndjson_line(
        r#"{"id":1,"method":"service_info","window_protocol_version":1,"params":{}}"#,
    );
    assert_eq!(info.response["ok"], true);
    assert_eq!(info.response["result"]["protocolVersion"], 1);
    let caps: Vec<&str> = info.response["result"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(caps.contains(&"window3_v1"));
    assert!(caps.contains(&"windows_appshots_v1"));
    assert!(caps.contains(&"windows_appshots_v2"));
    assert!(caps.contains(&"windows_capture_border_access_v1"));
    assert!(caps.contains(&"computer_audio_v1"));
    assert!(!caps.contains(&"full_desktop_pointer_v1"));

    // Disable audio -> computer_audio_v1 disappears
    backend.set_audio_supported(false);
    let info2 = server.handle_ndjson_line(r#"{"id":2,"method":"service_info","params":{}}"#);
    let caps2: Vec<&str> = info2.response["result"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(!caps2.contains(&"computer_audio_v1"));

    // Window3 list_windows uses decimal-string HWND id
    let list = server.handle_ndjson_line(
        r#"{"id":3,"method":"list_windows","window_protocol_version":1,"params":{}}"#,
    );
    assert_eq!(list.response["result"][0]["id"], "65536");
    assert_eq!(list.response["result"][0]["owner"], "owner-notepad-4242");

    // activate_window emits windowChanged event
    let act = server.handle_ndjson_line(
        r#"{"id":4,"method":"activate_window","window_protocol_version":1,"params":{"window":{"id":"65536"}}}"#,
    );
    assert_eq!(act.response["ok"], true);
    assert_eq!(act.events.len(), 1);
    assert_eq!(act.events[0].event, "windowChanged");
    assert_eq!(act.events[0].window_protocol_version, 1);
    assert_eq!(act.events[0].payload["id"], "65536");

    // get_window_state returns screenshot_id used by Window3 move
    let state = server.handle_ndjson_line(
        r#"{"id":5,"method":"get_window_state","window_protocol_version":1,"params":{"window":{"id":"65536"}}}"#,
    );
    assert_eq!(state.response["ok"], true);
    let shot_id = state.response["result"]["screenshots"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Window3 move without screenshot_id fails
    let bad_move = server.handle_ndjson_line(
        r#"{"id":6,"method":"move","window_protocol_version":1,"params":{"window":{"id":"65536"},"x":50,"y":40}}"#,
    );
    assert_eq!(bad_move.response["ok"], false);

    // Window3 move with valid screenshot_id succeeds and maps to physical coords (100+50, 80+40)
    let ok_move = server.handle_ndjson_line(&format!(
        r#"{{"id":7,"method":"move","window_protocol_version":1,"params":{{"window":{{"id":"65536"}},"screenshot_id":"{shot_id}","x":50,"y":40}}}}"#
    ));
    assert_eq!(ok_move.response["ok"], true);
    assert_eq!(ok_move.response["result"]["physicalX"], 150);
    assert_eq!(ok_move.response["result"]["physicalY"], 120);

    // Window3 paste with format: "md" generates CF_HTML
    let paste = server.handle_ndjson_line(
        r##"{"id":8,"method":"paste","window_protocol_version":1,"params":{"window":{"id":"65536"},"text":"# Title\n\n**Bold**","format":"md"}}"##,
    );
    assert_eq!(paste.response["ok"], true);
    let actions = backend.recorded_actions();
    let paste_action = actions.iter().rev().find(|a| matches!(a, RecordedAction::Paste { .. })).unwrap();
    match paste_action {
        RecordedAction::Paste {
            format,
            cf_html: Some(cf),
            ..
        } => {
            assert_eq!(*format, PasteFormat::Md);
            assert!(cf.contains("Version:1.0\r\n"));
            assert!(cf.contains("<h1>Title</h1>"));
            assert!(cf.contains("<strong>Bold</strong>"));
        }
        other => panic!("unexpected paste action: {other:?}"),
    }

    // Window3 select_text
    let sel = server.handle_ndjson_line(
        r#"{"id":9,"method":"select_text","window_protocol_version":1,"params":{"window":{"id":"65536"},"element_id":2,"start":0,"end":5}}"#,
    );
    assert_eq!(sel.response["ok"], true);

    // Capture border access & diagnostic_state & end_turn
    let cba1 = server.handle_ndjson_line(r#"{"id":10,"method":"get_capture_border_access","params":{}}"#);
    assert_eq!(cba1.response["result"]["granted"], false);
    let cba2 = server.handle_ndjson_line(r#"{"id":11,"method":"request_capture_border_access","params":{}}"#);
    assert_eq!(cba2.response["result"]["granted"], true);
    let et = server.handle_ndjson_line(r#"{"id":12,"method":"end_turn","params":{}}"#);
    assert_eq!(et.response["result"]["turnCount"], 1);
    let diag = server.handle_ndjson_line(r#"{"id":13,"method":"diagnostic_state","params":{}}"#);
    assert_eq!(diag.response["result"]["turnCount"], 1);
}

#[test]
fn full_desktop_lifecycle_guards_drags_cancel_close_and_escape_interrupt() {
    let (dir, backend, mut server) = test_server(true, false);

    // service_info advertises full_desktop_* capabilities
    let info = server.handle_ndjson_line(r#"{"id":1,"method":"service_info","params":{}}"#);
    let caps: Vec<&str> = info.response["result"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(caps.contains(&"full_desktop_pointer_v1"));
    assert!(caps.contains(&"full_desktop_timing_v1"));
    assert!(caps.contains(&"full_desktop_timing_v2"));

    // Guard before screenshot
    let pre_click = server.handle_ndjson_line(
        r#"{"id":2,"method":"desktop_click","params":{"x":100,"y":200}}"#,
    );
    assert_eq!(pre_click.response["ok"], false);
    assert_eq!(pre_click.response["error"], DESKTOP_SCREENSHOT_REQUIRED_ERROR);

    // Take desktop screenshot
    let shot = server.handle_ndjson_line(
        r#"{"id":3,"method":"desktop_get_screenshot","params":{"operation_id":"op-shot"}}"#,
    );
    assert_eq!(shot.response["ok"], true);
    assert_eq!(shot.response["result"]["operation_id"], "op-shot");

    // mouse_down tracks drag_id + operation_id, move updates it, cancel releases it
    let down = server.handle_ndjson_line(
        r#"{"id":4,"method":"desktop_mouse_down","params":{"x":300,"y":400,"operation_id":"op-drag-1","drag_id":"drag-1"}}"#,
    );
    assert_eq!(down.response["ok"], true);
    assert_eq!(down.response["result"]["drag_id"], "drag-1");

    let mv = server.handle_ndjson_line(
        r#"{"id":5,"method":"desktop_move","params":{"x":350,"y":450,"drag_id":"drag-1"}}"#,
    );
    assert_eq!(mv.response["ok"], true);

    let cancel = server.handle_ndjson_line(
        r#"{"id":6,"method":"desktop_cancel","params":{"drag_id":"drag-1"}}"#,
    );
    assert_eq!(cancel.response["ok"], true);
    assert_eq!(cancel.response["result"]["cancelled_drags"], json!(["drag-1"]));
    assert!(
        backend
            .recorded_actions()
            .iter()
            .any(|a| matches!(a, RecordedAction::MouseUp { phys_x: 350, phys_y: 450, .. }))
    );

    // Geometry change invalidates screenshot with exact error
    backend.set_desktop_geometry(DesktopGeometry {
        virtual_bounds: VirtualDesktopBounds {
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
        },
        primary_width: 2560,
        primary_height: 1440,
        dpi_scale_percent: 125,
        monitor_count: 1,
    });
    let stale_click = server.handle_ndjson_line(
        r#"{"id":7,"method":"desktop_click","params":{"x":100,"y":100}}"#,
    );
    assert_eq!(stale_click.response["ok"], false);
    assert_eq!(stale_click.response["error"], DESKTOP_GEOMETRY_CHANGED_ERROR);

    // Re-capture and close resets state
    let shot2 = server.handle_ndjson_line(r#"{"id":8,"method":"desktop_get_screenshot","params":{}}"#);
    assert_eq!(shot2.response["ok"], true);
    let closed = server.handle_ndjson_line(r#"{"id":9,"method":"desktop_close","params":{}}"#);
    assert_eq!(closed.response["result"]["closed"], true);
    let after_close = server.handle_ndjson_line(
        r#"{"id":10,"method":"desktop_click","params":{"x":10,"y":10}}"#,
    );
    assert_eq!(after_close.response["error"], DESKTOP_SCREENSHOT_REQUIRED_ERROR);

    // Trigger physical Escape interrupt -> exit code 130 + canonical error + marker file persisted
    backend.trigger_escape_interrupt();
    let esc = server.handle_ndjson_line(r#"{"id":11,"method":"desktop_get_screenshot","params":{}}"#);
    assert_eq!(esc.response["ok"], false);
    assert_eq!(esc.response["error"], ESCAPE_INTERRUPT_ERROR_MESSAGE);
    assert_eq!(esc.exit_code, Some(EXIT_CODE_ESCAPE_INTERRUPT));
    assert!(esc.should_close);

    assert!(has_interrupt_marker(dir.path(), "sess/alpha:1", "turn/beta:2"));
    let expected_marker = interrupt_marker_path(dir.path(), "sess/alpha:1", "turn/beta:2");
    assert_eq!(
        expected_marker,
        dir.path()
            .join("cache")
            .join("computer-use")
            .join("interrupts")
            .join("sess_alpha_1")
            .join("turn_beta_2")
    );
}

#[test]
fn approval_request_challenge_and_retry_with_meta_header_plus_blocklist() {
    let (_dir, _backend, mut server) = test_server(false, true);

    // First call triggers approvalRequest challenge
    let challenge = server.handle_ndjson_line(
        r#"{"id":1,"method":"get_window_state","window_protocol_version":1,"params":{"window":{"id":"65536"}}}"#,
    );
    assert_eq!(challenge.response["ok"], false);
    assert!(challenge.response["error"].as_str().is_some());
    assert_eq!(challenge.response["approvalRequest"]["app"], "notepad.exe");
    assert_eq!(challenge.response["approvalRequest"]["displayName"], "Notepad");
    assert_eq!(
        challenge.response["approvalRequest"]["allowPersistentApproval"],
        true
    );

    // Retry with meta["x-oai-cua-approved-app"] succeeds
    let retry_req = json!({
        "id": 2,
        "method": "get_window_state",
        "window_protocol_version": 1,
        "params": { "window": { "id": "65536" } },
        "meta": { META_APPROVED_APP_KEY: "notepad.exe" }
    });
    let retry = server.handle_ndjson_line(&retry_req.to_string());
    assert_eq!(retry.response["ok"], true);

    // Subsequent call without meta stays approved for the session
    let follow_up = server.handle_ndjson_line(
        r#"{"id":3,"method":"get_window_state","window_protocol_version":1,"params":{"window":{"id":"65536"}}}"#,
    );
    assert_eq!(follow_up.response["ok"], true);

    // Exact Windows shell hosts, terminals, password managers, AV/EDR are blocked
    for blocked in [
        "StartMenuExperienceHost",
        "ShellExperienceHost",
        "SearchHost",
        "LockApp",
        "TextInputHost",
        "Consent.exe",
        "Winlogon.exe",
        "LogonUI.exe",
        r"C:\Windows\System32\consent.exe",
        "1Password.exe",
        "WindowsTerminal.exe",
        "MsMpEng.exe",
    ] {
        assert!(is_blocked_app(blocked), "expected {blocked} to be blocked");
    }
    assert!(!is_blocked_app("notepad.exe"));

    // Launch of blocked app fails even with approval meta
    let launch_blocked = server.handle_ndjson_line(&json!({
        "id": 4,
        "method": "launch_app",
        "params": { "app": "Consent.exe" },
        "meta": { META_APPROVED_APP_KEY: "Consent.exe" }
    }).to_string());
    assert_eq!(launch_blocked.response["ok"], false);
    assert!(launch_blocked.response.get("approvalRequest").is_none());
}

#[test]
fn cf_html_byte_offsets_and_markdown_conversion() {
    let fragment = "<p>Hello — 世界!</p>";
    let cf = build_cf_html(fragment);

    let parse_offset = |key: &str| -> usize {
        cf.lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap()
            .parse::<usize>()
            .unwrap()
    };

    let start_html = parse_offset("StartHTML:");
    let end_html = parse_offset("EndHTML:");
    let start_frag = parse_offset("StartFragment:");
    let end_frag = parse_offset("EndFragment:");

    let bytes = cf.as_bytes();
    assert_eq!(end_html, bytes.len());
    assert_eq!(
        std::str::from_utf8(&bytes[start_html..end_html]).unwrap(),
        format!("<html><body><!--StartFragment-->{fragment}<!--EndFragment--></body></html>")
    );
    assert_eq!(
        std::str::from_utf8(&bytes[start_frag..end_frag]).unwrap(),
        fragment
    );

    let md_html = markdown_to_html("# Heading\n\n- item *one*\n- item `two`");
    assert_eq!(
        md_html,
        "<h1>Heading</h1><ul><li>item <em>one</em></li><li>item <code>two</code></li></ul>"
    );
}

#[test]
fn dpi_coordinate_mapping_and_virtual_desktop_normalization() {
    // 150% DPI screenshot (800x600 image representing 1200x900 physical window at (-1920, 0))
    let space = WindowsScreenshotSpace::new("shot-1", 800, 600, -1920, 0, 1200, 900, 1.5);
    let desktop = VirtualDesktopBounds {
        left: -1920,
        top: 0,
        width: 3840,
        height: 1080,
    };

    // Out-of-bounds rejected
    assert!(space.map_to_physical(-1.0, 10.0).is_err());
    assert!(space.map_to_physical(801.0, 10.0).is_err());
    assert!(space.map_to_physical(f64::NAN, 10.0).is_err());

    // Top-left corner of left monitor maps to virtual desktop (0, 0)
    assert_eq!(space.map_to_physical(0.0, 0.0).unwrap(), (-1920, 0));
    assert_eq!(
        space.map_to_virtual_desktop(0.0, 0.0, desktop).unwrap(),
        (0, 0)
    );

    // Bottom-right corner of entire virtual desktop maps to (65535, 65535)
    assert_eq!(
        WindowsScreenshotSpace::normalize_to_virtual_desktop(1919, 1079, desktop).unwrap(),
        (65535, 65535)
    );

    // Scaled midpoint inside screenshot
    assert_eq!(space.map_to_physical(400.0, 300.0).unwrap(), (-1320, 450));
}

#[test]
fn key_chord_parser_x11_and_windows_aliases() {
    let c1 = parse_key_chord("Control + Shift + Prior").unwrap();
    assert_eq!(c1.modifiers, vec![VK_CONTROL, VK_SHIFT]);
    assert_eq!(c1.key, VK_PRIOR);

    let c2 = parse_key_chord("SUPER+Return").unwrap();
    assert_eq!(c2.modifiers, vec![VK_LWIN]);
    assert_eq!(c2.key, VK_RETURN);

    assert_eq!(parse_key_chord("Linefeed").unwrap().key, VK_RETURN);
    assert_eq!(parse_key_chord("Next").unwrap().key, VK_NEXT);
    assert_eq!(parse_key_chord("Page_Down").unwrap().key, VK_NEXT);
    assert_eq!(parse_key_chord("ArrowUp").unwrap().key, VK_UP);
    assert_eq!(parse_key_chord("ArrowDown").unwrap().key, VK_DOWN);
    assert_eq!(parse_key_chord("ArrowLeft").unwrap().key, VK_LEFT);
    assert_eq!(parse_key_chord("ArrowRight").unwrap().key, VK_RIGHT);
    assert_eq!(parse_key_chord("KP_0").unwrap().key, VK_NUMPAD0);
    assert_eq!(parse_key_chord("NUMPAD_9").unwrap().key, VK_NUMPAD9);
    assert_eq!(parse_key_chord("F1").unwrap().key, VK_F1);
    assert_eq!(parse_key_chord("F20").unwrap().key, VK_F20);

    // Literal `+` chord
    let plus = parse_key_chord("Ctrl++").unwrap();
    assert_eq!(plus.key, VK_OEM_PLUS);
    assert!(plus.modifiers.contains(&VK_CONTROL));
    assert!(plus.modifiers.contains(&VK_SHIFT));

    assert!(parse_key_chord("").is_err());
    assert!(parse_key_chord("NotARealKey").is_err());

    assert_eq!(
        validate_click(MouseButton::Right, 2).unwrap_err(),
        RIGHT_DOUBLE_CLICK_ERROR
    );
    assert!(validate_scroll_element_pages(10.0).is_ok());
    assert!(validate_scroll_element_pages(0.0).is_err());
    assert_eq!(validate_secondary_action("raise").unwrap(), "Raise");
}

#[test]
fn uia_traversal_limits_11_stage_pipeline_diffing_and_pagination() {
    // 1) max_depth = 200
    let mut deep = UiaNode::new(999, "Text").with_name("leaf");
    for d in (0..=(MAX_DEPTH + 2)).rev() {
        deep = UiaNode::new(d as u64, "Group").with_children(vec![deep]);
    }
    let traversed_deep = traverse_uia_tree(&deep);
    let mut cur = &traversed_deep;
    let mut depth = 0;
    while !cur.children.is_empty() {
        cur = &cur.children[0];
        depth += 1;
    }
    assert_eq!(depth, MAX_DEPTH);
    assert_eq!(cur.truncation, Some(TruncationNotice::MaxDepth { omitted: 1 }));
    assert_eq!(
        cur.truncation.as_ref().unwrap().to_string(),
        "(truncated: max_depth, omitted 1 children)"
    );

    // 2) child_limit = 100
    let many_children: Vec<UiaNode> = (1..=120)
        .map(|i| UiaNode::new(i, "Button").with_name(format!("Btn {i}")))
        .collect();
    let wide = UiaNode::new(0, "Window").with_children(many_children);
    let traversed_wide = traverse_uia_tree(&wide);
    assert_eq!(traversed_wide.children.len(), CHILD_LIMIT);
    assert_eq!(
        traversed_wide.truncation,
        Some(TruncationNotice::ChildLimit { omitted: 20 })
    );
    assert_eq!(
        traversed_wide.truncation.as_ref().unwrap().to_string(),
        "(truncated: child_limit, omitted 20 children)"
    );

    // 3) cycle detection via repeated runtime_id
    let cyclic_child = UiaNode::new(2, "Group")
        .with_runtime_id("rt-root")
        .with_children(vec![UiaNode::new(3, "Text").with_name("inside")]);
    let cyclic_root = UiaNode::new(1, "Window")
        .with_runtime_id("rt-root")
        .with_children(vec![cyclic_child]);
    let traversed_cycle = traverse_uia_tree(&cyclic_root);
    assert!(traversed_cycle.children.is_empty());
    assert_eq!(
        traversed_cycle.truncation,
        Some(TruncationNotice::Cycle { omitted: 1 })
    );

    // 4) 11-stage AccessibilityTreeTransformation pipeline
    let mut btn = UiaNode::new(10, "  Button  ")
        .with_name("  Save  ")
        .with_description("Save"); // redundant description -> removed
    btn.actions = vec!["Click".into(), "BogusAction".into()];
    btn.secondary_actions = vec!["Raise".into(), "Raise".into(), "Click".into(), "Collapse".into()];

    let mut disabled_empty = UiaNode::new(11, "Button");
    disabled_empty.enabled = false; // pruned

    let empty_wrapper = UiaNode::new(12, "Group"); // pruned
    let single_wrapper = UiaNode::new(13, "Group").with_children(vec![btn]); // unwrapped

    let list_item = UiaNode::new(14, "ListItem").with_children(vec![
        UiaNode::new(15, "Text").with_name("Inbox"),
        UiaNode::new(16, "Text").with_name("3 unread"),
    ]);

    let sibling_texts = UiaNode::new(17, "Pane")
        .with_name("Status Bar")
        .with_children(vec![
            UiaNode::new(18, "Text").with_name("Status Bar"), // repetitive parent name -> dropped
            UiaNode::new(19, "Text").with_name("Line 1"),
            UiaNode::new(20, "Text").with_name("Line 1"), // repetitive duplicate -> dropped
            UiaNode::new(21, "Text").with_name("Col 5"),  // merged with Line 1 -> "Line 1 Col 5"
        ]);

    let raw_root = UiaNode::new(1, "Window")
        .with_name("Demo")
        .with_children(vec![disabled_empty, empty_wrapper, single_wrapper, list_item, sibling_texts]);

    let transformed = AccessibilityTreeTransformation::new().transform(raw_root);
    assert_eq!(transformed.children.len(), 3);
    assert_eq!(transformed.children[0].role, "Button");
    assert_eq!(transformed.children[0].name.as_deref(), Some("Save"));
    assert_eq!(transformed.children[0].description, None);
    assert_eq!(transformed.children[0].actions, vec!["Click"]);
    assert_eq!(transformed.children[0].secondary_actions, vec!["Raise", "Collapse"]);
    assert_eq!(transformed.children[1].role, "ListItem");
    assert_eq!(transformed.children[1].name.as_deref(), Some("Inbox 3 unread"));
    assert!(transformed.children[1].children.is_empty());
    assert_eq!(transformed.children[2].children.len(), 1);
    assert_eq!(
        transformed.children[2].children[0].name.as_deref(),
        Some("Line 1 Col 5")
    );

    // 5) Diffing & Pagination
    let snap1 = UiaSnapshot {
        window_title: "Demo".to_string(),
        app: "demo.exe".to_string(),
        root: transformed.clone(),
        selected_text: Some("abc".to_string()),
        document_text: None,
    };
    let formatted = format_accessibility_tree(&snap1).render_all();
    assert!(formatted.starts_with("Window: \"Demo\", App: demo.exe\n"));
    assert!(formatted.contains("Selected text: abc"));

    let mut rev = WindowsAccessibilityTreeRevision::new();
    let r1 = rev.render(&snap1, false, 48_000, false);
    assert!(!r1.unchanged);
    assert!(!r1.truncated);

    // Unchanged second call
    let r2 = rev.render(&snap1, false, 48_000, false);
    assert!(r2.unchanged);
    assert_eq!(
        r2.text,
        "There has been no change in the accessibility tree for Window: \"Demo\""
    );

    // Modified node + removed node
    let mut mod_root = transformed.clone();
    mod_root.children[0].name = Some("Save As".to_string());
    let removed_id = mod_root.children.pop().unwrap().id;
    let snap2 = UiaSnapshot {
        window_title: "Demo".to_string(),
        app: "demo.exe".to_string(),
        root: mod_root,
        selected_text: Some("abc".to_string()),
        document_text: None,
    };
    let r3 = rev.render(&snap2, false, 48_000, false);
    assert!(!r3.unchanged);
    assert!(r3.text.contains("~ Button \"Save As\" ID: 10"));
    assert!(r3.text.contains("Removed element IDs:"));
    assert!(r3.removed_ids.contains(&removed_id));

    // Pagination with tight max_chars
    let mut page_rev = WindowsAccessibilityTreeRevision::new();
    let p1 = page_rev.render(&snap1, true, 120, false);
    assert!(p1.truncated);
    assert!(p1.remaining_elements > 0);
    assert!(p1.text.contains(
        "additional elements remain; call get_window_state with include_text=true and include_screenshot=false to retrieve the next page]"
    ));
    let p2 = page_rev.render(&snap1, true, 10_000, true);
    assert!(!p2.truncated);
    assert_eq!(p2.remaining_elements, 0);
}

#[test]
fn user_assist_rot13_and_filetime_conversion() {
    assert_eq!(
        rot13_decode(r"P:\Jvaqbjf\Flfgrz32\abgrcnq.rkr"),
        r"C:\Windows\System32\notepad.exe"
    );
    assert_eq!(
        filetime_to_iso8601(116_444_736_000_000_000).as_deref(),
        Some("1970-01-01T00:00:00Z")
    );
    // 2024-02-29T12:34:56Z = unix 1709210096
    let ft_leap = 116_444_736_000_000_000u64 + 1_709_210_096u64 * 10_000_000;
    assert_eq!(
        filetime_to_iso8601(ft_leap).as_deref(),
        Some("2024-02-29T12:34:56Z")
    );
    assert_eq!(filetime_to_iso8601(0), None);
    assert_eq!(filetime_to_iso8601(100), None);

    // 72-byte UserAssist binary blob
    let mut blob = vec![0u8; 72];
    blob[4..8].copy_from_slice(&7u32.to_le_bytes()); // run_count
    blob[8..12].copy_from_slice(&12u32.to_le_bytes()); // focus_count
    blob[12..16].copy_from_slice(&4500u32.to_le_bytes()); // focus_time_ms
    blob[60..68].copy_from_slice(&ft_leap.to_le_bytes());
    let entry = parse_user_assist_entry(r"P:\Ncc\grfg.rkr", &blob).unwrap();
    assert_eq!(entry.decoded_path, r"C:\App\test.exe");
    assert_eq!(entry.run_count, 7);
    assert_eq!(entry.focus_count, 12);
    assert_eq!(entry.focus_time_ms, 4500);
    assert_eq!(
        entry.last_executed_at.as_deref(),
        Some("2024-02-29T12:34:56Z")
    );
}

#[test]
fn overlay_geometry_config_appshot_wave_and_24khz_wav_writer() {
    // Exact Direct2D virtual cursor geometry & Win32 style constants
    assert_eq!(VIRTUAL_CURSOR_PATH.len(), 9);
    assert_eq!(
        VIRTUAL_CURSOR_PATH[0],
        CursorPathSegment::BeginFigure(0.00599, 0.15864)
    );
    assert_eq!(VIRTUAL_CURSOR_PATH[8], CursorPathSegment::Close);
    let scaled = scaled_virtual_cursor_path(32.0);
    assert_eq!(scaled.len(), 9);

    assert_eq!(EX_STYLE_LAYERED_OVERLAY, 0x0808_00A8);
    assert_eq!(EX_STYLE_DCOMP_OVERLAY, 0x0820_00A8);
    assert_eq!(EX_STYLE_WINDOW_CURSOR, 0x0820_00A0);
    assert_eq!(STYLE_POPUP, 0x8000_0000);
    assert_eq!(WDA_EXCLUDEFROMCAPTURE, 0x11);

    // OverlayConfig loading
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = OverlayConfig::config_path(dir.path());
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cfg_path,
        r##"{"accentColor":"#2563EB","locale":"en-US","direction":"ltr","strings":{"stop":"Press Esc to stop"}}"##,
    )
    .unwrap();
    let cfg = OverlayConfig::load_from_codex_home(dir.path()).unwrap();
    assert_eq!(cfg.accent_color.as_deref(), Some("#2563EB"));
    assert_eq!(cfg.localized_string("stop", "fallback"), "Press Esc to stop");

    // Embedded appshot_wave.wav exact 373,904 bytes (44.1 kHz 24-bit stereo WAV)
    assert_eq!(APPSHOT_WAVE_WAV.len(), 373_904);
    assert_eq!(&APPSHOT_WAVE_WAV[0..4], b"RIFF");
    assert_eq!(&APPSHOT_WAVE_WAV[8..12], b"WAVE");
    assert_eq!(u16::from_le_bytes(APPSHOT_WAVE_WAV[22..24].try_into().unwrap()), 2);
    assert_eq!(u32::from_le_bytes(APPSHOT_WAVE_WAV[24..28].try_into().unwrap()), 44_100);
    assert_eq!(u16::from_le_bytes(APPSHOT_WAVE_WAV[34..36].try_into().unwrap()), 24);

    // 24 kHz 16-bit stereo WAV writer & duration validation
    assert!(validate_audio_duration_ms(99).is_err());
    assert!(validate_audio_duration_ms(100).is_ok());
    assert!(validate_audio_duration_ms(300_000).is_ok());
    assert!(validate_audio_duration_ms(300_001).is_err());

    let wav = encode_pcm_wav_24khz_stereo_i16(&[0i16, 100, -100, 200]).unwrap();
    assert_eq!(wav.len(), 44 + 8);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
    assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), AUDIO_CHANNELS);
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), AUDIO_SAMPLE_RATE);
    assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), AUDIO_AVG_BYTES_PER_SEC);
    assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), AUDIO_BLOCK_ALIGN);
    assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), AUDIO_BITS_PER_SAMPLE);
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 8);
}

#[tokio::test]
async fn framing_limits_ndjson_loop_and_native_pipe_exchange() {
    let (_dir, _backend, mut server) = test_server(false, false);

    // 1) Exceeding MAX_STDIN_LINE_BYTES (1 MiB) is rejected
    let huge = "a".repeat(MAX_STDIN_LINE_BYTES + 1);
    let oversized = server.handle_ndjson_line(&huge);
    assert_eq!(oversized.response["ok"], false);

    // 2) Bounded stdout queue enforces limit
    let mut q = BoundedStdoutQueue::new(16);
    assert!(q.push_line("hello".to_string()).is_ok());
    assert!(q.push_line("123456789012".to_string()).is_err());

    // 3) windowChanged event 128 KiB limit
    let mut big_payload = serde_json::Map::new();
    big_payload.insert("blob".to_string(), Value::String("x".repeat(MAX_WINDOW_CHANGED_EVENT_BYTES)));
    let big_evt = Win3WindowChangedEvent {
        event: "windowChanged".to_string(),
        window_protocol_version: 1,
        payload: big_payload,
    };
    assert!(serialize_window_changed_event(&big_evt).is_err());

    // 4) Async NDJSON loop emits windowChanged + response and exits cleanly on close
    let input = concat!(
        r#"{"id":1,"method":"activate_window","window_protocol_version":1,"params":{"window":{"id":"65536"}}}"#,
        "\n",
        r#"{"id":2,"method":"close","params":{}}"#,
        "\n"
    );
    let mut output = Vec::new();
    let exit_code = run_ndjson_loop(&mut server, Cursor::new(input.as_bytes()), &mut output)
        .await
        .unwrap();
    assert_eq!(exit_code, 0);
    let out_str = String::from_utf8(output).unwrap();
    let lines: Vec<Value> = out_str
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["event"], "windowChanged");
    assert_eq!(lines[1]["id"], 1);
    assert_eq!(lines[2]["id"], 2);

    // 5) 4-byte LE native pipe framing limits (8 MiB TX, 64 MiB RX) + duplex exchange
    let mut bad_tx = Vec::new();
    assert!(
        write_native_pipe_frame(&mut bad_tx, &vec![0u8; NATIVE_PIPE_MAX_TX_BYTES + 1])
            .await
            .is_err()
    );
    let bad_rx_hdr = ((NATIVE_PIPE_MAX_RX_BYTES as u32) + 1).to_le_bytes();
    assert!(
        read_native_pipe_frame(&mut Cursor::new(bad_rx_hdr.to_vec()))
            .await
            .is_err()
    );

    let (mut client_end, mut server_end) = tokio::io::duplex(64 * 1024);
    let (_d2, _b2, mut pipe_server) = test_server(false, false);
    let server_task = tokio::spawn(async move {
        handle_native_pipe_exchange(&mut pipe_server, &mut server_end)
            .await
            .unwrap()
    });
    let req_bytes = serde_json::to_vec(&json!({
        "id": 99,
        "method": "service_info",
        "params": {}
    }))
    .unwrap();
    write_native_pipe_frame(&mut client_end, &req_bytes)
        .await
        .unwrap();
    let reply_bytes = read_native_pipe_frame(&mut client_end).await.unwrap();
    let reply: Value = serde_json::from_slice(&reply_bytes).unwrap();
    assert_eq!(reply["id"], 99);
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["result"]["protocolVersion"], 1);
    assert_eq!(server_task.await.unwrap(), None);
}
