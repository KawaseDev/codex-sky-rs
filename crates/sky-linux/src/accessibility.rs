use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use sky_protocol::{AccessibilityNode, AccessibilityState, AxTreeSource, Window};

use crate::dbus::{DbusConnection, DbusValue};

/// Maximum nodes traversed in a single AT-SPI2 tree snapshot.
pub const MAX_NODES: usize = 5000;
/// Maximum recursion depth in an AT-SPI2 tree snapshot.
pub const MAX_DEPTH: usize = 64;

const ATSPI_REGISTRY_BUS: &str = "org.a11y.atspi.Registry";
const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const IFACE_ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const IFACE_ACTION: &str = "org.a11y.atspi.Action";
const IFACE_COMPONENT: &str = "org.a11y.atspi.Component";
const IFACE_EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
const IFACE_TEXT: &str = "org.a11y.atspi.Text";
const IFACE_TABLE: &str = "org.a11y.atspi.Table";
const IFACE_VALUE: &str = "org.a11y.atspi.Value";

/// AT-SPI2 desktop coordinate type (`ATSPI_COORD_TYPE_SCREEN = 0`).
const COORD_TYPE_SCREEN: u32 = 0;

/// Decoded screen-space bounding box from `org.a11y.atspi.Component.GetExtents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ElementBounds {
    pub fn center(&self) -> (i16, i16) {
        let cx = (self.x + self.width / 2).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let cy = (self.y + self.height / 2).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        (cx, cy)
    }
}

/// Result of `perform_secondary_action`, including optional dialog detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondaryActionOutcome {
    pub performed: bool,
    pub action_dialog: Option<ActionDialog>,
}

/// Dialog detected after invoking a secondary accessibility action.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActionDialog {
    pub window: Window,
}

/// Exact 13-state AT-SPI2 bitmask decoder matching `sky_linux_x64`.
///
/// - `word0` bits: 4 (Checked), 6 (Defunct), 7 (Editable), 8 (Enabled), 10 (Expanded),
///   11 (Focusable), 12 (Focused), 23 (Selected), 24 (Sensitive), 25 (Showing), 30 (Visible).
/// - `word1` bits: 0 (Indeterminate), 9 (Checkable).
pub fn decode_atspi_states(word0: u32, word1: u32) -> Vec<AccessibilityState> {
    const WORD0_MAP: &[(u32, AccessibilityState)] = &[
        (4, AccessibilityState::Checked),
        (6, AccessibilityState::Defunct),
        (7, AccessibilityState::Editable),
        (8, AccessibilityState::Enabled),
        (10, AccessibilityState::Expanded),
        (11, AccessibilityState::Focusable),
        (12, AccessibilityState::Focused),
        (23, AccessibilityState::Selected),
        (24, AccessibilityState::Sensitive),
        (25, AccessibilityState::Showing),
        (30, AccessibilityState::Visible),
    ];
    const WORD1_MAP: &[(u32, AccessibilityState)] = &[
        (0, AccessibilityState::Indeterminate),
        (9, AccessibilityState::Checkable),
    ];

    let mut out = Vec::new();
    for &(bit, state) in WORD0_MAP {
        if (word0 & (1u32 << bit)) != 0 {
            out.push(state);
        }
    }
    for &(bit, state) in WORD1_MAP {
        if (word1 & (1u32 << bit)) != 0 {
            out.push(state);
        }
    }
    out
}

/// Encode an AT-SPI2 `(bus_name, object_path)` reference into a stable element ID.
pub fn encode_element_id(bus_name: &str, object_path: &str) -> String {
    format!("atspi:{bus_name}|{object_path}")
}

/// Decode an element ID back into `(bus_name, object_path)`.
pub fn decode_element_id(element_id: &str) -> Option<(&str, &str)> {
    let rest = element_id.strip_prefix("atspi:")?;
    rest.split_once('|')
}

