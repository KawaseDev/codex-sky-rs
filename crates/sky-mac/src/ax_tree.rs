//! Accessibility tree representation (`MacUiElement`), 9-stage `UIElementTreeTransformation`
//! pipeline, persistent `UIElementTreeRevision` IDs (`IdentityMatch`), and
//! `UIElementRenderDifference` (`~`, `+`, `-`, Spotify note).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::policy::UrlShortener;

pub const SPOTIFY_BUNDLE_ID: &str = "com.spotify.client";
pub const SPOTIFY_LINK_NOTE: &str = "Note: Spotify links (open.spotify.com) are shown in markdown format; you can use them to identify or navigate directly to tracks, albums, and playlists.";

/// Screen-space bounding frame of an accessibility element.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ElementFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ElementFrame {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn center(self) -> (f64, f64) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }
}

/// macOS `AXUIElement` snapshot node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacUiElement {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subrole: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_ui_element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<ElementFrame>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub settable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<MacUiElement>,
}

fn default_true() -> bool {
    true
}

impl Default for MacUiElement {
    fn default() -> Self {
        Self {
            role: "AXGroup".to_string(),
            subrole: None,
            title: None,
            description: None,
            value: None,
            placeholder: None,
            help: None,
            url: None,
            ax_identifier: None,
            title_ui_element_id: None,
            frame: None,
            enabled: true,
            focused: false,
            selected: false,
            settable: false,
            actions: Vec::new(),
            children: Vec::new(),
        }
    }
}

impl MacUiElement {
    pub fn new(role: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            ..Self::default()
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    pub fn with_frame(mut self, frame: ElementFrame) -> Self {
        self.frame = Some(frame);
        self
    }

    pub fn with_actions(mut self, actions: Vec<String>) -> Self {
        self.actions = actions;
        self
    }

    pub fn with_children(mut self, children: Vec<MacUiElement>) -> Self {
        self.children = children;
        self
    }

    /// Primary human-readable label (title -> description -> value -> placeholder).
    pub fn display_text(&self) -> Option<&str> {
        non_empty(self.title.as_deref())
            .or_else(|| non_empty(self.description.as_deref()))
            .or_else(|| non_empty(self.value.as_deref()))
            .or_else(|| non_empty(self.placeholder.as_deref()))
    }

    /// Whether this element carries any semantic/descriptive information of its own.
    pub fn has_descriptive_content(&self) -> bool {
        non_empty(self.title.as_deref()).is_some()
            || non_empty(self.description.as_deref()).is_some()
            || non_empty(self.value.as_deref()).is_some()
            || non_empty(self.placeholder.as_deref()).is_some()
            || non_empty(self.help.as_deref()).is_some()
            || non_empty(self.url.as_deref()).is_some()
    }

    pub fn is_interactive(&self) -> bool {
        self.settable
            || self.focused
            || !self.actions.is_empty()
            || matches!(
                self.role.as_str(),
                "AXButton"
                    | "AXLink"
                    | "AXTextField"
                    | "AXTextArea"
                    | "AXComboBox"
                    | "AXCheckBox"
                    | "AXRadioButton"
                    | "AXPopUpButton"
                    | "AXMenuButton"
                    | "AXMenuItem"
                    | "AXSlider"
                    | "AXSwitch"
                    | "AXTab"
                    | "AXSearchField"
            )
    }

    pub fn is_generic_container(&self) -> bool {
        matches!(
            self.role.as_str(),
            "AXGroup"
                | "AXGenericElement"
                | "AXSplitGroup"
                | "AXLayoutArea"
                | "AXScrollArea"
                | "AXUnknown"
        )
    }

    pub fn is_structural_root(&self) -> bool {
        matches!(
            self.role.as_str(),
            "AXApplication" | "AXWindow" | "AXSheet" | "AXDialog" | "AXWebArea"
        )
    }

    pub fn is_selectable_container(&self) -> bool {
        self.selected
            || matches!(
                self.role.as_str(),
                "AXRow"
                    | "AXCell"
                    | "AXOutlineRow"
                    | "AXListItem"
                    | "AXMenuItem"
                    | "AXTab"
                    | "AXRadioButton"
            )
    }

    /// Collect all string fields across the subtree (for observed hostname extraction).
    pub fn collect_texts<'a>(&'a self, out: &mut Vec<&'a str>) {
        if let Some(s) = non_empty(self.title.as_deref()) {
            out.push(s);
        }
        if let Some(s) = non_empty(self.description.as_deref()) {
            out.push(s);
        }
        if let Some(s) = non_empty(self.value.as_deref()) {
            out.push(s);
        }
        if let Some(s) = non_empty(self.help.as_deref()) {
            out.push(s);
        }
        if let Some(s) = non_empty(self.url.as_deref()) {
            out.push(s);
        }
        for child in &self.children {
            child.collect_texts(out);
        }
    }
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|t| !t.is_empty())
}

