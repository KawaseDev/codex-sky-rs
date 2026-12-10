use std::io::{BufRead, Write};

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sky_protocol::{ServerRequest, ServerResponse, normalize_window_target};

use crate::DesktopClient;

/// Format an error according to `OAI_SKY_LINUX_BACKTRACE` (`"full"` -> `{:?}`, else `{:#}`).
pub fn format_error(err: &anyhow::Error) -> String {
    if std::env::var("OAI_SKY_LINUX_BACKTRACE").as_deref() == Ok("full") {
        format!("{err:?}")
    } else {
        format!("{err:#}")
    }
}

fn parse_input<T: DeserializeOwned>(mut value: Value) -> Result<T> {
    if value.is_null() {
        value = Value::Object(serde_json::Map::new());
    }
    normalize_window_target(&mut value);
    serde_json::from_value(value).context("failed to parse command input")
}

/// Dispatch a single command name + JSON payload against any `DesktopClient`.
pub fn dispatch_command(
    client: &mut dyn DesktopClient,
    command: &str,
    input: Value,
) -> Result<Value> {
    match command {
        "server" => bail!("server command cannot be nested"),
        "list_windows" => Ok(serde_json::to_value(client.list_windows()?)?),
        "list_apps" => Ok(serde_json::to_value(client.list_apps()?)?),
        "launch_app" => {
            client.launch_app(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "activate_window" => {
            client.activate_window(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "get_screenshot" => Ok(serde_json::to_value(vec![
            client.get_screenshot(parse_input(input)?)?,
        ])?),
        "get_window_state" => Ok(serde_json::to_value(
            client.get_window_state(parse_input(input)?)?,
        )?),
        "perform_secondary_action" => {
            client.perform_secondary_action(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "click" => {
            client.click(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "move" => {
            client.move_cursor(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "move_relative" => {
            client.move_relative(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "drag" => {
            client.drag(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "drag_handle" => {
            client.drag_handle(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "scroll" => {
            client.scroll(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "press_key" => {
            client.press_key(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "key_down" => {
            client.key_down(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "key_up" => {
            client.key_up(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "type_characters" => Ok(serde_json::to_value(
            client.type_characters(parse_input(input)?)?,
        )?),
        "type_text" => {
            client.type_text(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "clipboard_read" => Ok(serde_json::to_value(
            client.clipboard_read(parse_input(input)?)?,
        )?),
        "clipboard_write" => {
            client.clipboard_write(parse_input(input)?)?;
            Ok(Value::Null)
        }
        "clipboard_release" => {
            client.clipboard_release(parse_input(input)?)?;
            Ok(Value::Null)
        }
        other => bail!("unknown command: {other}"),
    }
}

/// Run the NDJSON `sky_linux server` loop over arbitrary reader/writer streams.
///
/// On stdin EOF, returns cleanly so the caller drops `client` and runs `Drop` cleanup.
pub fn run_ndjson_server<R: BufRead, W: Write>(
    client: &mut dyn DesktopClient,
    mut reader: R,
    mut writer: W,
) -> Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            // EOF: exit cleanly so DesktopClient::drop runs cleanup
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<ServerRequest>(trimmed) {
            Ok(mut req) => {
                normalize_window_target(&mut req.input);
                match dispatch_command(client, &req.command, req.input) {
                    Ok(output) => ServerResponse::ok(req.id, output),
                    Err(err) => {
                        let restart = client.is_connection_error(&err);
                        ServerResponse::err(req.id, format_error(&err), restart)
                    }
                }
            }
            Err(parse_err) => {
                let id = serde_json::from_str::<Value>(trimmed)
                    .ok()
                    .and_then(|v| v.get("id").cloned())
                    .unwrap_or(Value::Null);
                ServerResponse::err(id, format!("invalid request: {parse_err}"), false)
            }
        };

        serde_json::to_writer(&mut writer, &response)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_protocol::*;
    use std::io::Cursor;

    struct MockClient {
        fail_conn: bool,
        last_activated: Option<u32>,
    }

    impl DesktopClient for MockClient {
        fn list_windows(&mut self) -> Result<Vec<Window>> {
            if self.fail_conn {
                return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "x11 closed").into());
            }
            Ok(vec![])
        }
        fn list_apps(&mut self) -> Result<Vec<ListAppsApp>> {
            Ok(vec![])
        }
        fn launch_app(&mut self, _input: LaunchAppInput) -> Result<()> {
            Ok(())
        }
        fn activate_window(&mut self, input: ActivateWindowInput) -> Result<()> {
            self.last_activated = Some(input.window.id);
            Ok(())
        }
        fn get_screenshot(&mut self, _input: GetScreenshotInput) -> Result<ScreenshotRef> {
            Ok(ScreenshotRef {
                filepath: "/tmp/mock.jpg".into(),
            })
        }
        fn get_window_state(&mut self, _input: GetWindowStateInput) -> Result<WindowStateRaw> {
            bail!("not implemented in mock")
        }
        fn perform_secondary_action(
            &mut self,
            input: PerformSecondaryActionInput,
        ) -> Result<()> {
            if input.action.trim().is_empty() {
                bail!("action name must not be empty");
            }
            Ok(())
        }
        fn click(&mut self, _input: ClickInput) -> Result<()> {
            Ok(())
        }
        fn move_cursor(&mut self, _input: MoveInput) -> Result<()> {
            Ok(())
        }
        fn move_relative(&mut self, _input: MoveRelativeInput) -> Result<()> {
            Ok(())
        }
        fn drag(&mut self, _input: DragInput) -> Result<()> {
            Ok(())
        }
        fn drag_handle(&mut self, _input: DragHandleInput) -> Result<()> {
            Ok(())
        }
        fn scroll(&mut self, _input: ScrollInput) -> Result<()> {
            Ok(())
        }
        fn press_key(&mut self, _input: PressKeyInput) -> Result<()> {
            Ok(())
        }
        fn key_down(&mut self, _input: KeyDownInput) -> Result<()> {
            Ok(())
        }
        fn key_up(&mut self, _input: KeyUpInput) -> Result<()> {
            Ok(())
        }
        fn type_characters(&mut self, input: TypeCharactersInput) -> Result<usize> {
            Ok(input.text.chars().count())
        }
        fn type_text(&mut self, _input: TypeTextInput) -> Result<()> {
            Ok(())
        }
        fn clipboard_read(&mut self, _input: ClipboardReadInput) -> Result<ClipboardHandle> {
            Ok("1-1-1".into())
        }
        fn clipboard_write(&mut self, _input: ClipboardWriteInput) -> Result<()> {
            Ok(())
        }
        fn clipboard_release(&mut self, _input: ClipboardReleaseInput) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn ndjson_server_normalizes_full_window_and_rejects_nested_server() {
        let mut client = MockClient {
            fail_conn: false,
            last_activated: None,
        };
        let input = concat!(
            r#"{"id":1,"command":"activate_window","input":{"window":{"id":99,"app":"foo","x":0,"y":0,"width":10,"height":10,"focused":false,"modal":false}}}"#,
            "\n",
            r#"{"id":2,"command":"server","input":{}}"#,
            "\n"
        );
        let mut out = Vec::new();
        run_ndjson_server(&mut client, Cursor::new(input), &mut out).unwrap();
        assert_eq!(client.last_activated, Some(99));

        let lines: Vec<ServerResponse> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ok);
        assert!(!lines[0].restart);
        assert!(!lines[1].ok);
        assert_eq!(
            lines[1].error.as_deref(),
            Some("server command cannot be nested")
        );
        assert!(!lines[1].restart);
    }

    #[test]
    fn ndjson_server_sets_restart_on_connection_error() {
        let mut client = MockClient {
            fail_conn: true,
            last_activated: None,
        };
        let input = r#"{"id":"req-1","command":"list_windows","input":{}}"#;
        let mut out = Vec::new();
        run_ndjson_server(&mut client, Cursor::new(input), &mut out).unwrap();
        let resp: ServerResponse =
            serde_json::from_str(std::str::from_utf8(&out).unwrap().trim()).unwrap();
        assert!(!resp.ok);
        assert!(resp.restart);
    }

    #[test]
    fn perform_secondary_action_returns_null_and_rejects_empty_action() {
        let mut client = MockClient {
            fail_conn: false,
            last_activated: None,
        };
        let out = dispatch_command(
            &mut client,
            "perform_secondary_action",
            serde_json::json!({ "element_id": "atspi::1.1|/obj", "action": "expand", "window": { "id": 1 } }),
        )
        .unwrap();
        assert_eq!(out, Value::Null);

        let err = dispatch_command(
            &mut client,
            "perform_secondary_action",
            serde_json::json!({ "element_id": "atspi::1.1|/obj", "action": "   ", "window": { "id": 1 } }),
        )
        .unwrap_err();
        assert_eq!(format!("{err:#}"), "action name must not be empty");
    }
}