/// Filter an accessibility tree in-place/recursively by case-insensitive `query`.
///
/// Keeps nodes matching `query` (along with their descendants) and ancestor nodes leading
/// to any matching descendant.
pub fn filter_children(node: &AccessibilityNode, query: &str) -> AccessibilityNode {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return node.clone();
    }
    filter_node_inner(node, &needle).unwrap_or_else(|| {
        let mut empty = node.clone();
        empty.children.clear();
        empty
    })
}

fn node_matches(node: &AccessibilityNode, needle: &str) -> bool {
    if node.role.to_ascii_lowercase().contains(needle) {
        return true;
    }
    if node
        .name
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(needle))
    {
        return true;
    }
    if node
        .description
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(needle))
    {
        return true;
    }
    if node
        .value
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(needle))
    {
        return true;
    }
    false
}

fn filter_node_inner(node: &AccessibilityNode, needle: &str) -> Option<AccessibilityNode> {
    if node_matches(node, needle) {
        return Some(node.clone());
    }
    let filtered_children: Vec<AccessibilityNode> = node
        .children
        .iter()
        .filter_map(|c| filter_node_inner(c, needle))
        .collect();
    if filtered_children.is_empty() {
        None
    } else {
        let mut cloned = node.clone();
        cloned.children = filtered_children;
        Some(cloned)
    }
}

/// Build an X11 fallback accessibility node when AT-SPI2 is unavailable or unmatched.
pub fn x11_tree_fallback(window: &Window) -> AccessibilityNode {
    let role = match window.window_type.as_deref() {
        Some("dialog") => "dialog",
        Some("menu") | Some("popup_menu") | Some("dropdown_menu") => "menu",
        Some("tooltip") => "tool tip",
        _ => "frame",
    };
    let mut states = vec![
        AccessibilityState::Enabled,
        AccessibilityState::Sensitive,
        AccessibilityState::Showing,
        AccessibilityState::Visible,
    ];
    if window.focused {
        states.push(AccessibilityState::Focused);
    }

    AccessibilityNode {
        id: format!("x11:{}", window.id),
        native_id: Some(window.id.to_string()),
        role: role.to_string(),
        name: window.title.clone().or_else(|| Some(window.app.clone())),
        description: None,
        value: None,
        states: Some(states),
        actions: None,
        children: Vec::new(),
    }
}

/// Pure-Rust AT-SPI2 client built directly on top of `crate::dbus::DbusConnection`.
pub struct AtSpiClient {
    conn: DbusConnection,
}

impl AtSpiClient {
    pub fn connect(timeout: Duration) -> Result<Self> {
        let conn = DbusConnection::connect_at_spi(timeout)?;
        Ok(Self { conn })
    }

    /// Snapshot the accessibility tree for `window` using `_NET_WM_PID` matching
    /// and strict title + size disambiguation.
    pub fn get_window_tree(
        &mut self,
        window: &Window,
        window_pid: Option<u32>,
    ) -> Result<AccessibilityNode> {
        let (bus_name, frame_path) = self.locate_window_accessible(window, window_pid)?;
        let mut node_count = 0usize;
        self.build_node(&bus_name, &frame_path, 0, &mut node_count)
    }

    /// Query screen-space bounding box for an element ID.
    pub fn get_element_bounds(&mut self, element_id: &str) -> Result<ElementBounds> {
        let (bus, path) = decode_element_id(element_id)
            .ok_or_else(|| anyhow!("invalid AT-SPI2 element_id: {element_id}"))?;
        let reply = self.conn.call_method(
            bus,
            path,
            IFACE_COMPONENT,
            "GetExtents",
            &[DbusValue::Uint32(COORD_TYPE_SCREEN)],
        )?;
        let fields = reply
            .first()
            .and_then(DbusValue::as_struct)
            .ok_or_else(|| anyhow!("GetExtents returned unexpected structure"))?;
        if fields.len() < 4 {
            bail!("GetExtents returned fewer than 4 fields");
        }
        let x = fields[0].as_i32().unwrap_or(0);
        let y = fields[1].as_i32().unwrap_or(0);
        let width = fields[2].as_i32().unwrap_or(0);
        let height = fields[3].as_i32().unwrap_or(0);
        if width <= 0 || height <= 0 {
            bail!("element {element_id} has non-positive extents ({width}x{height})");
        }
        Ok(ElementBounds {
            x,
            y,
            width,
            height,
        })
    }