// ---------------------------------------------------------------------------
// 9-Stage `UIElementTreeTransformation` Pipeline
// ---------------------------------------------------------------------------

/// Complete 9-stage macOS accessibility tree simplification pipeline.
#[derive(Debug, Clone)]
pub struct UIElementTreeTransformation {
    url_shortener: UrlShortener,
}

impl Default for UIElementTreeTransformation {
    fn default() -> Self {
        Self::new(UrlShortener::default())
    }
}

impl UIElementTreeTransformation {
    pub fn new(url_shortener: UrlShortener) -> Self {
        Self { url_shortener }
    }

    /// Run all 9 transformation stages in exact order.
    pub fn transform(&self, root: MacUiElement) -> MacUiElement {
        let root = self.associate_title_ui_elements(root);
        let root = self.flatten_into_selectable_ancestor(root);
        let root = self.prune_non_descriptive_subtrees(root);
        let root = self.prune_empty_disabled_elements(root);
        let root = self.merge_single_item_groups(root);
        let root = self.flatten_redundant_hierarchy(root);
        let root = self.flatten_repetitive_static_text(root);
        let root = self.flatten_links_into_markdown_text(root);
        self.merge_text_only_siblings(root)
    }

    /// Stage 1: Associate `AXTitleUIElement` labels with their target controls and remove duplicate labels.
    pub fn associate_title_ui_elements(&self, mut node: MacUiElement) -> MacUiElement {
        let mut label_by_id: HashMap<String, String> = HashMap::new();
        for child in &node.children {
            if let Some(ref ax_id) = child.ax_identifier {
                if let Some(text) = child.display_text() {
                    label_by_id.insert(ax_id.clone(), text.to_string());
                }
            }
        }

        let mut consumed_label_ids: HashSet<String> = HashSet::new();
        for child in &mut node.children {
            if non_empty(child.title.as_deref()).is_none() {
                if let Some(ref title_ref) = child.title_ui_element_id {
                    if let Some(label_text) = label_by_id.get(title_ref) {
                        child.title = Some(label_text.clone());
                        consumed_label_ids.insert(title_ref.clone());
                    }
                }
            }
        }

        node.children = node
            .children
            .into_iter()
            .filter(|child| {
                let is_consumed = child
                    .ax_identifier
                    .as_ref()
                    .is_some_and(|id| consumed_label_ids.contains(id))
                    && child.role == "AXStaticText"
                    && !child.is_interactive();
                !is_consumed
            })
            .map(|child| self.associate_title_ui_elements(child))
            .collect();

        node
    }

    /// Stage 2: Flatten pure non-interactive descriptive descendants into selectable ancestors (`AXRow`, `AXCell`, etc.).
    pub fn flatten_into_selectable_ancestor(&self, mut node: MacUiElement) -> MacUiElement {
        node.children = node
            .children
            .into_iter()
            .map(|c| self.flatten_into_selectable_ancestor(c))
            .collect();

        if node.is_selectable_container() && !node.children.is_empty() {
            let all_non_interactive = node.children.iter().all(is_purely_descriptive_subtree);
            if all_non_interactive {
                let mut parts = Vec::new();
                if let Some(t) = non_empty(node.title.as_deref()) {
                    parts.push(t.to_string());
                }
                for child in &node.children {
                    collect_flat_labels(child, &mut parts);
                }
                if !parts.is_empty() {
                    let deduped = dedupe_adjacent_strings(parts);
                    node.title = Some(deduped.join(" — "));
                }
                node.children.clear();
            }
        }

        node
    }

