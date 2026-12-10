use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::input::VALID_SECONDARY_ACTIONS;

/// Structured Windows UIA error codes matching `codex-computer-use.exe` / `codex-computer-use-swift.exe`.
pub const WINDOWS_ACCESSIBILITY_UNAVAILABLE: &str = "WINDOWS_ACCESSIBILITY_UNAVAILABLE";
pub const WINDOWS_ACCESSIBILITY_INTERRUPTED: &str = "WINDOWS_ACCESSIBILITY_INTERRUPTED";
pub const WINDOWS_ACCESSIBILITY_TIMEOUT: &str = "WINDOWS_ACCESSIBILITY_TIMEOUT";
pub const WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE: &str = "WINDOWS_ACCESSIBILITY_TARGET_UNAVAILABLE";
pub const WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED: &str = "WINDOWS_ACCESSIBILITY_ELEMENT_DISABLED";

/// Exact UIA traversal safety limits.
pub const MAX_DEPTH: usize = 200;
pub const CHILD_LIMIT: usize = 100;

/// Supported primary UIA actions retained after `filter_actions`.
const SUPPORTED_PRIMARY_ACTIONS: &[&str] = &[
    "Click",
    "Invoke",
    "Press",
    "Toggle",
    "Select",
    "Focus",
    "SetValue",
    "Open",
    "Check",
    "Uncheck",
];

/// Generic structural container roles eligible for merging / flattening.
const GENERIC_CONTAINER_ROLES: &[&str] = &["Group", "Pane", "Custom", "Generic", "Section"];

/// Selectable item container roles eligible for `flatten_into_selectable_ancestor`.
const SELECTABLE_ANCESTOR_ROLES: &[&str] = &[
    "ListItem",
    "TreeItem",
    "TabItem",
    "MenuItem",
    "DataItem",
    "TableRow",
    "Option",
    "RadioButton",
];

/// Static text roles eligible for deduplication and sibling merging.
const STATIC_TEXT_ROLES: &[&str] = &["Text", "StaticText", "Label"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TruncationNotice {
    MaxDepth { omitted: usize },
    ChildLimit { omitted: usize },
    Cycle { omitted: usize },
}

impl fmt::Display for TruncationNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::MaxDepth { omitted } => {
                write!(f, "(truncated: max_depth, omitted {omitted} children)")
            }
            Self::ChildLimit { omitted } => {
                write!(f, "(truncated: child_limit, omitted {omitted} children)")
            }
            Self::Cycle { omitted } => {
                write!(f, "(truncated: cycle, omitted {omitted} children)")
            }
        }
    }
}

/// Windows UI Automation node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiaNode {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_id: Option<String>,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub states: Vec<String>,
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default)]
    pub secondary_actions: Vec<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub selected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[i32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncation: Option<TruncationNotice>,
    #[serde(default)]
    pub children: Vec<UiaNode>,
}

fn default_enabled() -> bool {
    true
}

impl UiaNode {
    pub fn new(id: u64, role: impl Into<String>) -> Self {
        Self {
            id,
            runtime_id: None,
            role: role.into(),
            name: None,
            value: None,
            description: None,
            states: Vec::new(),
            actions: Vec::new(),
            secondary_actions: Vec::new(),
            enabled: true,
            focused: false,
            selected: false,
            bounds: None,
            truncation: None,
            children: Vec::new(),
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn with_runtime_id(mut self, runtime_id: impl Into<String>) -> Self {
        self.runtime_id = Some(runtime_id.into());
        self
    }

    pub fn with_children(mut self, children: Vec<UiaNode>) -> Self {
        self.children = children;
        self
    }

    pub fn find_by_id(&self, target_id: u64) -> Option<&UiaNode> {
        if self.id == target_id {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.find_by_id(target_id) {
                return Some(found);
            }
        }
        None
    }

    pub fn find_focused(&self) -> Option<&UiaNode> {
        if self.focused {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.find_focused() {
                return Some(found);
            }
        }
        None
    }

    pub fn collect_selected_labels(&self, out: &mut Vec<String>) {
        if self.selected {
            let label = match &self.name {
                Some(n) if !n.is_empty() => format!("{} \"{}\" (ID: {})", self.role, n, self.id),
                _ => format!("{} (ID: {})", self.role, self.id),
            };
            out.push(label);
        }
        for child in &self.children {
            child.collect_selected_labels(out);
        }
    }

    fn is_generic_container(&self) -> bool {
        GENERIC_CONTAINER_ROLES
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&self.role))
    }

