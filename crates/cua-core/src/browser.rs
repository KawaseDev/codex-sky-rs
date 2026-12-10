use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::bootstrap::BootstrapEmitter;
use crate::display::{NodeReplHost, display_image, display_value};
use crate::error::CuaError;
use crate::state::{BrowserStateInfo, BrowserTabInfo, get_browser_tabs, get_browsers};
use crate::validation::screenshot_bytes;

const ALLOWED_MENTION_USERS: &[&str] = &["browser", "chrome", "chrome-dev", "chrome-internal"];

/// Source channel for a `plugin://` tab mention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabMentionSource {
    Iab,
    Extension,
}

/// Parsed `plugin://<user>@openai-bundled?<params>` tab mention (`mention=tab-v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabMention {
    pub user: String,
    pub mention: String,
    pub source: TabMentionSource,
    pub browser_id: String,
    pub tab_id: String,
    pub title: String,
    pub url: String,
}

/// Parse and strictly validate a `plugin://<user>@openai-bundled?<params>` tab mention URL.
pub fn parse_tab_mention(raw: &str) -> Result<TabMention, CuaError> {
    if !raw.starts_with("plugin://") {
        return Err(CuaError::Validation(
            "Tab mention must use the plugin:// scheme.".to_string(),
        ));
    }

    if raw.contains('#') {
        return Err(CuaError::Validation(
            "Tab mention must not contain a hash fragment.".to_string(),
        ));
    }

    // Check raw authority for password or port (reject `user:@host`, `user:pass@host`, `host:port`)
    let after_scheme = &raw["plugin://".len()..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let (userinfo, host_part) = authority.split_once('@').ok_or_else(|| {
        CuaError::Validation("Tab mention must specify <user>@openai-bundled.".to_string())
    })?;
    if userinfo.contains(':') {
        return Err(CuaError::Validation(
            "Tab mention must not contain a password.".to_string(),
        ));
    }
    if host_part.contains(':') {
        return Err(CuaError::Validation(
            "Tab mention must not specify a port.".to_string(),
        ));
    }

    let parsed = Url::parse(raw)?;

    if parsed.scheme() != "plugin" {
        return Err(CuaError::Validation(
            "Tab mention must use the plugin:// scheme.".to_string(),
        ));
    }

    let user = parsed.username();
    if !ALLOWED_MENTION_USERS.contains(&user) {
        return Err(CuaError::Validation(format!(
            "Unsupported tab mention user '{user}'."
        )));
    }

    if parsed.password().is_some() {
        return Err(CuaError::Validation(
            "Tab mention must not contain a password.".to_string(),
        ));
    }

    if parsed.host_str() != Some("openai-bundled") || parsed.port().is_some() {
        return Err(CuaError::Validation(
            "Tab mention host must be 'openai-bundled'.".to_string(),
        ));
    }

    let path = parsed.path();
    if !path.is_empty() && path != "/" {
        return Err(CuaError::Validation(format!(
            "Tab mention pathname must be empty or '/', got '{path}'."
        )));
    }

    if parsed.fragment().is_some() {
        return Err(CuaError::Validation(
            "Tab mention must not contain a hash fragment.".to_string(),
        ));
    }

    if parsed.query().is_none() {
        return Err(CuaError::Validation(
            "Tab mention must include query parameters.".to_string(),
        ));
    }

    let mut params: HashMap<String, String> = HashMap::new();
    for (k, v) in parsed.query_pairs() {
        let key = k.into_owned();
        if params.contains_key(&key) {
            return Err(CuaError::Validation(format!(
                "Tab mention contains duplicate query parameter '{key}'."
            )));
        }
        params.insert(key, v.into_owned());
    }

    let mention = params.get("mention").cloned().ok_or_else(|| {
        CuaError::Validation("Tab mention requires mention=tab-v1.".to_string())
    })?;
    if mention != "tab-v1" {
        return Err(CuaError::Validation(format!(
            "Unsupported tab mention version '{mention}'; expected 'tab-v1'."
        )));
    }

    let source_raw = params.get("source").map(String::as_str).ok_or_else(|| {
        CuaError::Validation("Tab mention requires source ('iab' or 'extension').".to_string())
    })?;
    let source = match source_raw {
        "iab" => TabMentionSource::Iab,
        "extension" => TabMentionSource::Extension,
        other => {
            return Err(CuaError::Validation(format!(
                "Invalid tab mention source '{other}'; expected 'iab' or 'extension'."
            )));
        }
    };

    let browser_id = params
        .get("browserId")
        .filter(|s| !s.is_empty())
        .cloned()
        .ok_or_else(|| {
            CuaError::Validation("Tab mention requires a non-empty browserId.".to_string())
        })?;

    let tab_id = params
        .get("tabId")
        .filter(|s| !s.is_empty())
        .cloned()
        .ok_or_else(|| {
            CuaError::Validation("Tab mention requires a non-empty tabId.".to_string())
        })?;

    let title = params
        .get("title")
        .cloned()
        .ok_or_else(|| CuaError::Validation("Tab mention requires title parameter.".to_string()))?;

    let url = params
        .get("url")
        .cloned()
        .ok_or_else(|| CuaError::Validation("Tab mention requires url parameter.".to_string()))?;

    Ok(TabMention {
        user: user.to_string(),
        mention,
        source,
        browser_id,
        tab_id,
        title,
        url,
    })
}

/// Normalize a user-supplied browser URL, prepending `https://` when no scheme is present.
pub fn normalize_browser_url(raw: &str) -> Result<String, CuaError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CuaError::Validation("URL must not be empty.".to_string()));
    }

    let candidate = if has_url_scheme(trimmed) {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };

    let parsed = Url::parse(&candidate)?;
    Ok(parsed.to_string())
}