    /// Perform a named AT-SPI2 action (`org.a11y.atspi.Action.DoAction`).
    pub fn perform_action(&mut self, element_id: &str, action_name: &str) -> Result<bool> {
        let (bus, path) = decode_element_id(element_id)
            .ok_or_else(|| anyhow!("invalid AT-SPI2 element_id: {element_id}"))?;
        let actions = self.get_actions(bus, path)?;
        let idx = actions
            .iter()
            .position(|a| a.eq_ignore_ascii_case(action_name))
            .ok_or_else(|| {
                anyhow!(
                    "action '{action_name}' not supported by element {element_id} (available: {:?})",
                    actions
                )
            })?;

        let reply = self.conn.call_method(
            bus,
            path,
            IFACE_ACTION,
            "DoAction",
            &[DbusValue::Int32(idx as i32)],
        )?;
        match reply.first() {
            Some(DbusValue::Bool(ok)) => Ok(*ok),
            _ => Ok(true),
        }
    }

    /// Try inserting or setting text directly via `org.a11y.atspi.EditableText`.
    pub fn set_or_insert_editable_text(
        &mut self,
        element_id: &str,
        text: &str,
    ) -> Result<bool> {
        let (bus, path) = decode_element_id(element_id)
            .ok_or_else(|| anyhow!("invalid AT-SPI2 element_id: {element_id}"))?;

        // Check if Editable state is present
        let states = self.get_states(bus, path).unwrap_or_default();
        if !states.contains(&AccessibilityState::Editable) {
            return Ok(false);
        }

        // Try InsertText at current caret or end
        let caret_pos = self
            .conn
            .get_property(bus, path, IFACE_TEXT, "CaretOffset")
            .ok()
            .and_then(|v| v.as_i32())
            .unwrap_or(0)
            .max(0);

        let reply = self.conn.call_method(
            bus,
            path,
            IFACE_EDITABLE_TEXT,
            "InsertText",
            &[
                DbusValue::Int32(caret_pos),
                DbusValue::String(text.to_string()),
                DbusValue::Int32(text.chars().count() as i32),
            ],
        );

        match reply {
            Ok(vals) => Ok(matches!(vals.first(), Some(DbusValue::Bool(true)) | None)),
            Err(_) => {
                // Fallback to SetTextContents
                let set_reply = self.conn.call_method(
                    bus,
                    path,
                    IFACE_EDITABLE_TEXT,
                    "SetTextContents",
                    &[DbusValue::String(text.to_string())],
                )?;
                Ok(matches!(
                    set_reply.first(),
                    Some(DbusValue::Bool(true)) | None
                ))
            }
        }
    }

    /// Read text content of an element via `org.a11y.atspi.Text.GetText` (used for verified paste).
    pub fn read_element_text(&mut self, element_id: &str) -> Result<String> {
        let (bus, path) = decode_element_id(element_id)
            .ok_or_else(|| anyhow!("invalid AT-SPI2 element_id: {element_id}"))?;
        let char_count = self
            .conn
            .get_property(bus, path, IFACE_TEXT, "CharacterCount")
            .ok()
            .and_then(|v| v.as_i32())
            .unwrap_or(0);
        if char_count <= 0 {
            return Ok(String::new());
        }
        let reply = self.conn.call_method(
            bus,
            path,
            IFACE_TEXT,
            "GetText",
            &[DbusValue::Int32(0), DbusValue::Int32(char_count)],
        )?;
        Ok(reply
            .first()
            .and_then(DbusValue::as_str)
            .unwrap_or_default()
            .to_string())
    }