    fn is_selectable_ancestor(&self) -> bool {
        SELECTABLE_ANCESTOR_ROLES
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&self.role))
    }

    fn is_static_text(&self) -> bool {
        STATIC_TEXT_ROLES
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&self.role))
    }

    fn is_plain_static_text(&self) -> bool {
        self.is_static_text()
            && self.children.is_empty()
            && self.actions.is_empty()
            && self.secondary_actions.is_empty()
            && self.value.is_none()
            && self.description.is_none()
            && !self.focused
            && !self.selected
            && self.truncation.is_none()
    }

    fn has_descriptive_content(&self) -> bool {
        self.name.as_deref().is_some_and(|s| !s.is_empty())
            || self.value.as_deref().is_some_and(|s| !s.is_empty())
            || self.description.as_deref().is_some_and(|s| !s.is_empty())
            || !self.actions.is_empty()
            || !self.secondary_actions.is_empty()
            || self.focused
            || self.selected
            || self.truncation.is_some()
    }
}

/// Complete captured UIA snapshot for a Windows HWND.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiaSnapshot {
    pub window_title: String,
    pub app: String,
    pub root: UiaNode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_text: Option<String>,
}

/// Traverse a raw UIA tree enforcing `MAX_DEPTH = 200`, `CHILD_LIMIT = 100`, and runtime-ID cycle detection.
pub fn traverse_uia_tree(raw: &UiaNode) -> UiaNode {
    let mut ancestors = HashSet::new();
    traverse_node(raw, 0, &mut ancestors)
}

fn traverse_node(node: &UiaNode, depth: usize, ancestors: &mut HashSet<String>) -> UiaNode {
    let mut out = node.clone();
    out.children.clear();
    out.truncation = None;

    let inserted_key = if let Some(rt) = &node.runtime_id {
        if !ancestors.insert(rt.clone()) {
            let omitted = node.children.len().max(1);
            out.truncation = Some(TruncationNotice::Cycle { omitted });
            return out;
        }
        Some(rt.clone())
    } else {
        None
    };

    if depth >= MAX_DEPTH {
        if !node.children.is_empty() {
            out.truncation = Some(TruncationNotice::MaxDepth {
                omitted: node.children.len(),
            });
        }
        if let Some(key) = inserted_key {
            ancestors.remove(&key);
        }
        return out;
    }

    let total_children = node.children.len();
    let take_count = total_children.min(CHILD_LIMIT);
    let mut cycle_omitted = 0usize;

    for child in node.children.iter().take(take_count) {
        if let Some(rt) = &child.runtime_id {
            if ancestors.contains(rt) {
                cycle_omitted += child.children.len().max(1);
                continue;
            }
        }
        out.children
            .push(traverse_node(child, depth + 1, ancestors));
    }

    if cycle_omitted > 0 {
        out.truncation = Some(TruncationNotice::Cycle {
            omitted: cycle_omitted,
        });
    } else if total_children > CHILD_LIMIT {
        out.truncation = Some(TruncationNotice::ChildLimit {
            omitted: total_children - CHILD_LIMIT,
        });
    }

    if let Some(key) = inserted_key {
        ancestors.remove(&key);
    }

    out
}

/// Exact 11-stage Windows UIA accessibility tree transformation pipeline.
#[derive(Debug, Default, Clone, Copy)]
pub struct AccessibilityTreeTransformation;

impl AccessibilityTreeTransformation {
    pub fn new() -> Self {
        Self
    }

    /// Run all 11 transformation stages in canonical order.
    pub fn transform(&self, root: UiaNode) -> UiaNode {
        let node = self.normalize_metadata(root);
        let node = self.remove_redundant_description(node);
        let node = self.deduplicate_secondary_actions(node);
        let node = self.filter_actions(node);
        let node = self.flatten_into_selectable_ancestor(node);
        let node = self.prune_non_descriptive_subtrees(node);
        let node = self.prune_empty_disabled_elements(node);
        let node = self.merge_single_item_groups(node);
        let node = self.flatten_redundant_hierarchy(node);
        let node = self.flatten_repetitive_static_text(node);
        self.merge_text_only_siblings(node)
    }