    /// Stage 3: Bottom-up pruning of subtrees with no descriptive content, actions, focus, or selection.
    pub fn prune_non_descriptive_subtrees(&self, mut node: MacUiElement) -> MacUiElement {
        node.children = node
            .children
            .into_iter()
            .map(|c| self.prune_non_descriptive_subtrees(c))
            .filter(|c| {
                c.has_descriptive_content()
                    || c.is_interactive()
                    || c.selected
                    || !c.children.is_empty()
                    || c.is_structural_root()
            })
            .collect();
        node
    }

    /// Stage 4: Drop disabled leaf elements that have no descriptive attributes.
    pub fn prune_empty_disabled_elements(&self, mut node: MacUiElement) -> MacUiElement {
        node.children = node
            .children
            .into_iter()
            .map(|c| self.prune_empty_disabled_elements(c))
            .filter(|c| {
                let empty_disabled_leaf =
                    !c.enabled && c.children.is_empty() && !c.has_descriptive_content();
                !empty_disabled_leaf
            })
            .collect();
        node
    }

    /// Stage 5: Collapse generic container groups wrapping a single child.
    pub fn merge_single_item_groups(&self, mut node: MacUiElement) -> MacUiElement {
        node.children = node
            .children
            .into_iter()
            .map(|c| self.merge_single_item_groups(c))
            .collect();

        if node.is_generic_container()
            && !node.has_descriptive_content()
            && !node.is_interactive()
            && !node.selected
            && node.children.len() == 1
        {
            let mut only_child = node.children.pop().expect("len == 1");
            if only_child.frame.is_none() {
                only_child.frame = node.frame;
            }
            return only_child;
        }

        node
    }

    /// Stage 6: Splice children of redundant nested unlabelled containers directly into their parent.
    pub fn flatten_redundant_hierarchy(&self, mut node: MacUiElement) -> MacUiElement {
        let mut flattened = Vec::with_capacity(node.children.len());
        for child in node.children {
            let child = self.flatten_redundant_hierarchy(child);
            if child.is_generic_container()
                && !child.has_descriptive_content()
                && !child.is_interactive()
                && !child.selected
                && !child.children.is_empty()
            {
                flattened.extend(child.children);
            } else {
                flattened.push(child);
            }
        }
        node.children = flattened;
        node
    }

    /// Stage 7: Remove consecutive duplicate `AXStaticText` siblings and text duplicating its parent's title/value.
    pub fn flatten_repetitive_static_text(&self, mut node: MacUiElement) -> MacUiElement {
        let parent_text = node.display_text().map(str::to_string);
        let mut out: Vec<MacUiElement> = Vec::with_capacity(node.children.len());
        let mut prev_static: Option<String> = None;

        for child in node.children {
            let child = self.flatten_repetitive_static_text(child);
            if child.role == "AXStaticText"
                && !child.is_interactive()
                && child.children.is_empty()
            {
                if let Some(txt) = child.display_text() {
                    if parent_text.as_deref() == Some(txt) {
                        continue;
                    }
                    if prev_static.as_deref() == Some(txt) {
                        continue;
                    }
                    prev_static = Some(txt.to_string());
                    out.push(child);
                    continue;
                }
            }
            prev_static = None;
            out.push(child);
        }

        node.children = out;
        node
    }