    /// Focus an element via `org.a11y.atspi.Component.GrabFocus`.
    pub fn grab_focus(&mut self, element_id: &str) -> Result<bool> {
        let (bus, path) = decode_element_id(element_id)
            .ok_or_else(|| anyhow!("invalid AT-SPI2 element_id: {element_id}"))?;
        let reply = self
            .conn
            .call_method(bus, path, IFACE_COMPONENT, "GrabFocus", &[])?;
        Ok(matches!(reply.first(), Some(DbusValue::Bool(true))))
    }

    fn locate_window_accessible(
        &mut self,
        window: &Window,
        window_pid: Option<u32>,
    ) -> Result<(String, String)> {
        let apps = self.get_children(ATSPI_REGISTRY_BUS, ATSPI_ROOT_PATH)?;
        let mut candidates: Vec<(String, String, i32)> = Vec::new();

        for (app_bus, app_path) in apps {
            let pid_matches = if let Some(target_pid) = window_pid {
                self.get_bus_pid(&app_bus)
                    .map(|p| p == target_pid)
                    .unwrap_or(false)
            } else {
                false
            };

            let app_name = self
                .get_name(&app_bus, &app_path)
                .unwrap_or_default();
            let app_matches_name = !window.app.is_empty()
                && (app_name.eq_ignore_ascii_case(&window.app)
                    || app_name
                        .to_ascii_lowercase()
                        .contains(&window.app.to_ascii_lowercase()));

            if window_pid.is_some() && !pid_matches && !app_matches_name {
                continue;
            }

            let frames = self.get_children(&app_bus, &app_path).unwrap_or_default();
            for (frame_bus, frame_path) in frames {
                let mut score = 0i32;
                if pid_matches {
                    score += 100;
                } else if app_matches_name {
                    score += 30;
                }

                // Strict title match check
                let frame_name = self.get_name(&frame_bus, &frame_path).unwrap_or_default();
                if let Some(ref title) = window.title {
                    if frame_name == *title {
                        score += 50;
                    } else if !title.is_empty() && frame_name.contains(title.as_str()) {
                        score += 20;
                    }
                }

                // Geometry / size disambiguation
                if let Ok(bounds) =
                    self.get_element_bounds(&encode_element_id(&frame_bus, &frame_path))
                {
                    let dw = (bounds.width - i32::from(window.width)).abs();
                    let dh = (bounds.height - i32::from(window.height)).abs();
                    let dx = (bounds.x - i32::from(window.x)).abs();
                    let dy = (bounds.y - i32::from(window.y)).abs();
                    if dw <= 8 && dh <= 8 {
                        score += 40;
                    } else if dw <= 48 && dh <= 48 {
                        score += 15;
                    }
                    if dx <= 16 && dy <= 16 {
                        score += 20;
                    }
                }

                if score >= 100 || (window_pid.is_none() && score >= 50) {
                    candidates.push((frame_bus, frame_path, score));
                }
            }
        }

        candidates.sort_by(|a, b| b.2.cmp(&a.2));
        candidates
            .into_iter()
            .next()
            .map(|(bus, path, _)| (bus, path))
            .ok_or_else(|| anyhow!("no matching AT-SPI2 window found for id={}", window.id))
    }

    fn get_bus_pid(&mut self, bus_name: &str) -> Result<u32> {
        let reply = self.conn.call_method(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            &[DbusValue::String(bus_name.to_string())],
        )?;
        reply
            .first()
            .and_then(DbusValue::as_u32)
            .ok_or_else(|| anyhow!("missing PID for {bus_name}"))
    }

    fn get_name(&mut self, bus: &str, path: &str) -> Result<String> {
        let val = self.conn.get_property(bus, path, IFACE_ACCESSIBLE, "Name")?;
        Ok(val.as_str().unwrap_or_default().to_string())
    }

    fn get_description(&mut self, bus: &str, path: &str) -> Result<String> {
        let val = self
            .conn
            .get_property(bus, path, IFACE_ACCESSIBLE, "Description")?;
        Ok(val.as_str().unwrap_or_default().to_string())
    }