    /// Stage 1: Normalize whitespace, empty metadata strings, roles, and deduplicate states.
    pub fn normalize_metadata(&self, mut node: UiaNode) -> UiaNode {
        node.role = normalize_inline_text(&node.role).unwrap_or_else(|| "Unknown".to_string());
        node.name = node.name.as_deref().and_then(normalize_inline_text);
        node.value = node.value.as_deref().and_then(normalize_inline_text);
        node.description = node.description.as_deref().and_then(normalize_inline_text);

        let mut seen_states = HashSet::new();
        let mut clean_states = Vec::new();
        for st in node.states.drain(..) {
            if let Some(norm) = normalize_inline_text(&st) {
                let lower = norm.to_ascii_lowercase();
                if seen_states.insert(lower.clone()) {
                    clean_states.push(lower);
                }
            }
        }
        if !node.enabled && !seen_states.contains("disabled") {
            clean_states.push("disabled".to_string());
        }
        if node.focused && !seen_states.contains("focused") {
            clean_states.push("focused".to_string());
        }
        if node.selected && !seen_states.contains("selected") {
            clean_states.push("selected".to_string());
        }
        node.states = clean_states;

        node.children = node
            .children
            .into_iter()
            .map(|c| self.normalize_metadata(c))
            .collect();
        node
    }

