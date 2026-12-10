use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::Mutex;

use crate::display::NodeReplHost;
use crate::error::CuaError;
use crate::policy::{DocTarget, DocumentationLoader};

#[derive(Debug, Clone)]
struct LoadedBrowserDoc {
    doc_text: String,
    has_list_windows: bool,
}

#[derive(Debug, Clone)]
struct EmittedBrowserDoc {
    text: String,
    request_meta: Option<Value>,
}

#[derive(Debug, Default)]
struct BootstrapState {
    core_doc_text: Option<String>,
    core_doc_request_meta: Option<Value>,
    emitted_browser_order: Vec<String>,
    emitted_browsers: HashMap<String, EmittedBrowserDoc>,
    loaded_browser_docs: HashMap<String, LoadedBrowserDoc>,
    loaded_browser_order: Vec<String>,
    emitted_other_browser_apis: bool,
}

/// Strictly serialized emitter for TinySky Alt documentation and state bootstrap items,
/// matching `@oai/cua`'s `create_bootstrap_emitter.js`.
pub struct BootstrapEmitter {
    host: Arc<dyn NodeReplHost>,
    loader: DocumentationLoader,
    target: DocTarget,
    state: Mutex<BootstrapState>,
}

impl BootstrapEmitter {
    pub fn new(
        host: Arc<dyn NodeReplHost>,
        loader: DocumentationLoader,
        target: DocTarget,
    ) -> Self {
        Self {
            host,
            loader,
            target,
            state: Mutex::new(BootstrapState::default()),
        }
    }

    pub fn loader(&self) -> &DocumentationLoader {
        &self.loader
    }

    pub fn target(&self) -> DocTarget {
        self.target
    }

    /// Pre-load a per-browser documentation payload to be emitted during [`Self::emit`] or [`Self::emit_browser_doc`].
    pub async fn register_browser_doc(&self, browser_id: impl AsRef<str>, doc_text: String) {
        self.register_browser_doc_with_windows(browser_id, doc_text, false)
            .await;
    }

    /// Pre-load a per-browser documentation payload, optionally marking that the browser supports `listWindows`
    /// (which appends `tinysky-alt-browser-windows.md` when emitted, matching `create_bootstrap_emitter.js`).
    pub async fn register_browser_doc_with_windows(
        &self,
        browser_id: impl AsRef<str>,
        doc_text: String,
        has_list_windows: bool,
    ) {
        let mut state = self.state.lock().await;
        let browser_id = browser_id.as_ref().to_string();
        if !state.loaded_browser_docs.contains_key(&browser_id) {
            state.loaded_browser_order.push(browser_id.clone());
        }
        state.loaded_browser_docs.insert(
            browser_id,
            LoadedBrowserDoc {
                doc_text,
                has_list_windows,
            },
        );
    }

    /// Emit `"cua.core"` (on first emit only), any pending `"cua.browser.<browserId>"` docs,
    /// and `"cua.state"` in exact order matching `create_bootstrap_emitter.js`.
    pub async fn emit(&self, state_json: Option<Value>) -> Result<(), CuaError> {
        if !self.host.has_write() {
            return Ok(());
        }

        let mut state = self.state.lock().await;
        let current_meta = self.host.request_meta();

        // 1. Emit cua.core once
        if state.core_doc_text.is_none() {
            let env = self.host.env();
            let core_doc = self
                .loader
                .read_core(self.target, &env, current_meta.as_ref());
            if !core_doc.is_empty() {
                self.host
                    .write(core_doc.clone(), Some("cua.core".to_string()))
                    .await?;
                state.core_doc_request_meta = current_meta.clone();
            }
            state.core_doc_text = Some(core_doc);
        }

        // 2. Emit cua.browser.<browserId> for all loaded browsers not yet emitted
        let pending_browsers: Vec<String> = state
            .loaded_browser_order
            .iter()
            .filter(|id| !state.emitted_browsers.contains_key(*id))
            .cloned()
            .collect();

        for browser_id in pending_browsers {
            if let Some(loaded) = state.loaded_browser_docs.get(&browser_id).cloned() {
                let mut parts: Vec<String> = Vec::new();
                if !state.emitted_other_browser_apis {
                    let other = self.loader.read_other_browser_apis();
                    if !other.is_empty() {
                        parts.push(other.to_string());
                    }
                }
                let mut browser_text = loaded.doc_text;
                if loaded.has_list_windows {
                    browser_text = format!(
                        "{browser_text}\n\n{}",
                        self.loader.read_browser_windows()
                    );
                }
                if !browser_text.is_empty() {
                    parts.push(browser_text);
                }
                let combined = parts.join("\n\n");
                if !combined.is_empty() {
                    self.host
                        .write(combined.clone(), Some(format!("cua.browser.{browser_id}")))
                        .await?;
                    state.emitted_browsers.insert(
                        browser_id.clone(),
                        EmittedBrowserDoc {
                            text: combined,
                            request_meta: current_meta.clone(),
                        },
                    );
                    state.emitted_browser_order.push(browser_id);
                }
                state.emitted_other_browser_apis = true;
            }
        }

        // 3. Emit cua.state
        if let Some(state_val) = state_json {
            let formatted = match state_val.as_str() {
                Some(s) => s.to_string(),
                None => serde_json::to_string(&state_val)?,
            };
            if !formatted.is_empty() {
                self.host
                    .write(formatted, Some("cua.state".to_string()))
                    .await?;
            }
        }

        Ok(())
    }

