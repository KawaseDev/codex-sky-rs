use std::collections::HashMap;

use sky_protocol::{AccessibilityNode, SkyError};

/// Per-window compact monotonic decimal element ID cache matching `@oai/sky`'s `ElementIds`.
#[derive(Debug, Default)]
pub struct ElementIds {
    next_id: u64,
    /// Per-window mapping of `compact_id -> native_id`.
    windows: HashMap<u32, HashMap<String, String>>,
}

impl ElementIds {
    pub fn new() -> Self {
        Self {
            next_id: 0,
            windows: HashMap::new(),
        }
    }

    /// Assign compact monotonic decimal IDs in pre-order DFS.
    ///
    /// Each node has `node.native_id = Some(native)` and `node.id = compact`.
    /// Existing `native_id -> compact_id` mappings in `window_id` are reused.
    /// When `filtered == true`, previously cached IDs for this window are preserved;
    /// when `filtered == false`, stale IDs not present in `tree` are evicted.
    pub fn assign(&mut self, tree: &mut AccessibilityNode, window_id: u32, filtered: bool) {
        let previous = self.windows.remove(&window_id).unwrap_or_default();
        let mut native_to_compact: HashMap<String, String> = previous
            .iter()
            .map(|(compact, native)| (native.clone(), compact.clone()))
            .collect();

        let mut next_window_map = if filtered { previous } else { HashMap::new() };

        self.assign_recursive(tree, &mut native_to_compact, &mut next_window_map);
        self.windows.insert(window_id, next_window_map);
    }

    fn assign_recursive(
        &mut self,
        node: &mut AccessibilityNode,
        native_to_compact: &mut HashMap<String, String>,
        window_map: &mut HashMap<String, String>,
    ) {
        let native = node.native_id.clone().unwrap_or_else(|| node.id.clone());
        let compact = if let Some(existing) = native_to_compact.get(&native) {
            existing.clone()
        } else {
            let assigned = self.next_id.to_string();
            self.next_id += 1;
            native_to_compact.insert(native.clone(), assigned.clone());
            assigned
        };

        node.native_id = Some(native.clone());
        node.id = compact.clone();
        window_map.insert(compact, native);

        for child in &mut node.children {
            self.assign_recursive(child, native_to_compact, window_map);
        }
    }

    /// Resolve a user-supplied `element_id` back to its `native_id`.
    ///
    /// Non-ASCII-digit IDs pass through untouched.
    /// Digit-only IDs are resolved from the cache for `window_id` (or across cached windows
    /// when `window_id` is `None`), returning a validation error if unknown.
    pub fn resolve(
        &self,
        window_id: Option<u32>,
        element_id: Option<&str>,
    ) -> Result<Option<String>, SkyError> {
        let Some(id) = element_id else {
            return Ok(None);
        };

        if !is_ascii_digits(id) {
            return Ok(Some(id.to_string()));
        }

        if let Some(wid) = window_id {
            if let Some(native) = self.windows.get(&wid).and_then(|m| m.get(id)) {
                return Ok(Some(native.clone()));
            }
        } else {
            for map in self.windows.values() {
                if let Some(native) = map.get(id) {
                    return Ok(Some(native.clone()));
                }
            }
        }

        Err(SkyError::Validation(format!(
            "Unknown element ID {id} for this window; refresh get_window_state()"
        )))
    }
}

fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, children: Vec<AccessibilityNode>) -> AccessibilityNode {
        AccessibilityNode {
            id: id.to_string(),
            native_id: None,
            role: "panel".to_string(),
            name: None,
            description: None,
            value: None,
            states: None,
            actions: None,
            children,
        }
    }

    #[test]
    fn assigns_preorder_and_reuses_ids_per_window() {
        let mut ids = ElementIds::new();
        let mut tree = node(
            "atspi:root",
            vec![
                node("atspi:a", vec![node("atspi:a1", vec![])]),
                node("atspi:b", vec![]),
            ],
        );

        ids.assign(&mut tree, 10, false);
        assert_eq!(tree.id, "0");
        assert_eq!(tree.native_id.as_deref(), Some("atspi:root"));
        assert_eq!(tree.children[0].id, "1");
        assert_eq!(tree.children[0].children[0].id, "2");
        assert_eq!(tree.children[1].id, "3");

        // Second full assign drops atspi:a1 and adds atspi:c; existing IDs stay stable, stale evicted
        let mut tree2 = node(
            "atspi:root",
            vec![node("atspi:b", vec![]), node("atspi:c", vec![])],
        );
        ids.assign(&mut tree2, 10, false);
        assert_eq!(tree2.id, "0");
        assert_eq!(tree2.children[0].id, "3");
        assert_eq!(tree2.children[1].id, "4");

        assert_eq!(
            ids.resolve(Some(10), Some("3")).unwrap().as_deref(),
            Some("atspi:b")
        );
        assert_eq!(
            ids.resolve(Some(10), Some("4")).unwrap().as_deref(),
            Some("atspi:c")
        );
        let err = ids.resolve(Some(10), Some("2")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Unknown element ID 2 for this window; refresh get_window_state()"
        );
    }

    #[test]
    fn filtered_assign_preserves_previous_ids() {
        let mut ids = ElementIds::new();
        let mut full = node(
            "atspi:root",
            vec![node("atspi:keep", vec![]), node("atspi:hidden", vec![])],
        );
        ids.assign(&mut full, 20, false);
        assert_eq!(full.children[1].id, "2");

        let mut filtered_tree = node(
            "atspi:root",
            vec![node("atspi:keep", vec![]), node("atspi:new", vec![])],
        );
        ids.assign(&mut filtered_tree, 20, true);
        assert_eq!(filtered_tree.children[1].id, "3");

        // Old ID "2" is still preserved because filtered == true
        assert_eq!(
            ids.resolve(Some(20), Some("2")).unwrap().as_deref(),
            Some("atspi:hidden")
        );
        assert_eq!(
            ids.resolve(Some(20), Some("3")).unwrap().as_deref(),
            Some("atspi:new")
        );
    }

    #[test]
    fn resolve_passes_non_digit_ids_and_isolates_windows() {
        let mut ids = ElementIds::new();
        let mut w1 = node("atspi:w1", vec![]);
        let mut w2 = node("atspi:w2", vec![]);
        ids.assign(&mut w1, 1, false);
        ids.assign(&mut w2, 2, false);

        // Non-digit IDs pass through untouched
        assert_eq!(
            ids.resolve(Some(1), Some("x11:999")).unwrap().as_deref(),
            Some("x11:999")
        );
        assert_eq!(
            ids.resolve(None, Some("atspi::1.2:/obj")).unwrap().as_deref(),
            Some("atspi::1.2:/obj")
        );
        assert_eq!(ids.resolve(Some(1), None).unwrap(), None);

        // Window isolation
        assert_eq!(
            ids.resolve(Some(1), Some("0")).unwrap().as_deref(),
            Some("atspi:w1")
        );
        assert!(ids.resolve(Some(2), Some("0")).is_err());

        // Window-omitted lookup resolves globally unique monotonic ID
        assert_eq!(
            ids.resolve(None, Some("1")).unwrap().as_deref(),
            Some("atspi:w2")
        );
        assert!(ids.resolve(None, Some("99")).is_err());
    }
}
