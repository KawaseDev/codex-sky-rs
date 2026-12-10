use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use sky_protocol::{ListAppsApp, Window};

/// Parsed XDG `.desktop` application entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    /// Desktop entry ID (e.g. `firefox` or `org.gnome.Terminal`).
    pub id: String,
    /// Display name from `Name=`.
    pub name: String,
    /// Raw `Exec=` line.
    pub exec: String,
    /// Optional `TryExec=` binary check.
    pub try_exec: Option<String>,
    /// Optional `StartupWMClass=` for matching running windows.
    pub startup_wm_class: Option<String>,
    /// Full path to the `.desktop` file.
    pub path: PathBuf,
}

/// Collect XDG application directories in precedence order (`XDG_DATA_HOME` then `XDG_DATA_DIRS`).
pub fn xdg_application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(data_home) = env::var("XDG_DATA_HOME")
        && !data_home.is_empty()
    {
        dirs.push(PathBuf::from(data_home).join("applications"));
    } else if let Ok(home) = env::var("HOME")
        && !home.is_empty()
    {
        dirs.push(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("applications"),
        );
    }

    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':') {
        if !dir.is_empty() {
            dirs.push(PathBuf::from(dir).join("applications"));
        }
    }
    dirs
}

/// Scan XDG `.desktop` files across standard directories, respecting precedence by desktop ID.
pub fn scan_desktop_apps() -> Vec<DesktopApp> {
    scan_desktop_apps_in(&xdg_application_dirs())
}

/// Scan `.desktop` files in the provided application directories.
pub fn scan_desktop_apps_in(dirs: &[PathBuf]) -> Vec<DesktopApp> {
    let mut seen_ids = HashSet::new();
    let mut apps = Vec::new();

    for root in dirs {
        if !root.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_desktop_files(root, root, &mut files);
        files.sort();
        for (desktop_id, path) in files {
            if !seen_ids.insert(desktop_id.clone()) {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&path)
                && let Some(app) = parse_desktop_entry(&desktop_id, &path, &content)
            {
                if let Some(ref try_exec) = app.try_exec
                    && !executable_exists(try_exec)
                {
                    continue;
                }
                if let Ok(argv) = expand_exec(&app.exec, &app.name, &app.path)
                    && let Some(bin) = argv.first()
                    && executable_exists(bin)
                {
                    apps.push(app);
                }
            }
        }
    }

    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    apps
}

fn collect_desktop_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_desktop_files(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("desktop")
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel_str = rel.to_string_lossy();
            let id = rel_str
                .strip_suffix(".desktop")
                .unwrap_or(&rel_str)
                .replace('/', "-");
            out.push((id, path));
        }
    }
}

/// Parse a `.desktop` file's `[Desktop Entry]` section.
pub fn parse_desktop_entry(id: &str, path: &Path, content: &str) -> Option<DesktopApp> {
    let mut in_entry = false;
    let mut entry_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut try_exec: Option<String> = None;
    let mut startup_wm_class: Option<String> = None;
    let mut hidden = false;
    let mut no_display = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "Type" => entry_type = Some(val.to_string()),
            "Name" => name = Some(val.to_string()),
            "Exec" => exec = Some(val.to_string()),
            "TryExec" => try_exec = Some(val.to_string()),
            "StartupWMClass" => startup_wm_class = Some(val.to_string()),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if hidden || no_display {
        return None;
    }
    if entry_type.as_deref() != Some("Application") {
        return None;
    }
    let name = name.filter(|s| !s.is_empty())?;
    let exec = exec.filter(|s| !s.is_empty())?;

    Some(DesktopApp {
        id: id.to_string(),
        name,
        exec,
        try_exec: try_exec.filter(|s| !s.is_empty()),
        startup_wm_class: startup_wm_class.filter(|s| !s.is_empty()),
        path: path.to_path_buf(),
    })
}