    /// Stage 8: Format inline `AXLink` nodes as `[label](url)` markdown text.
    pub fn flatten_links_into_markdown_text(&self, mut node: MacUiElement) -> MacUiElement {
        node.children = node
            .children
            .into_iter()
            .map(|c| self.flatten_links_into_markdown_text(c))
            .collect();

        // Collapse AXStaticText children inside an AXLink into the link's own title.
        if node.role == "AXLink"
            && !node.children.is_empty()
            && node
                .children
                .iter()
                .all(|c| c.role == "AXStaticText" && c.children.is_empty())
        {
            let combined: Vec<&str> = node
                .children
                .iter()
                .filter_map(MacUiElement::display_text)
                .collect();
            if non_empty(node.title.as_deref()).is_none() && !combined.is_empty() {
                node.title = Some(combined.join(" "));
            }
            node.children.clear();
        }

        // Convert inline AXLink nodes adjacent to AXStaticText siblings (or inside inline text/link groups)
        // into markdown `[label](short_url)` text nodes so stage 9 can merge them cleanly.
        let is_plain_static = |c: &MacUiElement| {
            c.role == "AXStaticText" && !c.is_interactive() && c.children.is_empty()
        };
        let child_len = node.children.len();
        let convert_flags: Vec<bool> = (0..child_len)
            .map(|i| {
                let c = &node.children[i];
                if c.role != "AXLink" || !c.children.is_empty() || c.focused || non_empty(c.url.as_deref()).is_none() {
                    return false;
                }
                let prev_text = i > 0 && is_plain_static(&node.children[i - 1]);
                let next_text = i + 1 < child_len && is_plain_static(&node.children[i + 1]);
                prev_text || next_text
            })
            .collect();

        for (child, should_convert) in node.children.iter_mut().zip(convert_flags) {
            if should_convert {
                if let Some(raw_url) = non_empty(child.url.as_deref()).map(str::to_string) {
                    let short_url = self.url_shortener.shorten(&raw_url);
                    let label = child
                        .display_text()
                        .unwrap_or(short_url.as_str())
                        .to_string();
                    child.role = "AXStaticText".to_string();
                    child.value = Some(format!("[{label}]({short_url})"));
                    child.title = None;
                    child.actions.clear();
                }
            }
        }
        if node.role == "AXLink" {
            // Standalone clickable link: shorten its URL for readability.
            if let Some(raw_url) = non_empty(node.url.as_deref()).map(str::to_string) {
                node.url = Some(self.url_shortener.shorten(&raw_url));
            }
        }

        node
    }

    /// Stage 9: Merge adjacent plain `AXStaticText` siblings into a single `AXStaticText` node.
    pub fn merge_text_only_siblings(&self, mut node: MacUiElement) -> MacUiElement {
        let mut merged: Vec<MacUiElement> = Vec::with_capacity(node.children.len());

        for child in node.children {
            let child = self.merge_text_only_siblings(child);
            let is_plain_text = child.role == "AXStaticText"
                && !child.is_interactive()
                && !child.selected
                && child.children.is_empty()
                && child.display_text().is_some();

            if is_plain_text {
                if let Some(last) = merged.last_mut() {
                    let last_plain_text = last.role == "AXStaticText"
                        && !last.is_interactive()
                        && !last.selected
                        && last.children.is_empty()
                        && last.display_text().is_some();

                    if last_plain_text {
                        let prev = last.display_text().unwrap_or_default().to_string();
                        let next = child.display_text().unwrap_or_default();
                        let sep = if prev.contains('\n') || next.contains('\n') {
                            "\n"
                        } else {
                            " "
                        };
                        last.value = Some(format!("{prev}{sep}{next}"));
                        last.title = None;
                        continue;
                    }
                }
            }

            merged.push(child);
        }

        node.children = merged;
        node
    }
}

fn is_purely_descriptive_subtree(el: &MacUiElement) -> bool {
    if el.is_interactive() {
        return false;
    }
    let ok_role = matches!(
        el.role.as_str(),
        "AXStaticText" | "AXImage" | "AXGroup" | "AXGenericElement" | "AXUnknown"
    );
    ok_role && el.children.iter().all(is_purely_descriptive_subtree)
}

fn collect_flat_labels(el: &MacUiElement, out: &mut Vec<String>) {
    if let Some(txt) = el.display_text() {
        out.push(txt.to_string());
    }
    for child in &el.children {
        collect_flat_labels(child, out);
    }
}