    /// Stage 2: Remove `description` when it duplicates `name` or `value` (case-insensitively).
    pub fn remove_redundant_description(&self, mut node: UiaNode) -> UiaNode {
        if let Some(ref desc) = node.description {
            let dup_name = node
                .name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(desc));
            let dup_value = node
                .value
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(desc));
            if dup_name || dup_value {
                node.description = None;
            }
        }
        node.children = node
            .children
            .into_iter()
            .map(|c| self.remove_redundant_description(c))
            .collect();
        node
    }

    /// Stage 3: Deduplicate `secondary_actions` preserving order and excluding primary actions.
    pub fn deduplicate_secondary_actions(&self, mut node: UiaNode) -> UiaNode {
        let primary_lower: HashSet<String> = node
            .actions
            .iter()
            .map(|a| a.trim().to_ascii_lowercase())
            .collect();
        let mut seen = HashSet::new();
        let mut deduped = Vec::new();
        for act in node.secondary_actions.drain(..) {
            let trimmed = act.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            if !primary_lower.contains(&lower) && seen.insert(lower) {
                deduped.push(trimmed.to_string());
            }
        }
        node.secondary_actions = deduped;
        node.children = node
            .children
            .into_iter()
            .map(|c| self.deduplicate_secondary_actions(c))
            .collect();
        node
    }

    /// Stage 4: Filter unsupported actions, strip actions on disabled elements, and canonicalize secondary actions.
    pub fn filter_actions(&self, mut node: UiaNode) -> UiaNode {
        if !node.enabled {
            node.actions.clear();
            node.secondary_actions.clear();
        } else {
            let mut filtered_primary = Vec::new();
            let mut promoted_secondary = Vec::new();
            for act in node.actions.drain(..) {
                let trimmed = act.trim();
                if let Some(&canonical_sec) = VALID_SECONDARY_ACTIONS
                    .iter()
                    .find(|v| v.eq_ignore_ascii_case(trimmed))
                {
                    if !promoted_secondary.contains(&canonical_sec.to_string()) {
                        promoted_secondary.push(canonical_sec.to_string());
                    }
                } else if let Some(&canonical_pri) = SUPPORTED_PRIMARY_ACTIONS
                    .iter()
                    .find(|v| v.eq_ignore_ascii_case(trimmed))
                {
                    if !filtered_primary.iter().any(|existing: &String| existing == canonical_pri) {
                        filtered_primary.push(canonical_pri.to_string());
                    }
                }
            }
            node.actions = filtered_primary;

            let mut filtered_secondary = Vec::new();
            for act in node.secondary_actions.drain(..).chain(promoted_secondary) {
                let trimmed = act.trim();
                if let Some(&canonical_sec) = VALID_SECONDARY_ACTIONS
                    .iter()
                    .find(|v| v.eq_ignore_ascii_case(trimmed))
                {
                    if !filtered_secondary.iter().any(|existing: &String| existing == canonical_sec) {
                        filtered_secondary.push(canonical_sec.to_string());
                    }
                }
            }
            node.secondary_actions = filtered_secondary;
        }

        node.children = node
            .children
            .into_iter()
            .map(|c| self.filter_actions(c))
            .collect();
        node
    }

    /// Stage 5: Flatten plain static-text children into selectable item ancestors (`ListItem`, `TabItem`, etc.).
    pub fn flatten_into_selectable_ancestor(&self, mut node: UiaNode) -> UiaNode {
        node.children = node
            .children
            .into_iter()
            .map(|c| self.flatten_into_selectable_ancestor(c))
            .collect();

        if node.is_selectable_ancestor() && !node.children.is_empty() {
            let mut absorbed_texts = Vec::new();
            let mut kept_children = Vec::new();
            for child in node.children.drain(..) {
                if child.is_plain_static_text() {
                    if let Some(txt) = child.name {
                        let already_in_name = node
                            .name
                            .as_deref()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&txt) || n.contains(&txt));
                        if !already_in_name && !absorbed_texts.iter().any(|t: &String| t == &txt) {
                            absorbed_texts.push(txt);
                        }
                    }
                } else {
                    kept_children.push(child);
                }
            }

            if !absorbed_texts.is_empty() {
                match &mut node.name {
                    Some(existing) if !existing.is_empty() => {
                        existing.push(' ');
                        existing.push_str(&absorbed_texts.join(" "));
                    }
                    _ => {
                        node.name = Some(absorbed_texts.join(" "));
                    }
                }
            }
            node.children = kept_children;
        }

        node
    }

    /// Stage 6: Prune non-descriptive subtrees (unnamed, non-interactive wrappers with no descriptive descendants).
    pub fn prune_non_descriptive_subtrees(&self, node: UiaNode) -> UiaNode {
        self.prune_non_descriptive_inner(node, true)
            .unwrap_or_else(|| UiaNode::new(0, "Window"))
    }

    fn prune_non_descriptive_inner(&self, mut node: UiaNode, is_root: bool) -> Option<UiaNode> {
        node.children = node
            .children
            .into_iter()
            .filter_map(|c| self.prune_non_descriptive_inner(c, false))
            .collect();

        if !is_root && node.children.is_empty() && !node.has_descriptive_content() {
            return None;
        }
        Some(node)
    }

    /// Stage 7: Prune empty disabled leaf elements that carry no name, value, description, or focus.
    pub fn prune_empty_disabled_elements(&self, node: UiaNode) -> UiaNode {
        self.prune_empty_disabled_inner(node, true)
            .unwrap_or_else(|| UiaNode::new(0, "Window"))
    }

    fn prune_empty_disabled_inner(&self, mut node: UiaNode, is_root: bool) -> Option<UiaNode> {
        node.children = node
            .children
            .into_iter()
            .filter_map(|c| self.prune_empty_disabled_inner(c, false))
            .collect();

        if !is_root
            && !node.enabled
            && !node.focused
            && node.children.is_empty()
            && node.name.is_none()
            && node.value.is_none()
            && node.description.is_none()
            && node.truncation.is_none()
        {
            return None;
        }
        Some(node)
    }

    /// Stage 8: Unwrap single-child generic container groups that have no metadata or actions of their own.
    pub fn merge_single_item_groups(&self, node: UiaNode) -> UiaNode {
        self.merge_single_item_groups_inner(node, true)
    }

    fn merge_single_item_groups_inner(&self, mut node: UiaNode, is_root: bool) -> UiaNode {
        node.children = node
            .children
            .into_iter()
            .map(|c| self.merge_single_item_groups_inner(c, false))
            .collect();

        if !is_root
            && node.is_generic_container()
            && !node.has_descriptive_content()
            && node.children.len() == 1
        {
            return node.children.remove(0);
        }
        node
    }

    /// Stage 9: Flatten nested redundant generic containers of the same role by hoisting grandchildren.
    pub fn flatten_redundant_hierarchy(&self, mut node: UiaNode) -> UiaNode {
        let is_generic = node.is_generic_container();
        let node_role = node.role.clone();
        let mut new_children = Vec::new();
        for child in node.children.drain(..) {
            let child = self.flatten_redundant_hierarchy(child);
            if is_generic
                && child.is_generic_container()
                && child.role.eq_ignore_ascii_case(&node_role)
                && !child.has_descriptive_content()
            {
                new_children.extend(child.children);
            } else {
                new_children.push(child);
            }
        }
        node.children = new_children;
        node
    }

    /// Stage 10: Remove repetitive static text nodes duplicating their parent's name or immediate predecessor.
    pub fn flatten_repetitive_static_text(&self, mut node: UiaNode) -> UiaNode {
        let parent_name = node.name.clone();
        let mut out_children: Vec<UiaNode> = Vec::new();

        for child in node.children.drain(..) {
            let child = self.flatten_repetitive_static_text(child);
            if child.is_plain_static_text() {
                if let Some(ref text) = child.name {
                    if parent_name
                        .as_deref()
                        .is_some_and(|pn| pn.eq_ignore_ascii_case(text))
                    {
                        continue;
                    }
                    if out_children
                        .last()
                        .is_some_and(|prev| {
                            prev.is_plain_static_text()
                                && prev
                                    .name
                                    .as_deref()
                                    .is_some_and(|pt| pt.eq_ignore_ascii_case(text))
                        })
                    {
                        continue;
                    }
                }
            }
            out_children.push(child);
        }

        node.children = out_children;
        node
    }

    /// Stage 11: Merge consecutive plain static-text siblings into a single space-joined `Text` node.
    pub fn merge_text_only_siblings(&self, mut node: UiaNode) -> UiaNode {
        let mut merged: Vec<UiaNode> = Vec::new();

        for child in node.children.drain(..) {
            let child = self.merge_text_only_siblings(child);
            if child.is_plain_static_text() {
                if let Some(last) = merged.last_mut() {
                    if last.is_plain_static_text() {
                        if let Some(next_text) = child.name {
                            match &mut last.name {
                                Some(existing) if !existing.is_empty() => {
                                    existing.push(' ');
                                    existing.push_str(&next_text);
                                }
                                _ => {
                                    last.name = Some(next_text);
                                }
                            }
                            continue;
                        }
                    }
                }
            }
            merged.push(child);
        }

        node.children = merged;
        node
    }
}