    fn get_role_name(&mut self, bus: &str, path: &str) -> Result<String> {
        let reply = self
            .conn
            .call_method(bus, path, IFACE_ACCESSIBLE, "GetRoleName", &[])?;
        Ok(reply
            .first()
            .and_then(DbusValue::as_str)
            .unwrap_or("unknown")
            .to_string())
    }

    fn get_states(&mut self, bus: &str, path: &str) -> Result<Vec<AccessibilityState>> {
        let reply = self
            .conn
            .call_method(bus, path, IFACE_ACCESSIBLE, "GetState", &[])?;
        let arr = reply
            .first()
            .and_then(DbusValue::as_array)
            .unwrap_or(&[]);
        let word0 = arr.first().and_then(DbusValue::as_u32).unwrap_or(0);
        let word1 = arr.get(1).and_then(DbusValue::as_u32).unwrap_or(0);
        Ok(decode_atspi_states(word0, word1))
    }

    fn get_actions(&mut self, bus: &str, path: &str) -> Result<Vec<String>> {
        let reply = self
            .conn
            .call_method(bus, path, IFACE_ACTION, "GetActions", &[])?;
        let mut actions = Vec::new();
        if let Some(items) = reply.first().and_then(DbusValue::as_array) {
            for item in items {
                if let Some(fields) = item.as_struct()
                    && let Some(name) = fields.first().and_then(DbusValue::as_str)
                    && !name.is_empty()
                {
                    actions.push(name.to_string());
                }
            }
        }
        Ok(actions)
    }

    fn get_value_string(&mut self, bus: &str, path: &str) -> Option<String> {
        if let Ok(val) = self
            .conn
            .get_property(bus, path, IFACE_VALUE, "CurrentValue")
            && let Some(num) = val.as_f64()
        {
            return Some(format!("{num}"));
        }
        if let Ok(count_val) = self
            .conn
            .get_property(bus, path, IFACE_TEXT, "CharacterCount")
            && let Some(count) = count_val.as_i32()
            && count > 0
        {
            let clamped = count.min(4096);
            if let Ok(reply) = self.conn.call_method(
                bus,
                path,
                IFACE_TEXT,
                "GetText",
                &[DbusValue::Int32(0), DbusValue::Int32(clamped)],
            ) && let Some(text) = reply.first().and_then(DbusValue::as_str)
                && !text.is_empty()
            {
                return Some(text.to_string());
            }
        }
        None
    }

    fn get_child_count(&mut self, bus: &str, path: &str) -> Result<i32> {
        let val = self
            .conn
            .get_property(bus, path, IFACE_ACCESSIBLE, "ChildCount")?;
        Ok(val.as_i32().unwrap_or(0))
    }

    fn get_children(&mut self, bus: &str, path: &str) -> Result<Vec<(String, String)>> {
        if let Ok(reply) = self
            .conn
            .call_method(bus, path, IFACE_ACCESSIBLE, "GetChildren", &[])
            && let Some(items) = reply.first().and_then(DbusValue::as_array)
        {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if let Some((cbus, cpath)) = extract_accessible_ref(item, bus) {
                    out.push((cbus, cpath));
                }
            }
            return Ok(out);
        }