fn dedupe_adjacent_strings(items: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        if out.last().map(String::as_str) != Some(item.as_str()) {
            out.push(item);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Persistent Element IDs (`UIElementTreeRevision`, `IdentityMatch`) & Diffing
// ---------------------------------------------------------------------------

/// How an element in a new revision was matched to an existing element ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityMatch {
    /// Matched via explicit `ax_identifier` + role.
    Identifier,
    /// Matched via `(parent_id, role, subrole, title, description, url, sibling_index)`.
    Exact,
    /// Matched via `(parent_id, role, title/placeholder)` despite value/state updates.
    Semantic,
    /// No prior match; assigned a new monotonic integer ID.
    New,
}

#[derive(Debug, Clone, PartialEq)]
struct RevisionEntry {
    id: u64,
    parent_id: Option<u64>,
    depth: usize,
    sibling_index: usize,
    element: MacUiElement,
    rendered_line: String,
    match_kind: IdentityMatch,
}

/// Output of comparing two accessibility tree revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UIElementRenderDifference {
    pub text: String,
    pub changed: bool,
    pub added_ids: Vec<u64>,
    pub modified_ids: Vec<u64>,
    pub removed_ids: Vec<u64>,
}

/// Maintains persistent monotonic integer element IDs across accessibility tree snapshots
/// and computes full renders or compact `~`/`+`/`-` diffs.
#[derive(Debug, Clone)]
pub struct UIElementTreeRevision {
    next_id: u64,
    revision_count: u64,
    entries: Vec<RevisionEntry>,
    by_id: HashMap<u64, MacUiElement>,
}

impl Default for UIElementTreeRevision {
    fn default() -> Self {
        Self::new()
    }
}