fn has_url_scheme(input: &str) -> bool {
    let Some((scheme, _)) = input.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBrowserTabOptions {
    #[serde(default)]
    pub browser_id: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub window: Option<String>,
    #[serde(default)]
    pub session_name: Option<String>,
    #[serde(default)]
    pub visible: Option<bool>,
    #[serde(default)]
    pub prepare_accessibility: Option<bool>,
}

/// Selector accepted by [`BrowserApi::get_tab`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabSelector {
    Id(String),
    Mention(TabMention),
    Url(String),
    NewTab,
}

impl TabSelector {
    /// Parse a string selector: `plugin://` mention, `"newtab"`, `http(s)://` URL, or raw tab ID.
    pub fn parse(input: &str) -> Result<Self, CuaError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CuaError::Validation(
                "Tab selector must not be empty.".to_string(),
            ));
        }
        if trimmed.starts_with("plugin://") {
            return Ok(Self::Mention(parse_tab_mention(trimmed)?));
        }
        if trimmed.eq_ignore_ascii_case("newtab") {
            return Ok(Self::NewTab);
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            return Ok(Self::Url(trimmed.to_string()));
        }
        Ok(Self::Id(trimmed.to_string()))
    }
}

/// High-level browser surface API matching `@oai/cua`'s browser controller.
#[derive(Clone)]
pub struct BrowserApi {
    host: Arc<dyn NodeReplHost>,
    bootstrap: Option<Arc<BootstrapEmitter>>,
}

impl BrowserApi {
    pub fn new(
        host: Arc<dyn NodeReplHost>,
        bootstrap: Option<Arc<BootstrapEmitter>>,
    ) -> Self {
        Self { host, bootstrap }
    }

    pub async fn list_browsers(&self) -> Result<Vec<BrowserStateInfo>, CuaError> {
        get_browsers(&*self.host).await
    }

    pub async fn get_browser(&self, browser_id: &str) -> Result<BrowserStateInfo, CuaError> {
        let browsers = self.list_browsers().await?;
        let browser = browsers
            .into_iter()
            .find(|b| b.id == browser_id)
            .ok_or_else(|| CuaError::NotFound(format!("Browser '{browser_id}' not found.")))?;

        if let (Some(bootstrap), Some(doc)) = (&self.bootstrap, &browser.doc) {
            bootstrap.emit_browser_doc(&browser.id, doc.clone()).await?;
        }

        Ok(browser)
    }

    pub async fn list_tabs(
        &self,
        browser_id: Option<&str>,
    ) -> Result<Vec<BrowserTabInfo>, CuaError> {
        get_browser_tabs(&*self.host, browser_id).await
    }