fn normalize_inline_text(input: &str) -> Option<String> {
    let collapsed: String = input
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

/// Formatted accessibility tree representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedUiaTree {
    pub header: String,
    pub element_lines: Vec<(Option<u64>, usize, String)>,
    pub focused_line: Option<String>,
    pub selected_text_line: Option<String>,
    pub document_text_line: Option<String>,
}

impl FormattedUiaTree {
    pub fn render_all(&self) -> String {
        let mut lines = Vec::with_capacity(self.element_lines.len() + 4);
        lines.push(self.header.clone());
        for (_, depth, body) in &self.element_lines {
            let indent = "\t".repeat(*depth);
            lines.push(format!("{indent}{body}"));
        }
        if let Some(ref f) = self.focused_line {
            lines.push(f.clone());
        }
        if let Some(ref s) = self.selected_text_line {
            lines.push(s.clone());
        }
        if let Some(ref d) = self.document_text_line {
            lines.push(d.clone());
        }
        lines.join("\n")
    }
}

fn format_node_body(node: &UiaNode) -> String {
    let mut parts = Vec::new();
    match &node.name {
        Some(name) if !name.is_empty() => parts.push(format!("{} \"{}\"", node.role, name)),
        _ => parts.push(node.role.clone()),
    }
    parts.push(format!("ID: {}", node.id));

    if !node.states.is_empty() {
        parts.push(format!("[{}]", node.states.join(", ")));
    }
    if let Some(ref val) = node.value {
        if !val.is_empty() {
            parts.push(format!("Value: \"{val}\""));
        }
    }
    if let Some(ref desc) = node.description {
        if !desc.is_empty() {
            parts.push(format!("Description: \"{desc}\""));
        }
    }
    if !node.secondary_actions.is_empty() {
        parts.push(format!(
            "Secondary Actions: {}",
            node.secondary_actions.join(", ")
        ));
    }
    parts.join(" ")
}