impl UIElementTreeRevision {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            revision_count: 0,
            entries: Vec::new(),
            by_id: HashMap::new(),
        }
    }

    pub fn revision_count(&self) -> u64 {
        self.revision_count
    }

    pub fn get_element(&self, id: u64) -> Option<&MacUiElement> {
        self.by_id.get(&id)
    }

    pub fn get_element_by_str(&self, id: &str) -> Option<&MacUiElement> {
        id.trim().parse::<u64>().ok().and_then(|n| self.by_id.get(&n))
    }

    pub fn current_ids(&self) -> Vec<u64> {
        self.entries.iter().map(|e| e.id).collect()
    }

    /// Commit a new transformed accessibility tree, assigning persistent IDs via `IdentityMatch`,
    /// and return either a full render or a `UIElementRenderDifference`.
    pub fn update(
        &mut self,
        app_name: &str,
        bundle_id: Option<&str>,
        root: &MacUiElement,
        disable_diff: bool,
    ) -> UIElementRenderDifference {
        let had_previous = self.revision_count > 0;
        let prev_entries = std::mem::take(&mut self.entries);
        let prev_by_id: HashMap<u64, &RevisionEntry> =
            prev_entries.iter().map(|e| (e.id, e)).collect();

        let mut used_prev_ids: HashSet<u64> = HashSet::new();
        let mut new_entries: Vec<RevisionEntry> = Vec::new();
        let mut new_by_id: HashMap<u64, MacUiElement> = HashMap::new();

        self.assign_recursive(
            root,
            None,
            0,
            0,
            &prev_entries,
            &mut used_prev_ids,
            &mut new_entries,
            &mut new_by_id,
        );

        let has_spotify_link = bundle_id.is_some_and(|b| b.eq_ignore_ascii_case(SPOTIFY_BUNDLE_ID))
            || new_entries.iter().any(|e| {
                e.rendered_line.contains("open.spotify.com")
                    || e.element
                        .url
                        .as_deref()
                        .is_some_and(|u| u.contains("open.spotify.com"))
            });

        let mut added_ids = Vec::new();
        let mut modified_ids = Vec::new();
        let mut removed_ids_set: BTreeSet<u64> = BTreeSet::new();

        for prev in &prev_entries {
            if !new_by_id.contains_key(&prev.id) {
                removed_ids_set.insert(prev.id);
            }
        }
        let removed_ids: Vec<u64> = removed_ids_set.into_iter().collect();

        for entry in &new_entries {
            match prev_by_id.get(&entry.id) {
                None => added_ids.push(entry.id),
                Some(prev) if prev.rendered_line != entry.rendered_line => {
                    modified_ids.push(entry.id);
                }
                Some(_) => {}
            }
        }

        let changed = !had_previous
            || !added_ids.is_empty()
            || !modified_ids.is_empty()
            || !removed_ids.is_empty();

        let mut text = if !had_previous || disable_diff {
            let mut lines = Vec::with_capacity(new_entries.len());
            for entry in &new_entries {
                lines.push(format!("{}{}", "  ".repeat(entry.depth), entry.rendered_line));
            }
            lines.join("\n")
        } else if !changed {
            format!("There has been no change in the accessibility tree for {app_name}.")
        } else {
            let mut lines = vec![format!(
                "The following is a diff from the previous accessibility tree for {app_name}:"
            )];
            let added_set: HashSet<u64> = added_ids.iter().copied().collect();
            let modified_set: HashSet<u64> = modified_ids.iter().copied().collect();

            for entry in &new_entries {
                let indent = "  ".repeat(entry.depth);
                if added_set.contains(&entry.id) {
                    lines.push(format!("+ {indent}{}", entry.rendered_line));
                } else if modified_set.contains(&entry.id) {
                    lines.push(format!("~ {indent}{}", entry.rendered_line));
                }
            }
            for &rem_id in &removed_ids {
                if let Some(prev) = prev_by_id.get(&rem_id) {
                    let indent = "  ".repeat(prev.depth);
                    lines.push(format!("- {indent}{}", prev.rendered_line));
                }
            }
            if !removed_ids.is_empty() {
                let list = removed_ids
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("Removed element IDs: {list}"));
            }
            lines.join("\n")
        };

        if has_spotify_link {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(SPOTIFY_LINK_NOTE);
        }

        self.revision_count += 1;
        self.entries = new_entries;
        self.by_id = new_by_id;

        UIElementRenderDifference {
            text,
            changed,
            added_ids,
            modified_ids,
            removed_ids,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn assign_recursive(
        &mut self,
        node: &MacUiElement,
        parent_id: Option<u64>,
        depth: usize,
        sibling_index: usize,
        prev_entries: &[RevisionEntry],
        used_prev_ids: &mut HashSet<u64>,
        out_entries: &mut Vec<RevisionEntry>,
        out_by_id: &mut HashMap<u64, MacUiElement>,
    ) {
        let (id, match_kind) =
            self.match_or_allocate(node, parent_id, sibling_index, prev_entries, used_prev_ids);
        let rendered_line = render_element_line(id, node);

        out_entries.push(RevisionEntry {
            id,
            parent_id,
            depth,
            sibling_index,
            element: node.clone(),
            rendered_line,
            match_kind,
        });
        out_by_id.insert(id, node.clone());

        for (idx, child) in node.children.iter().enumerate() {
            self.assign_recursive(
                child,
                Some(id),
                depth + 1,
                idx,
                prev_entries,
                used_prev_ids,
                out_entries,
                out_by_id,
            );
        }
    }

    fn match_or_allocate(
        &mut self,
        node: &MacUiElement,
        parent_id: Option<u64>,
        sibling_index: usize,
        prev_entries: &[RevisionEntry],
        used_prev_ids: &mut HashSet<u64>,
    ) -> (u64, IdentityMatch) {
        // 1. Identifier match (ax_identifier + role)
        if let Some(ref ax_id) = node.ax_identifier {
            if let Some(prev) = prev_entries.iter().find(|p| {
                !used_prev_ids.contains(&p.id)
                    && p.element.role == node.role
                    && p.element.ax_identifier.as_deref() == Some(ax_id.as_str())
            }) {
                used_prev_ids.insert(prev.id);
                return (prev.id, IdentityMatch::Identifier);
            }
        }

        // 2. Exact match on parent + role + subrole + title + description + url + sibling_index
        if let Some(prev) = prev_entries.iter().find(|p| {
            !used_prev_ids.contains(&p.id)
                && p.parent_id == parent_id
                && p.sibling_index == sibling_index
                && p.element.role == node.role
                && p.element.subrole == node.subrole
                && p.element.title == node.title
                && p.element.description == node.description
                && p.element.url == node.url
                && (node.role != "AXStaticText" || p.element.value == node.value)
        }) {
            used_prev_ids.insert(prev.id);
            return (prev.id, IdentityMatch::Exact);
        }

        // 3. Semantic match on parent + role + (title or placeholder or structural root)
        if let Some(prev) = prev_entries.iter().find(|p| {
            !used_prev_ids.contains(&p.id)
                && p.parent_id == parent_id
                && p.element.role == node.role
                && ((non_empty(node.title.as_deref()).is_some()
                    && p.element.title == node.title)
                    || (non_empty(node.placeholder.as_deref()).is_some()
                        && p.element.placeholder == node.placeholder)
                    || (node.is_structural_root() && p.sibling_index == sibling_index))
        }) {
            used_prev_ids.insert(prev.id);
            return (prev.id, IdentityMatch::Semantic);
        }

        let id = self.next_id;
        self.next_id += 1;
        (id, IdentityMatch::New)
    }

    pub fn last_match_kind(&self, id: u64) -> Option<IdentityMatch> {
        self.entries.iter().find(|e| e.id == id).map(|e| e.match_kind)
    }
}