/// Expand a Desktop Entry `Exec=` command string into argv tokens per XDG Desktop Entry spec.
///
/// - Handles single/double quotes and backslash escapes.
/// - Expands `%%` -> `%`, `%c` -> `name`, `%k` -> `desktop_path`.
/// - Strips file/URL/icon/deprecated field codes (`%f`, `%F`, `%u`, `%U`, `%i`, `%d`, `%D`, `%n`, `%N`, `%v`, `%m`).
pub fn expand_exec(exec: &str, name: &str, desktop_path: &Path) -> Result<Vec<String>> {
    let raw_tokens = split_exec_tokens(exec)?;
    let mut expanded = Vec::with_capacity(raw_tokens.len());
    let path_str = desktop_path.to_string_lossy();

    for token in raw_tokens {
        // Standalone field codes that expand to empty arguments are omitted.
        match token.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%i" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
            "%c" => {
                expanded.push(name.to_string());
                continue;
            }
            "%k" => {
                expanded.push(path_str.to_string());
                continue;
            }
            _ => {}
        }

        let mut out = String::with_capacity(token.len());
        let mut chars = token.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '%' {
                if let Some(&next) = chars.peek() {
                    chars.next();
                    match next {
                        '%' => out.push('%'),
                        'c' => out.push_str(name),
                        'k' => out.push_str(&path_str),
                        'f' | 'F' | 'u' | 'U' | 'i' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' => {}
                        other => {
                            out.push('%');
                            out.push(other);
                        }
                    }
                } else {
                    out.push('%');
                }
            } else {
                out.push(ch);
            }
        }

        if !out.is_empty() {
            expanded.push(out);
        }
    }

    if expanded.is_empty() {
        bail!("empty Exec command");
    }
    Ok(expanded)
}

fn split_exec_tokens(exec: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;
    let mut chars = exec.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    }
                }
                _ => current.push(ch),
            }
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            '\\' => {
                has_token = true;
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            }
            c if c.is_ascii_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            _ => {
                has_token = true;
                current.push(ch);
            }
        }
    }

    if in_single || in_double {
        bail!("unterminated quote in Exec line");
    }
    if has_token {
        tokens.push(current);
    }
    Ok(tokens)
}

/// Check if an executable command exists either as a direct path or on `PATH`.
pub fn executable_exists(cmd: &str) -> bool {
    if cmd.is_empty() {
        return false;
    }
    let path = Path::new(cmd);
    if cmd.contains('/') {
        return is_executable_file(path);
    }

    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&path_var) {
        if is_executable_file(&dir.join(cmd)) {
            return true;
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Build the deterministic `list_apps` response matching open windows to installed `.desktop` apps.
pub fn list_apps(windows: &[Window]) -> Vec<ListAppsApp> {
    let desktop_apps = scan_desktop_apps();
    list_apps_with_desktop_entries(&desktop_apps, windows)
}

pub fn list_apps_with_desktop_entries(
    desktop_apps: &[DesktopApp],
    windows: &[Window],
) -> Vec<ListAppsApp> {
    let mut apps_by_id: BTreeMap<String, ListAppsApp> = BTreeMap::new();
    for app in desktop_apps {
        apps_by_id.insert(
            app.id.clone(),
            ListAppsApp {
                id: app.id.clone(),
                name: app.name.clone(),
                windows: Vec::new(),
            },
        );
    }

    for win in windows {
        let matched_id = find_matching_desktop_id(desktop_apps, &win.app);
        if let Some(id) = matched_id {
            if let Some(entry) = apps_by_id.get_mut(&id) {
                entry.windows.push(win.clone());
            }
        } else {
            let fallback_id = if win.app.is_empty() {
                format!("window-{}", win.id)
            } else {
                win.app.clone()
            };
            let entry = apps_by_id
                .entry(fallback_id.clone())
                .or_insert_with(|| ListAppsApp {
                    id: fallback_id,
                    name: win.app.clone(),
                    windows: Vec::new(),
                });
            entry.windows.push(win.clone());
        }
    }

    let mut result: Vec<ListAppsApp> = apps_by_id.into_values().collect();
    for app in &mut result {
        app.windows.sort_by_key(|w| w.id);
    }
    result.sort_by(|a, b| {
        b.windows
            .is_empty()
            .cmp(&a.windows.is_empty())
            .reverse()
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    result
}

fn find_matching_desktop_id(desktop_apps: &[DesktopApp], win_app: &str) -> Option<String> {
    let needle = win_app.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }

    // 1. Exact StartupWMClass match
    if let Some(app) = desktop_apps.iter().find(|a| {
        a.startup_wm_class
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(&needle))
    }) {
        return Some(app.id.clone());
    }
    // 2. Exact desktop ID match (with or without .desktop suffix)
    if let Some(app) = desktop_apps.iter().find(|a| {
        a.id.eq_ignore_ascii_case(&needle)
            || a.id
                .rsplit('.')
                .next()
                .is_some_and(|tail| tail.eq_ignore_ascii_case(&needle))
    }) {
        return Some(app.id.clone());
    }
    // 3. Exact display name match
    if let Some(app) = desktop_apps
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&needle))
    {
        return Some(app.id.clone());
    }
    // 4. Executable basename match
    if let Some(app) = desktop_apps.iter().find(|a| {
        expand_exec(&a.exec, &a.name, &a.path)
            .ok()
            .and_then(|argv| argv.into_iter().next())
            .and_then(|bin| {
                Path::new(&bin)
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
            })
            .is_some_and(|base| base.eq_ignore_ascii_case(&needle))
    }) {
        return Some(app.id.clone());
    }
    None
}