fn collect_formatted_lines(
    node: &UiaNode,
    depth: usize,
    out: &mut Vec<(Option<u64>, usize, String)>,
) {
    out.push((Some(node.id), depth, format_node_body(node)));
    for child in &node.children {
        collect_formatted_lines(child, depth + 1, out);
    }
    if let Some(ref notice) = node.truncation {
        out.push((None, depth + 1, notice.to_string()));
    }
}

/// Format a `UiaSnapshot` into the canonical Windows accessibility text layout.
pub fn format_accessibility_tree(snapshot: &UiaSnapshot) -> FormattedUiaTree {
    let header = format!(
        "Window: \"{}\", App: {}",
        snapshot.window_title, snapshot.app
    );
    let mut element_lines = Vec::new();
    collect_formatted_lines(&snapshot.root, 0, &mut element_lines);

    let focused_line = snapshot.root.find_focused().map(|f| match &f.name {
        Some(name) if !name.is_empty() => {
            format!("The focused UI element is {} \"{}\" (ID: {})", f.role, name, f.id)
        }
        _ => format!("The focused UI element is {} (ID: {})", f.role, f.id),
    });

    let selected_text_line = snapshot
        .selected_text
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| format!("Selected text: {s}"));

    let document_text_line = snapshot
        .document_text
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| format!("Document text: {s}"));

    FormattedUiaTree {
        header,
        element_lines,
        focused_line,
        selected_text_line,
        document_text_line,
    }
}

/// Output of `WindowsAccessibilityTreeRevision::render`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionRenderOutput {
    pub text: String,
    pub unchanged: bool,
    pub truncated: bool,
    pub remaining_elements: usize,
    pub removed_ids: Vec<u64>,
    pub focused_element: Option<String>,
    pub selected_text: Option<String>,
    pub document_text: Option<String>,
}

/// Per-window revision state supporting incremental diffing (`~` markers & removed IDs)
/// and deterministic element-level payload pagination.
#[derive(Debug, Clone, Default)]
pub struct WindowsAccessibilityTreeRevision {
    last_window_title: Option<String>,
    last_nodes: BTreeMap<u64, String>,
    last_focused: Option<String>,
    last_selected_text: Option<String>,
    last_document_text: Option<String>,
    pending_header: Option<String>,
    pending_lines: Vec<String>,
    pending_footer: Vec<String>,
    pending_cursor: usize,
    has_revision: bool,
}