    /// Emit a single browser doc (`cua.browser.<browserId>`) if not yet emitted.
    pub async fn emit_browser_doc(
        &self,
        browser_id: impl AsRef<str>,
        doc_text: String,
    ) -> Result<bool, CuaError> {
        self.emit_browser_doc_with_windows(browser_id, doc_text, false)
            .await
    }

    /// Emit a single browser doc (`cua.browser.<browserId>`), optionally appending
    /// `tinysky-alt-browser-windows.md` when `has_list_windows` is true.
    pub async fn emit_browser_doc_with_windows(
        &self,
        browser_id: impl AsRef<str>,
        doc_text: String,
        has_list_windows: bool,
    ) -> Result<bool, CuaError> {
        if !self.host.has_write() {
            return Ok(false);
        }

        let mut state = self.state.lock().await;
        let current_meta = self.host.request_meta();
        let browser_id = browser_id.as_ref().to_string();
        if !state.loaded_browser_docs.contains_key(&browser_id) {
            state.loaded_browser_order.push(browser_id.clone());
        }
        state.loaded_browser_docs.insert(
            browser_id.clone(),
            LoadedBrowserDoc {
                doc_text: doc_text.clone(),
                has_list_windows,
            },
        );

        if state.emitted_browsers.contains_key(&browser_id) {
            return Ok(false);
        }

        let mut parts: Vec<String> = Vec::new();
        if !state.emitted_other_browser_apis {
            let other = self.loader.read_other_browser_apis();
            if !other.is_empty() {
                parts.push(other.to_string());
            }
        }
        let mut browser_text = doc_text;
        if has_list_windows {
            browser_text = format!(
                "{browser_text}\n\n{}",
                self.loader.read_browser_windows()
            );
        }
        if !browser_text.is_empty() {
            parts.push(browser_text);
        }

        let combined = parts.join("\n\n");
        state.emitted_other_browser_apis = true;

        if combined.is_empty() {
            return Ok(false);
        }

        self.host
            .write(combined.clone(), Some(format!("cua.browser.{browser_id}")))
            .await?;
        state.emitted_browsers.insert(
            browser_id.clone(),
            EmittedBrowserDoc {
                text: combined,
                request_meta: current_meta,
            },
        );
        state.emitted_browser_order.push(browser_id);
        Ok(true)
    }

    /// Emit the supplementary `tinysky-alt-other-browser-apis.md` doc once.
    pub async fn emit_other_browser_apis(&self) -> Result<bool, CuaError> {
        let mut state = self.state.lock().await;
        if state.emitted_other_browser_apis {
            return Ok(false);
        }
        let doc = self.loader.read_other_browser_apis().to_string();
        if self.host.has_write() {
            self.host
                .write(doc, Some("cua.other_browser_apis".to_string()))
                .await?;
        }
        state.emitted_other_browser_apis = true;
        Ok(true)
    }

    /// Re-emit `"cua.core"` and every emitted `"cua.browser.<browserId>"` unless the host's
    /// current `request_meta` is `Some(...)` and equals the last emitted `request_meta` (same-turn dedupe),
    /// matching `create_bootstrap_emitter.js` 1:1.
    pub async fn rewrite_documentation(&self) -> Result<bool, CuaError> {
        if !self.host.has_write() {
            return Ok(false);
        }

        let mut state = self.state.lock().await;
        let current_meta = self.host.request_meta();
        let mut wrote_any = false;

        if let Some(core_doc) = state.core_doc_text.clone()
            && !core_doc.is_empty()
            && !(current_meta.is_some() && state.core_doc_request_meta == current_meta)
        {
            self.host
                .write(core_doc, Some("cua.core".to_string()))
                .await?;
            state.core_doc_request_meta = current_meta.clone();
            wrote_any = true;
        }

        let browser_ids = state.emitted_browser_order.clone();
        for browser_id in browser_ids {
            let should_write = state
                .emitted_browsers
                .get(&browser_id)
                .map(|entry| !(current_meta.is_some() && entry.request_meta == current_meta))
                .unwrap_or(false);
            if should_write
                && let Some(text) = state
                    .emitted_browsers
                    .get(&browser_id)
                    .map(|entry| entry.text.clone())
            {
                self.host
                    .write(text, Some(format!("cua.browser.{browser_id}")))
                    .await?;
                if let Some(entry) = state.emitted_browsers.get_mut(&browser_id) {
                    entry.request_meta = current_meta.clone();
                }
                wrote_any = true;
            }
        }

        Ok(wrote_any)
    }

    /// Snapshot of currently cached core doc text (useful for diagnostics/tests).
    pub async fn core_doc_text(&self) -> Option<String> {
        self.state.lock().await.core_doc_text.clone()
    }

    /// Snapshot of emitted browser IDs in emission order.
    pub async fn emitted_browser_docs(&self) -> Vec<String> {
        self.state.lock().await.emitted_browser_order.clone()
    }

    /// Whether `other_browser_apis` doc has been emitted.
    pub async fn emitted_other_browser_apis(&self) -> bool {
        self.state.lock().await.emitted_other_browser_apis
    }
}