fn render_element_line(id: u64, el: &MacUiElement) -> String {
    let mut parts = vec![format!("[{id}]"), el.role.clone()];
    if let Some(sub) = non_empty(el.subrole.as_deref()) {
        parts.push(format!("({sub})"));
    }
    if let Some(title) = non_empty(el.title.as_deref()) {
        parts.push(format!("\"{}\"", escape_inline(title)));
    }
    if let Some(desc) = non_empty(el.description.as_deref()) {
        if el.title.as_deref() != Some(desc) {
            parts.push(format!("desc=\"{}\"", escape_inline(desc)));
        }
    }
    if let Some(val) = non_empty(el.value.as_deref()) {
        parts.push(format!("value=\"{}\"", escape_inline(val)));
    }
    if let Some(ph) = non_empty(el.placeholder.as_deref()) {
        parts.push(format!("placeholder=\"{}\"", escape_inline(ph)));
    }
    if let Some(url) = non_empty(el.url.as_deref()) {
        parts.push(format!("url=\"{}\"", escape_inline(url)));
    }
    if let Some(help) = non_empty(el.help.as_deref()) {
        parts.push(format!("help=\"{}\"", escape_inline(help)));
    }

    let mut flags = Vec::new();
    if !el.enabled {
        flags.push("disabled");
    }
    if el.focused {
        flags.push("focused");
    }
    if el.selected {
        flags.push("selected");
    }
    if el.settable {
        flags.push("settable");
    }
    if !flags.is_empty() {
        parts.push(format!("[{}]", flags.join(", ")));
    }
    if !el.actions.is_empty() {
        parts.push(format!("actions=[{}]", el.actions.join(",")));
    }

    parts.join(" ")
}