    pub async fn create_browser_tab(
        &self,
        options: CreateBrowserTabOptions,
    ) -> Result<BoundTab, CuaError> {
        let normalized_url = options
            .url
            .as_deref()
            .map(normalize_browser_url)
            .transpose()?;

        if let Some(ref window) = options.window {
            validate_window_option(window)?;
        }

        let mut req = serde_json::Map::new();
        req.insert("type".to_string(), json!("create_tab"));
        if let Some(ref browser_id) = options.browser_id {
            req.insert("browserId".to_string(), json!(browser_id));
        }
        if let Some(ref url) = normalized_url {
            req.insert("url".to_string(), json!(url));
        }
        if let Some(ref window) = options.window {
            req.insert("window".to_string(), json!(window));
        }
        if let Some(ref session_name) = options.session_name {
            req.insert("sessionName".to_string(), json!(session_name));
        }
        if let Some(visible) = options.visible {
            req.insert("visible".to_string(), json!(visible));
        }
        if let Some(prepare_ax) = options.prepare_accessibility {
            req.insert("prepareAccessibility".to_string(), json!(prepare_ax));
        }

        let raw = self.host.rpc("browser", Value::Object(req)).await?;
        let tab_info: BrowserTabInfo = serde_json::from_value(raw)?;
        let browser_id = tab_info
            .browser_id
            .clone()
            .or(options.browser_id)
            .unwrap_or_else(|| "default".to_string());

        Ok(BoundTab {
            host: Arc::clone(&self.host),
            browser_id,
            tab_id: tab_info.id,
            title: tab_info.title,
            url: tab_info.url,
            managed: true,
        })
    }

    /// Resolve and bind a tab by string (`plugin://` mention, `"newtab"`, URL, or tab ID).
    pub async fn get_tab_from_str(&self, input: &str) -> Result<BoundTab, CuaError> {
        let selector = TabSelector::parse(input)?;
        self.get_tab(selector).await
    }

    /// Resolve and bind a tab, checking staleness and claiming unmanaged user tabs when needed.
    pub async fn get_tab(&self, selector: TabSelector) -> Result<BoundTab, CuaError> {
        match selector {
            TabSelector::NewTab => {
                self.create_browser_tab(CreateBrowserTabOptions::default())
                    .await
            }
            TabSelector::Mention(mention) => {
                if mention.tab_id.eq_ignore_ascii_case("newtab")
                    || is_newtab_url(&mention.url)
                {
                    return self
                        .create_browser_tab(CreateBrowserTabOptions {
                            browser_id: Some(mention.browser_id),
                            ..Default::default()
                        })
                        .await;
                }

                let tabs = self.list_tabs(Some(&mention.browser_id)).await?;
                let matched = tabs
                    .into_iter()
                    .find(|t| t.id == mention.tab_id)
                    .ok_or_else(|| {
                        CuaError::State(format!(
                            "Tab '{}' in browser '{}' is stale or no longer exists.",
                            mention.tab_id, mention.browser_id
                        ))
                    })?;

                self.bind_or_claim_tab(&mention.browser_id, matched).await
            }
            TabSelector::Id(tab_id) => {
                if tab_id.eq_ignore_ascii_case("newtab") {
                    return self
                        .create_browser_tab(CreateBrowserTabOptions::default())
                        .await;
                }
                let tabs = self.list_tabs(None).await?;
                let matched = tabs
                    .into_iter()
                    .find(|t| t.id == tab_id)
                    .ok_or_else(|| {
                        CuaError::State(format!("Tab '{tab_id}' is stale or no longer exists."))
                    })?;
                let browser_id = matched
                    .browser_id
                    .clone()
                    .unwrap_or_else(|| "default".to_string());
                self.bind_or_claim_tab(&browser_id, matched).await
            }
            TabSelector::Url(raw_url) => {
                if is_newtab_url(&raw_url) {
                    return self
                        .create_browser_tab(CreateBrowserTabOptions::default())
                        .await;
                }
                let normalized = normalize_browser_url(&raw_url)?;
                let tabs = self.list_tabs(None).await?;
                let matched = tabs
                    .into_iter()
                    .find(|t| t.url == raw_url || t.url == normalized)
                    .ok_or_else(|| {
                        CuaError::NotFound(format!("No open browser tab matched URL '{raw_url}'."))
                    })?;
                let browser_id = matched
                    .browser_id
                    .clone()
                    .unwrap_or_else(|| "default".to_string());
                self.bind_or_claim_tab(&browser_id, matched).await
            }
        }
    }