impl WindowsAccessibilityTreeRevision {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_pending_pages(&self) -> bool {
        self.pending_cursor < self.pending_lines.len()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Format a snapshot with optional diffing against the prior revision and payload pagination.
    ///
    /// When `request_next_page` is `true` (e.g. `include_text=true && include_screenshot=false`)
    /// and a prior response had truncated elements remaining, returns the next page directly.
    pub fn render(
        &mut self,
        snapshot: &UiaSnapshot,
        disable_diff: bool,
        max_chars: usize,
        request_next_page: bool,
    ) -> RevisionRenderOutput {
        if request_next_page && self.has_pending_pages() {
            return self.emit_next_page(max_chars);
        }

        let formatted = format_accessibility_tree(snapshot);
        let mut current_nodes = BTreeMap::new();
        for (id_opt, _depth, body) in &formatted.element_lines {
            if let Some(id) = id_opt {
                current_nodes.insert(*id, body.clone());
            }
        }

        let mut removed_ids = Vec::new();
        let mut rendered_element_lines = Vec::new();

        if !disable_diff && self.has_revision {
            let mut changed_ids = BTreeSet::new();
            for (id, body) in &current_nodes {
                match self.last_nodes.get(id) {
                    Some(prev) if prev == body => {}
                    _ => {
                        changed_ids.insert(*id);
                    }
                }
            }
            for prev_id in self.last_nodes.keys() {
                if !current_nodes.contains_key(prev_id) {
                    removed_ids.push(*prev_id);
                }
            }

            let metadata_changed = self.last_focused != formatted.focused_line
                || self.last_selected_text != formatted.selected_text_line
                || self.last_document_text != formatted.document_text_line
                || self.last_window_title.as_deref() != Some(snapshot.window_title.as_str());

            if changed_ids.is_empty() && removed_ids.is_empty() && !metadata_changed {
                self.pending_lines.clear();
                self.pending_footer.clear();
                self.pending_cursor = 0;
                return RevisionRenderOutput {
                    text: format!(
                        "There has been no change in the accessibility tree for Window: \"{}\"",
                        snapshot.window_title
                    ),
                    unchanged: true,
                    truncated: false,
                    remaining_elements: 0,
                    removed_ids: Vec::new(),
                    focused_element: formatted.focused_line,
                    selected_text: snapshot.selected_text.clone(),
                    document_text: snapshot.document_text.clone(),
                };
            }

            for (id_opt, depth, body) in &formatted.element_lines {
                let indent = "\t".repeat(*depth);
                let is_changed = id_opt.is_some_and(|id| changed_ids.contains(&id));
                if is_changed {
                    rendered_element_lines.push(format!("{indent}~ {body}"));
                } else {
                    rendered_element_lines.push(format!("{indent}{body}"));
                }
            }
        } else {
            for (_, depth, body) in &formatted.element_lines {
                let indent = "\t".repeat(*depth);
                rendered_element_lines.push(format!("{indent}{body}"));
            }
        }

        let mut footer = Vec::new();
        if !removed_ids.is_empty() {
            let joined = removed_ids
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            footer.push(format!("Removed element IDs: {joined}"));
        }
        if let Some(ref f) = formatted.focused_line {
            footer.push(f.clone());
        }
        if let Some(ref s) = formatted.selected_text_line {
            footer.push(s.clone());
        }
        if let Some(ref d) = formatted.document_text_line {
            footer.push(d.clone());
        }

        self.last_window_title = Some(snapshot.window_title.clone());
        self.last_nodes = current_nodes;
        self.last_focused = formatted.focused_line.clone();
        self.last_selected_text = formatted.selected_text_line.clone();
        self.last_document_text = formatted.document_text_line.clone();
        self.has_revision = true;

        self.pending_header = Some(formatted.header);
        self.pending_lines = rendered_element_lines;
        self.pending_footer = footer;
        self.pending_cursor = 0;

        let mut page = self.emit_next_page(max_chars);
        page.removed_ids = removed_ids;
        page.focused_element = formatted.focused_line;
        page.selected_text = snapshot.selected_text.clone();
        page.document_text = snapshot.document_text.clone();
        page
    }

    fn emit_next_page(&mut self, max_chars: usize) -> RevisionRenderOutput {
        let mut out_lines = Vec::new();
        let mut used_chars = 0usize;

        if let Some(ref hdr) = self.pending_header {
            out_lines.push(hdr.clone());
            used_chars += hdr.len() + 1;
        }

        let mut emitted_elements = 0usize;
        while self.pending_cursor < self.pending_lines.len() {
            let line = &self.pending_lines[self.pending_cursor];
            let next_len = used_chars + line.len() + 1;
            if emitted_elements > 0 && max_chars > 0 && next_len > max_chars {
                break;
            }
            out_lines.push(line.clone());
            used_chars = next_len;
            emitted_elements += 1;
            self.pending_cursor += 1;
        }

        let remaining = self.pending_lines.len().saturating_sub(self.pending_cursor);
        let truncated = remaining > 0;

        if truncated {
            out_lines.push(format!(
                "... [accessibility tree truncated: {remaining} additional elements remain; call get_window_state with include_text=true and include_screenshot=false to retrieve the next page]"
            ));
        } else {
            out_lines.extend(self.pending_footer.iter().cloned());
        }

        RevisionRenderOutput {
            text: out_lines.join("\n"),
            unchanged: false,
            truncated,
            remaining_elements: remaining,
            removed_ids: Vec::new(),
            focused_element: self.last_focused.clone(),
            selected_text: self
                .last_selected_text
                .as_deref()
                .and_then(|s| s.strip_prefix("Selected text: "))
                .map(ToOwned::to_owned),
            document_text: self
                .last_document_text
                .as_deref()
                .and_then(|s| s.strip_prefix("Document text: "))
                .map(ToOwned::to_owned),
        }
    }
}
