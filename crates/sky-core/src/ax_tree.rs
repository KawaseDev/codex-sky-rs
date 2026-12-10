use sky_protocol::{AccessibilityNode, AccessibilityState, Window};

fn is_container(role: &str) -> bool {
    matches!(
        role.to_ascii_lowercase().as_str(),
        "group" | "panel" | "filler" | "section" | "generic"
    )
}

fn is_text(role: &str) -> bool {
    matches!(
        role.to_ascii_lowercase().as_str(),
        "text" | "static" | "label"
    )
}

fn is_ignored_action(action: &str) -> bool {
    matches!(
        action.trim().to_ascii_lowercase().as_str(),
        "dodefault" | "clickancestor" | "showcontextmenu" | "scrolltovisible"
    )
}

fn is_interactive_state(state: AccessibilityState) -> bool {
    matches!(
        state,
        AccessibilityState::Focusable
            | AccessibilityState::Focused
            | AccessibilityState::Editable
            | AccessibilityState::Selected
            | AccessibilityState::Checkable
            | AccessibilityState::Checked
            | AccessibilityState::Indeterminate
            | AccessibilityState::Expanded
    )
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role.to_ascii_lowercase().as_str(),
        "push button"
            | "button"
            | "toggle button"
            | "check box"
            | "radio button"
            | "entry"
            | "password text"
            | "link"
            | "menu item"
            | "check menu item"
            | "radio menu item"
            | "combo box"
            | "slider"
            | "spin button"
            | "scroll bar"
            | "scroll pane"
            | "viewport"
    )
}

fn is_interactive(node: &AccessibilityNode) -> bool {
    if let Some(actions) = &node.actions {
        if actions
            .iter()
            .any(|a| !a.trim().is_empty() && !is_ignored_action(a))
        {
            return true;
        }
    }
    if let Some(states) = &node.states {
        if states.iter().copied().any(is_interactive_state) {
            return true;
        }
    }
    is_interactive_role(&node.role)
}

fn is_x11_node(node: &AccessibilityNode) -> bool {
    let native_or_id = node.native_id.as_deref().unwrap_or(&node.id);
    native_or_id.starts_with("x11:")
}