    async fn bind_or_claim_tab(
        &self,
        browser_id: &str,
        mut tab: BrowserTabInfo,
    ) -> Result<BoundTab, CuaError> {
        if !tab.managed {
            let claimed = self
                .host
                .rpc(
                    "browser",
                    json!({
                        "type": "claim_tab",
                        "browserId": browser_id,
                        "tabId": tab.id,
                    }),
                )
                .await?;
            if let Ok(updated) = serde_json::from_value::<BrowserTabInfo>(claimed) {
                tab = updated;
            }
            tab.managed = true;
        }

        Ok(BoundTab {
            host: Arc::clone(&self.host),
            browser_id: tab
                .browser_id
                .unwrap_or_else(|| browser_id.to_string()),
            tab_id: tab.id,
            title: tab.title,
            url: tab.url,
            managed: tab.managed,
        })
    }
}

fn validate_window_option(window: &str) -> Result<(), CuaError> {
    let trimmed = window.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(CuaError::Validation(
            "createBrowserTab window option must be 'current', 'new', or a non-empty window id."
                .to_string(),
        ));
    }
    Ok(())
}

fn is_newtab_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower == "about:newtab"
        || lower == "chrome://newtab"
        || lower == "chrome://newtab/"
        || lower == "edge://newtab"
        || lower == "edge://newtab/"
}

/// Bound browser tab adapter over `tab.ax` and `playwright` RPC surfaces.
#[derive(Clone)]
pub struct BoundTab {
    host: Arc<dyn NodeReplHost>,
    pub browser_id: String,
    pub tab_id: String,
    pub title: String,
    pub url: String,
    pub managed: bool,
}

impl BoundTab {
    async fn call_ax(&self, action: &str, payload: Value) -> Result<Value, CuaError> {
        self.host
            .rpc(
                "browser",
                json!({
                    "type": "tab.ax",
                    "browserId": self.browser_id,
                    "tabId": self.tab_id,
                    "action": action,
                    "payload": payload,
                }),
            )
            .await
    }

    pub async fn ax_snapshot(&self, emit: Option<bool>) -> Result<Value, CuaError> {
        let res = self.call_ax("snapshot", json!({})).await?;
        display_value(&*self.host, &res, emit).await?;
        Ok(res)
    }

    pub async fn ax_click(&self, ref_id: &str) -> Result<Value, CuaError> {
        self.call_ax("click", json!({ "ref": ref_id })).await
    }

    pub async fn ax_type(&self, ref_id: &str, text: &str) -> Result<Value, CuaError> {
        self.call_ax("type", json!({ "ref": ref_id, "text": text }))
            .await
    }

    pub async fn ax_select(&self, ref_id: &str, value: &str) -> Result<Value, CuaError> {
        self.call_ax("select", json!({ "ref": ref_id, "value": value }))
            .await
    }

    pub async fn playwright(&self, method: &str, args: Vec<Value>) -> Result<Value, CuaError> {
        self.host
            .rpc(
                "browser",
                json!({
                    "type": "playwright",
                    "browserId": self.browser_id,
                    "tabId": self.tab_id,
                    "method": method,
                    "args": args,
                }),
            )
            .await
    }

    pub async fn navigate(&self, url: &str) -> Result<Value, CuaError> {
        let normalized = normalize_browser_url(url)?;
        self.playwright("goto", vec![json!(normalized)]).await
    }

    pub async fn screenshot(&self, emit: Option<bool>) -> Result<Vec<u8>, CuaError> {
        let raw = self.playwright("screenshot", vec![]).await?;
        let data_url = raw
            .get("data_url")
            .or_else(|| raw.get("url"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                CuaError::Rpc("Browser screenshot response missing data_url/url.".to_string())
            })?;
        let bytes = screenshot_bytes(data_url)?;
        display_image(&*self.host, bytes.clone(), emit).await?;
        Ok(bytes)
    }

    pub async fn close(&self) -> Result<(), CuaError> {
        self.host
            .rpc(
                "browser",
                json!({
                    "type": "close_tab",
                    "browserId": self.browser_id,
                    "tabId": self.tab_id,
                }),
            )
            .await?;
        Ok(())
    }
}