        let count = self.get_child_count(bus, path)?;
        let limit = count.clamp(0, MAX_NODES as i32);
        let mut out = Vec::with_capacity(limit as usize);
        for idx in 0..limit {
            if let Ok(reply) = self.conn.call_method(
                bus,
                path,
                IFACE_ACCESSIBLE,
                "GetChildAtIndex",
                &[DbusValue::Int32(idx)],
            ) && let Some(item) = reply.first()
                && let Some((cbus, cpath)) = extract_accessible_ref(item, bus)
            {
                out.push((cbus, cpath));
            }
        }
        Ok(out)
    }

    /// Visible table cell query when `ChildCount > MAX_NODES` (e.g. spreadsheets / large grids).
    fn get_visible_table_cells(
        &mut self,
        bus: &str,
        path: &str,
        remaining_budget: usize,
    ) -> Vec<(String, String)> {
        let nrows = self
            .conn
            .get_property(bus, path, IFACE_TABLE, "NRows")
            .ok()
            .and_then(|v| v.as_i32())
            .unwrap_or(0);
        let ncols = self
            .conn
            .get_property(bus, path, IFACE_TABLE, "NColumns")
            .ok()
            .and_then(|v| v.as_i32())
            .unwrap_or(0);
        if nrows <= 0 || ncols <= 0 {
            return Vec::new();
        }

        let mut cells = Vec::new();
        let max_rows = nrows.min(200);
        let max_cols = ncols.min(50);

        for r in 0..max_rows {
            for c in 0..max_cols {
                if cells.len() >= remaining_budget {
                    return cells;
                }
                let Ok(reply) = self.conn.call_method(
                    bus,
                    path,
                    IFACE_TABLE,
                    "GetAccessibleAt",
                    &[DbusValue::Int32(r), DbusValue::Int32(c)],
                ) else {
                    continue;
                };
                if let Some(item) = reply.first()
                    && let Some((cbus, cpath)) = extract_accessible_ref(item, bus)
                {
                    let states = self.get_states(&cbus, &cpath).unwrap_or_default();
                    if states.contains(&AccessibilityState::Showing)
                        || states.contains(&AccessibilityState::Visible)
                    {
                        cells.push((cbus, cpath));
                    }
                }
            }
        }
        cells
    }

    fn build_node(
        &mut self,
        bus: &str,
        path: &str,
        depth: usize,
        node_count: &mut usize,
    ) -> Result<AccessibilityNode> {
        *node_count += 1;

        let role = self
            .get_role_name(bus, path)
            .unwrap_or_else(|_| "unknown".to_string());
        let name = self.get_name(bus, path).ok().filter(|s| !s.is_empty());
        let description = self
            .get_description(bus, path)
            .ok()
            .filter(|s| !s.is_empty());
        let value = self.get_value_string(bus, path);
        let states = self.get_states(bus, path).ok().filter(|s| !s.is_empty());
        let actions = self.get_actions(bus, path).ok().filter(|a| !a.is_empty());

        let mut children = Vec::new();
        if depth < MAX_DEPTH && *node_count < MAX_NODES {
            let child_count = self.get_child_count(bus, path).unwrap_or(0);
            let child_refs = if child_count as usize > MAX_NODES {
                let budget = MAX_NODES.saturating_sub(*node_count);
                let visible_cells = self.get_visible_table_cells(bus, path, budget);
                if visible_cells.is_empty() {
                    Vec::new()
                } else {
                    visible_cells
                }
            } else if child_count > 0 {
                self.get_children(bus, path).unwrap_or_default()
            } else {
                Vec::new()
            };

            for (cbus, cpath) in child_refs {
                if *node_count >= MAX_NODES {
                    break;
                }
                if let Ok(child_node) = self.build_node(&cbus, &cpath, depth + 1, node_count) {
                    children.push(child_node);
                }
            }
        }

        Ok(AccessibilityNode {
            id: encode_element_id(bus, path),
            native_id: Some(path.to_string()),
            role,
            name,
            description,
            value,
            states,
            actions,
            children,
        })
    }
}

fn extract_accessible_ref(val: &DbusValue, default_bus: &str) -> Option<(String, String)> {
    let fields = val.as_struct()?;
    if fields.len() != 2 {
        return None;
    }
    let bus = fields[0].as_str().unwrap_or("");
    let path = fields[1].as_str()?;
    if path.is_empty() || path == "/org/a11y/atspi/null" {
        return None;
    }
    let resolved_bus = if bus.is_empty() { default_bus } else { bus };
    Some((resolved_bus.to_string(), path.to_string()))
}