/// Launch an application by desktop ID, display name, or executable name.
///
/// Spawns detached with `/dev/null` stdio and a background reaper thread so the
/// server does not accumulate zombie processes.
pub fn launch_app(app_query: &str) -> Result<()> {
    let trimmed = app_query.trim();
    if trimmed.is_empty() {
        bail!("app must be a non-empty string");
    }

    let desktop_apps = scan_desktop_apps();
    let needle = trimmed.strip_suffix(".desktop").unwrap_or(trimmed);

    let matched = desktop_apps
        .iter()
        .find(|a| a.id.eq_ignore_ascii_case(needle))
        .or_else(|| {
            desktop_apps
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(trimmed))
        })
        .or_else(|| {
            desktop_apps.iter().find(|a| {
                a.startup_wm_class
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case(trimmed))
            })
        });

    let argv = if let Some(app) = matched {
        expand_exec(&app.exec, &app.name, &app.path)
            .with_context(|| format!("failed to expand Exec for {}", app.id))?
    } else if executable_exists(trimmed) {
        vec![trimmed.to_string()]
    } else {
        bail!("launchable application {trimmed:?} was not found");
    };

    spawn_detached(&argv)
}

/// Spawn a command detached with `/dev/null` stdin/stdout/stderr and a reaper thread.
pub fn spawn_detached(argv: &[String]) -> Result<()> {
    let Some((program, args)) = argv.split_first() else {
        bail!("cannot launch empty command");
    };

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to launch {program}"))?;

    std::thread::Builder::new()
        .name("sky-app-reaper".to_string())
        .spawn(move || {
            let _ = child.wait();
        })
        .ok();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_exec_handles_field_codes_and_quotes() {
        let p = Path::new("/usr/share/applications/demo.desktop");
        let argv = expand_exec(
            r#"/usr/bin/demo --name "%c" --file=%k --pct=100%% %U %f %i "arg with \"quote\"" 'single arg'"#,
            "My Demo",
            p,
        )
        .unwrap();
        assert_eq!(
            argv,
            vec![
                "/usr/bin/demo",
                "--name",
                "My Demo",
                "--file=/usr/share/applications/demo.desktop",
                "--pct=100%",
                r#"arg with "quote""#,
                "single arg",
            ]
        );
    }

    #[test]
    fn parse_desktop_entry_respects_hidden_and_nodisplay() {
        let path = Path::new("/usr/share/applications/test.desktop");
        let valid = "\
[Desktop Entry]
Type=Application
Name=Test App
Exec=/bin/sh -c true
StartupWMClass=TestApp
";
        let app = parse_desktop_entry("test", path, valid).unwrap();
        assert_eq!(app.id, "test");
        assert_eq!(app.name, "Test App");
        assert_eq!(app.startup_wm_class.as_deref(), Some("TestApp"));

        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=/bin/sh\nNoDisplay=true\n";
        assert!(parse_desktop_entry("x", path, hidden).is_none());
    }

    #[test]
    fn list_apps_matches_windows_and_sorts_deterministically() {
        let entries = vec![
            DesktopApp {
                id: "org.mozilla.firefox".into(),
                name: "Firefox".into(),
                exec: "/usr/bin/firefox %u".into(),
                try_exec: None,
                startup_wm_class: Some("firefox".into()),
                path: PathBuf::from("/usr/share/applications/firefox.desktop"),
            },
            DesktopApp {
                id: "alacritty".into(),
                name: "Alacritty".into(),
                exec: "/usr/bin/alacritty".into(),
                try_exec: None,
                startup_wm_class: Some("Alacritty".into()),
                path: PathBuf::from("/usr/share/applications/alacritty.desktop"),
            },
        ];
        let windows = vec![Window {
            id: 42,
            app: "firefox".into(),
            title: Some("Home".into()),
            x: 0,
            y: 0,
            width: 800,
            height: 600,
            focused: true,
            window_type: None,
            modal: false,
        }];
        let apps = list_apps_with_desktop_entries(&entries, &windows);
        assert_eq!(apps.len(), 2);
        // Apps with windows sort first (or deterministic order)
        assert_eq!(apps[0].id, "org.mozilla.firefox");
        assert_eq!(apps[0].windows.len(), 1);
        assert_eq!(apps[1].id, "alacritty");
        assert!(apps[1].windows.is_empty());
    }
}