fn text_parts(node: &AccessibilityNode) -> Vec<(Option<&'static str>, String)> {
    let mut parts: Vec<(Option<&'static str>, String)> = Vec::new();
    let candidates: [(Option<&'static str>, Option<&str>); 3] = [
        (None, node.name.as_deref()),
        (Some("Description"), node.description.as_deref()),
        (Some("Value"), node.value.as_deref()),
    ];

    for (label, raw) in candidates {
        if let Some(text) = raw {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            if parts.iter().any(|(_, existing)| existing == trimmed) {
                continue;
            }
            parts.push((label, trimmed.to_string()));
        }
    }

    parts
}

fn has_content(node: &AccessibilityNode) -> bool {
    if !text_parts(node).is_empty() {
        return true;
    }
    matches!(node.role.to_ascii_lowercase().as_str(), "image" | "icon")
}

fn has_interactive_descendant(children: &[AccessibilityNode]) -> bool {
    children
        .iter()
        .any(|c| is_interactive(c) || has_interactive_descendant(&c.children))
}

fn strip_redundant_text_children(
    parent_parts: &[(Option<&'static str>, String)],
    children: &mut Vec<AccessibilityNode>,
) {
    if parent_parts.is_empty() || has_interactive_descendant(children) {
        return;
    }

    loop {
        let mut changed = false;
        let mut next = Vec::with_capacity(children.len());
        for child in std::mem::take(children) {
            if is_text(&child.role) && !is_interactive(&child) && !is_x11_node(&child) {
                let cparts = text_parts(&child);
                let all_substrings = cparts.iter().all(|(_, ct)| {
                    parent_parts
                        .iter()
                        .any(|(_, pt)| pt.contains(ct.as_str()))
                });
                if all_substrings {
                    next.extend(child.children);
                    changed = true;
                    continue;
                }
            }
            next.push(child);
        }
        *children = next;
        if !changed {
            break;
        }
    }
}

fn is_leaf_non_interactive_text(node: &AccessibilityNode) -> bool {
    is_text(&node.role) && !is_interactive(node) && node.children.is_empty() && !is_x11_node(node)
}

fn merge_adjacent_leaf_text(children: &mut Vec<AccessibilityNode>) {
    let mut merged: Vec<AccessibilityNode> = Vec::with_capacity(children.len());
    let mut run: Vec<AccessibilityNode> = Vec::new();

    let flush_run = |run: &mut Vec<AccessibilityNode>, out: &mut Vec<AccessibilityNode>| {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            out.push(run.remove(0));
            return;
        }
        let first = &run[0];
        let mut pieces: Vec<String> = Vec::new();
        for item in run.iter() {
            for (_, part) in text_parts(item) {
                pieces.push(part);
            }
        }
        let joined = pieces.join(" ");
        out.push(AccessibilityNode {
            id: first.id.clone(),
            native_id: first.native_id.clone(),
            role: "text".to_string(),
            name: None,
            description: None,
            value: if joined.is_empty() {
                None
            } else {
                Some(joined)
            },
            states: None,
            actions: None,
            children: Vec::new(),
        });
        run.clear();
    };

    for child in std::mem::take(children) {
        if is_leaf_non_interactive_text(&child) {
            run.push(child);
        } else {
            flush_run(&mut run, &mut merged);
            merged.push(child);
        }
    }
    flush_run(&mut run, &mut merged);

    *children = merged;
}

/// Bottom-up accessibility tree pruning matching `@oai/sky`.
pub fn prune_accessibility_tree(node: &AccessibilityNode) -> Option<AccessibilityNode> {
    let mut children: Vec<AccessibilityNode> = node
        .children
        .iter()
        .filter_map(prune_accessibility_tree)
        .collect();

    let interactive = is_interactive(node);
    let container = is_container(&node.role);
    let parent_parts = text_parts(node);
    let content = !parent_parts.is_empty()
        || matches!(node.role.to_ascii_lowercase().as_str(), "image" | "icon");

    // 1. Strip redundant text children when no descendant is interactive.
    strip_redundant_text_children(&parent_parts, &mut children);

    // 2. Empty non-interactive container: flatten same-role non-interactive contentless children.
    if container && !interactive && !content && children.len() > 1 {
        let parent_role_lower = node.role.to_ascii_lowercase();
        let mut flattened = Vec::with_capacity(children.len());
        for child in children {
            if child.role.to_ascii_lowercase() == parent_role_lower
                && !is_interactive(&child)
                && !has_content(&child)
                && !child.children.is_empty()
            {
                flattened.extend(child.children);
            } else {
                flattened.push(child);
            }
        }
        children = flattened;
    }

    // 3. Adjacent leaf text merging when parent is non-interactive.
    if !interactive {
        merge_adjacent_leaf_text(&mut children);
    }

    // 4. Empty non-interactive container with a single child: unwrap.
    if container && !interactive && !content && children.len() == 1 {
        return children.into_iter().next();
    }

    // 5. Keep predicate.
    let keep = content
        || !children.is_empty()
        || is_x11_node(node)
        || (interactive
            && match &node.states {
                None => true,
                Some(states) => {
                    states.contains(&AccessibilityState::Enabled)
                        || states.contains(&AccessibilityState::Focused)
                }
            });

    if !keep {
        return None;
    }

    let mut out = node.clone();
    out.children = children;
    Some(out)
}

fn escape_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn role_display(role: &str) -> &str {
    if is_container(role) {
        "container"
    } else if is_text(role) {
        "text"
    } else if role.eq_ignore_ascii_case("menu item") {
        ""
    } else {
        role
    }
}

fn state_flags(node: &AccessibilityNode) -> Vec<&'static str> {
    let Some(states) = &node.states else {
        return Vec::new();
    };
    let has = |s: AccessibilityState| states.contains(&s);
    let mut flags = Vec::new();

    if has(AccessibilityState::Focused) {
        flags.push("focused");
    }
    if has(AccessibilityState::Selected) {
        flags.push("selected");
    }
    if has(AccessibilityState::Expanded) {
        flags.push("expanded");
    }
    if has(AccessibilityState::Indeterminate) {
        flags.push("indeterminate");
    }
    if has(AccessibilityState::Checked) {
        flags.push("checked");
    } else if has(AccessibilityState::Checkable) && !has(AccessibilityState::Indeterminate) {
        flags.push("unchecked");
    }
    if has(AccessibilityState::Editable) {
        flags.push("settable");
    }
    if !has(AccessibilityState::Enabled) && !is_container(&node.role) && !is_text(&node.role) {
        flags.push("disabled");
    }

    flags
}

fn secondary_actions(node: &AccessibilityNode) -> Vec<String> {
    let Some(actions) = &node.actions else {
        return Vec::new();
    };
    let mut filtered: Vec<String> = Vec::new();
    for (idx, raw) in actions.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if idx == 0 && matches!(lower.as_str(), "press" | "click" | "dodefault" | "clickancestor") {
            continue;
        }
        filtered.push(trimmed.to_string());
    }

    if filtered.len() == 1 && filtered[0].eq_ignore_ascii_case("showcontextmenu") {
        filtered.clear();
    }

    filtered
}

fn is_short_value(val: &str) -> bool {
    val.len() <= 100 && !val.contains('\n')
}

fn format_node_line(node: &AccessibilityNode, depth: usize) -> String {
    let role_str = role_display(&node.role);
    let flags = state_flags(node);
    let mut parts = text_parts(node);

    let sec_actions = secondary_actions(node);
    if !sec_actions.is_empty() {
        parts.push((Some("Secondary Actions"), sec_actions.join(", ")));
    }

    // Stable sort: short values (len <= 100 && !contains('\n')) before long values.
    parts.sort_by_key(|(_, val)| !is_short_value(val));

    let omit_single_title =
        parts.len() == 1 && parts[0].0 != Some("Secondary Actions");

    let formatted_parts: Vec<String> = parts
        .iter()
        .map(|(title, val)| {
            let escaped = escape_inline(val);
            if omit_single_title {
                escaped
            } else if let Some(t) = title {
                format!("{t}: {escaped}")
            } else {
                escaped
            }
        })
        .collect();

    let mut body_segments: Vec<String> = Vec::new();
    if !role_str.is_empty() {
        body_segments.push(role_str.to_string());
    }
    if !flags.is_empty() {
        body_segments.push(format!("[{}]", flags.join(", ")));
    }
    if !formatted_parts.is_empty() {
        body_segments.push(formatted_parts.join(" | "));
    }

    let indent = "\t".repeat(depth);
    let body = body_segments.join(" ");
    if body.is_empty() {
        format!("{indent}{}", node.id)
    } else {
        format!("{indent}{} {body}", node.id)
    }
}

fn render_lines(node: &AccessibilityNode, depth: usize, lines: &mut Vec<String>) {
    lines.push(format_node_line(node, depth));
    for child in &node.children {
        render_lines(child, depth + 1, lines);
    }
}

/// Prune and format an accessibility tree into `@oai/sky`'s condensed text representation.
pub fn format_accessibility_tree(
    node: &AccessibilityNode,
    focused_modal: Option<&Window>,
) -> String {
    let mut out = String::new();
    if let Some(modal) = focused_modal {
        let title_suffix = modal
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| format!(": {}", escape_inline(t)))
            .unwrap_or_default();
        out.push_str(&format!(
            "Focused modal window {}{}\n",
            modal.id, title_suffix
        ));
    }

    if let Some(pruned) = prune_accessibility_tree(node) {
        let mut lines = Vec::new();
        render_lines(&pruned, 0, &mut lines);
        out.push_str(&lines.join("\n"));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: &str, role: &str) -> AccessibilityNode {
        AccessibilityNode {
            id: id.to_string(),
            native_id: None,
            role: role.to_string(),
            name: None,
            description: None,
            value: None,
            states: None,
            actions: None,
            children: Vec::new(),
        }
    }

    #[test]
    fn prunes_empty_non_interactive_and_disabled_interactive_leaves() {
        let mut root = mk("1", "frame");
        root.name = Some("App".to_string());

        let empty_panel = mk("2", "panel");
        let mut disabled_btn = mk("3", "push button");
        disabled_btn.states = Some(vec![AccessibilityState::Focusable]);

        let mut enabled_btn = mk("4", "push button");
        enabled_btn.states = Some(vec![
            AccessibilityState::Enabled,
            AccessibilityState::Focusable,
        ]);

        let mut x11_leaf = mk("5", "panel");
        x11_leaf.native_id = Some("x11:1234".to_string());

        root.children = vec![empty_panel, disabled_btn, enabled_btn, x11_leaf];

        let pruned = prune_accessibility_tree(&root).unwrap();
        let ids: Vec<&str> = pruned.children.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["4", "5"]);
    }

    #[test]
    fn collapses_single_child_container_and_flattens_same_role_containers() {
        let mut root = mk("1", "frame");
        root.name = Some("Win".to_string());

        let mut outer = mk("2", "panel");
        let mut inner_same = mk("3", "panel");
        let mut b1 = mk("4", "push button");
        b1.name = Some("A".to_string());
        let mut b2 = mk("5", "push button");
        b2.name = Some("B".to_string());
        inner_same.children = vec![b1, b2];

        let mut single_wrap = mk("6", "generic");
        let mut b3 = mk("7", "push button");
        b3.name = Some("C".to_string());
        single_wrap.children = vec![b3];

        outer.children = vec![inner_same, single_wrap];
        root.children = vec![outer];

        let pruned = prune_accessibility_tree(&root).unwrap();
        // outer panel stays (3 children after flattening inner panel and unwrapping generic)
        assert_eq!(pruned.children.len(), 1);
        assert_eq!(pruned.children[0].id, "2");
        let child_ids: Vec<&str> = pruned.children[0]
            .children
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(child_ids, vec!["4", "5", "7"]);
    }

    #[test]
    fn strips_redundant_text_children_at_fixed_point_unless_interactive_descendant() {
        let mut btn = mk("1", "push button");
        btn.name = Some("Save File".to_string());

        let mut outer_lbl = mk("2", "label");
        outer_lbl.name = Some("Save".to_string());
        let mut inner_lbl = mk("3", "static");
        inner_lbl.value = Some("File".to_string());
        outer_lbl.children = vec![inner_lbl];
        btn.children = vec![outer_lbl];

        let pruned = prune_accessibility_tree(&btn).unwrap();
        assert!(pruned.children.is_empty());

        // Now add an interactive descendant inside outer_lbl: should NOT strip
        let mut btn2 = mk("1", "push button");
        btn2.name = Some("Save File".to_string());
        let mut outer_lbl2 = mk("2", "label");
        outer_lbl2.name = Some("Save".to_string());
        let mut link = mk("3", "link");
        link.name = Some("Help".to_string());
        outer_lbl2.children = vec![link];
        btn2.children = vec![outer_lbl2];

        let pruned2 = prune_accessibility_tree(&btn2).unwrap();
        assert_eq!(pruned2.children.len(), 1);
        assert_eq!(pruned2.children[0].id, "2");
    }

    #[test]
    fn merges_adjacent_leaf_text_children_on_non_interactive_parent() {
        let mut root = mk("1", "frame");
        root.name = Some("Doc".to_string());

        let mut t1 = mk("2", "label");
        t1.name = Some("Hello".to_string());
        let mut t2 = mk("3", "static");
        t2.value = Some("world!".to_string());
        let mut btn = mk("4", "push button");
        btn.name = Some("Go".to_string());
        let mut t3 = mk("5", "text");
        t3.name = Some("Solo".to_string());

        root.children = vec![t1, t2, btn, t3];
        let pruned = prune_accessibility_tree(&root).unwrap();
        assert_eq!(pruned.children.len(), 3);
        assert_eq!(pruned.children[0].id, "2");
        assert_eq!(pruned.children[0].role, "text");
        assert_eq!(pruned.children[0].name, None);
        assert_eq!(pruned.children[0].value.as_deref(), Some("Hello world!"));
        assert_eq!(pruned.children[1].id, "4");
        assert_eq!(pruned.children[2].id, "5");
        assert_eq!(pruned.children[2].name.as_deref(), Some("Solo"));
    }

    #[test]
    fn formats_roles_flags_secondary_actions_sorting_escaping_and_modal() {
        let mut root = mk("1", "frame");
        root.name = Some("Editor".to_string());

        let mut mi = mk("2", "menu item");
        mi.name = Some("Copy".to_string());
        mi.actions = Some(vec!["click".to_string(), "showcontextmenu".to_string()]);

        let mut chk = mk("3", "check box");
        chk.name = Some("Long\nName".to_string());
        chk.description = Some("Short desc".to_string());
        chk.value = Some("Short desc".to_string()); // deduped with description
        chk.states = Some(vec![
            AccessibilityState::Editable,
            AccessibilityState::Checkable,
            AccessibilityState::Selected,
            AccessibilityState::Focused,
            AccessibilityState::Expanded,
        ]);
        chk.actions = Some(vec![
            "press".to_string(),
            "showcontextmenu".to_string(),
            "toggle".to_string(),
        ]);

        let mut txt = mk("4", "static");
        txt.value = Some("Line1\tLine2\rLine3".to_string());

        root.children = vec![mi, chk, txt];

        let modal = Window {
            id: 77,
            app: "editor".to_string(),
            title: Some("Confirm".to_string()),
            x: 0,
            y: 0,
            width: 300,
            height: 200,
            focused: true,
            window_type: Some("dialog".to_string()),
            modal: true,
        };

        let formatted = format_accessibility_tree(&root, Some(&modal));
        let lines: Vec<&str> = formatted.lines().collect();
        assert_eq!(lines[0], "Focused modal window 77: Confirm");
        assert_eq!(lines[1], "1 frame Editor");
        // menu item role is omitted, sole showcontextmenu after idx-0 click is dropped
        assert_eq!(lines[2], "\t2 Copy");
        // state flags in exact order + disabled (since Enabled absent) + short parts before multi-line name
        assert_eq!(
            lines[3],
            "\t3 check box [focused, selected, expanded, unchecked, settable, disabled] Description: Short desc | Secondary Actions: showcontextmenu, toggle | Long\\nName"
        );
        // single non-Secondary-Actions Value part omits "Value: ", escapes \t and \r
        assert_eq!(lines[4], "\t4 text Line1\\tLine2\\rLine3");
    }

    #[test]
    fn keeps_secondary_actions_title_when_it_is_the_only_part() {
        let mut btn = mk("9", "push button");
        btn.states = Some(vec![AccessibilityState::Enabled]);
        btn.actions = Some(vec!["click".to_string(), "expand".to_string()]);
        let formatted = format_accessibility_tree(&btn, None);
        assert_eq!(formatted, "9 push button Secondary Actions: expand");
    }
}