fn escape_inline(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_stage_pipeline_transforms_and_simplifies_tree() {
        let mut label = MacUiElement::new("AXStaticText").with_value("Username");
        label.ax_identifier = Some("lbl-user".to_string());

        let mut field = MacUiElement::new("AXTextField");
        field.title_ui_element_id = Some("lbl-user".to_string());
        field.settable = true;

        let mut disabled_empty = MacUiElement::new("AXButton");
        disabled_empty.enabled = false;

        let link_container = MacUiElement::new("AXGroup").with_children(vec![
            MacUiElement::new("AXStaticText").with_value("Listen on"),
            MacUiElement::new("AXLink")
                .with_title("Spotify")
                .with_url("https://open.spotify.com/track/42?si=trackme"),
            MacUiElement::new("AXStaticText").with_value("now"),
        ]);

        let repetitive_text = MacUiElement::new("AXGroup").with_children(vec![
            MacUiElement::new("AXStaticText").with_value("Repeated"),
            MacUiElement::new("AXStaticText").with_value("Repeated"),
            MacUiElement::new("AXStaticText").with_value("Tail"),
        ]);

        let row = MacUiElement::new("AXRow").with_children(vec![
            MacUiElement::new("AXStaticText").with_value("Song Title"),
            MacUiElement::new("AXStaticText").with_value("Artist Name"),
        ]);

        // Wrap single-item group inside redundant empty group
        let wrapped = MacUiElement::new("AXGroup").with_children(vec![
            MacUiElement::new("AXGroup").with_children(vec![
                MacUiElement::new("AXGroup"), // empty non-descriptive -> pruned
                disabled_empty,               // empty disabled -> pruned
                label,
                field,
                link_container,
                repetitive_text,
                row,
            ]),
        ]);

        let root = MacUiElement::new("AXWindow")
            .with_title("Main")
            .with_children(vec![wrapped]);

        let tx = UIElementTreeTransformation::default();
        let out = tx.transform(root);

        assert_eq!(out.role, "AXWindow");
        // Field picked up title from associated AXStaticText label
        let found_field = out
            .children
            .iter()
            .find(|c| c.role == "AXTextField")
            .expect("field preserved");
        assert_eq!(found_field.title.as_deref(), Some("Username"));

        // Links flattened into markdown and merged with sibling text
        let has_markdown_link = out.children.iter().any(|c| {
            c.display_text()
                .is_some_and(|t| t.contains("[Spotify](https://open.spotify.com/track/42)"))
        });
        assert!(has_markdown_link, "expected markdown link in {out:#?}");

        // Repetitive static text deduped & merged ("Repeated Tail", not "Repeated Repeated Tail")
        let has_deduped = out.children.iter().any(|c| {
            c.display_text()
                .is_some_and(|t| t.contains("Repeated Tail") && !t.contains("Repeated Repeated"))
        });
        assert!(has_deduped, "expected deduped text in {out:#?}");

        // Selectable row flattened its static text children
        let found_row = out
            .children
            .iter()
            .find(|c| c.role == "AXRow")
            .expect("row preserved");
        assert!(found_row.children.is_empty());
        assert_eq!(found_row.title.as_deref(), Some("Song Title — Artist Name"));
    }

    #[test]
    fn revision_tracks_persistent_ids_diff_markers_and_spotify_note() {
        let mut rev = UIElementTreeRevision::new();

        let tree_v1 = MacUiElement::new("AXWindow")
            .with_title("Spotify")
            .with_children(vec![
                MacUiElement::new("AXButton").with_title("Play"),
                MacUiElement::new("AXStaticText").with_value("Track A"),
            ]);

        let first = rev.update("Spotify", Some(SPOTIFY_BUNDLE_ID), &tree_v1, false);
        assert!(first.changed);
        assert!(first.text.contains("[1] AXWindow \"Spotify\""));
        assert!(first.text.contains("[2] AXButton \"Play\""));
        assert!(first.text.contains("open.spotify.com"));

        // Identical revision -> exact no-change message
        let same = rev.update("Spotify", Some(SPOTIFY_BUNDLE_ID), &tree_v1, false);
        assert!(!same.changed);
        assert!(
            same.text
                .starts_with("There has been no change in the accessibility tree for Spotify.")
        );

        // Modify Play button (focused=true), remove Track A, add Track B
        let mut play_focused = MacUiElement::new("AXButton").with_title("Play");
        play_focused.focused = true;
        let tree_v2 = MacUiElement::new("AXWindow")
            .with_title("Spotify")
            .with_children(vec![
                play_focused,
                MacUiElement::new("AXStaticText").with_value("Track B"),
            ]);

        let diff = rev.update("Spotify", Some(SPOTIFY_BUNDLE_ID), &tree_v2, false);
        assert!(diff.changed);
        assert!(
            diff.text
                .starts_with("The following is a diff from the previous accessibility tree for Spotify:")
        );
        assert!(diff.text.contains("~   [2] AXButton \"Play\" [focused]"));
        assert!(diff.text.contains("+   [4] AXStaticText value=\"Track B\""));
        assert!(diff.text.contains("-   [3] AXStaticText value=\"Track A\""));
        assert!(diff.text.contains("Removed element IDs: 3"));
        assert_eq!(diff.modified_ids, vec![2]);
        assert_eq!(diff.removed_ids, vec![3]);
        assert_eq!(diff.added_ids, vec![4]);
    }
}