/// Snapshot accessibility tree for a window, falling back to `x11_tree_fallback` (`AxTreeSource::X11`).
pub fn snapshot_window_tree(
    window: &Window,
    window_pid: Option<u32>,
    query: Option<&str>,
    timeout: Duration,
) -> (AccessibilityNode, AxTreeSource) {
    let (mut tree, source) = match AtSpiClient::connect(timeout)
        .and_then(|mut client| client.get_window_tree(window, window_pid))
    {
        Ok(tree) => (tree, AxTreeSource::AtSpi),
        Err(_) => (x11_tree_fallback(window), AxTreeSource::X11),
    };

    if let Some(q) = query
        && !q.trim().is_empty()
    {
        tree = filter_children(&tree, q);
    }

    (tree, source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_all_13_atspi_state_bits() {
        let word0 = (1 << 4)
            | (1 << 6)
            | (1 << 7)
            | (1 << 8)
            | (1 << 10)
            | (1 << 11)
            | (1 << 12)
            | (1 << 23)
            | (1 << 24)
            | (1 << 25)
            | (1 << 30);
        let word1 = (1 << 0) | (1 << 9);
        let states = decode_atspi_states(word0, word1);
        assert_eq!(
            states,
            vec![
                AccessibilityState::Checked,
                AccessibilityState::Defunct,
                AccessibilityState::Editable,
                AccessibilityState::Enabled,
                AccessibilityState::Expanded,
                AccessibilityState::Focusable,
                AccessibilityState::Focused,
                AccessibilityState::Selected,
                AccessibilityState::Sensitive,
                AccessibilityState::Showing,
                AccessibilityState::Visible,
                AccessibilityState::Indeterminate,
                AccessibilityState::Checkable,
            ]
        );
    }

    #[test]
    fn element_id_roundtrip() {
        let id = encode_element_id(":1.99", "/org/a11y/atspi/accessible/123");
        assert_eq!(
            decode_element_id(&id),
            Some((":1.99", "/org/a11y/atspi/accessible/123"))
        );
        assert_eq!(decode_element_id("x11:1234"), None);
    }

    #[test]
    fn filter_children_keeps_matching_subtrees_and_ancestors() {
        let tree = AccessibilityNode {
            id: "root".into(),
            native_id: None,
            role: "frame".into(),
            name: Some("App".into()),
            description: None,
            value: None,
            states: None,
            actions: None,
            children: vec![
                AccessibilityNode {
                    id: "panel1".into(),
                    native_id: None,
                    role: "panel".into(),
                    name: None,
                    description: None,
                    value: None,
                    states: None,
                    actions: None,
                    children: vec![AccessibilityNode {
                        id: "btn1".into(),
                        native_id: None,
                        role: "push button".into(),
                        name: Some("Submit Order".into()),
                        description: None,
                        value: None,
                        states: None,
                        actions: Some(vec!["click".into()]),
                        children: vec![],
                    }],
                },
                AccessibilityNode {
                    id: "panel2".into(),
                    native_id: None,
                    role: "panel".into(),
                    name: Some("Unrelated".into()),
                    description: None,
                    value: None,
                    states: None,
                    actions: None,
                    children: vec![],
                },
            ],
        };

        let filtered = filter_children(&tree, "submit");
        assert_eq!(filtered.children.len(), 1);
        assert_eq!(filtered.children[0].id, "panel1");
        assert_eq!(filtered.children[0].children.len(), 1);
        assert_eq!(filtered.children[0].children[0].id, "btn1");
    }

    #[test]
    fn x11_fallback_sets_frame_and_focused() {
        let win = Window {
            id: 77,
            app: "xterm".into(),
            title: Some("bash".into()),
            x: 10,
            y: 20,
            width: 640,
            height: 480,
            focused: true,
            window_type: None,
            modal: false,
        };
        let node = x11_tree_fallback(&win);
        assert_eq!(node.id, "x11:77");
        assert_eq!(node.role, "frame");
        assert_eq!(node.name.as_deref(), Some("bash"));
        assert!(
            node.states
                .as_ref()
                .unwrap()
                .contains(&AccessibilityState::Focused)
        );
    }
}
