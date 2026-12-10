use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sky_protocol::{ListAppsApp, SkyTarget};

use crate::display::{NodeReplHost, sky_execute};
use crate::error::CuaError;

/// Unified application entry returned by [`get_apps`] and [`get_state`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateInfo {
    pub id: String,
    pub display_name: String,
    pub is_running: bool,
    #[serde(default)]
    pub windows: Vec<Value>,
}

/// Browser tab descriptor returned by [`get_browser_tabs`] and [`get_browsers`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTabInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub managed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
}

/// Browser entry returned by [`get_browsers`] and [`get_state`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStateInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(default)]
    pub tabs: Vec<BrowserTabInfo>,
}

/// Combined state snapshot returned by [`get_state`].
/// `errors` is omitted from serialized JSON when empty.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuaState {
    pub apps: Vec<AppStateInfo>,
    pub browsers: Vec<BrowserStateInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub errors: Vec<String>,
}

/// Transform Linux [`ListAppsApp`] entries into unified [`AppStateInfo`] entries.
pub fn linux_apps_to_state(apps: Vec<ListAppsApp>) -> Result<Vec<AppStateInfo>, CuaError> {
    let mut out = Vec::with_capacity(apps.len());
    for app in apps {
        let is_running = !app.windows.is_empty();
        let windows = app
            .windows
            .into_iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?;
        out.push(AppStateInfo {
            id: app.id,
            display_name: app.name,
            is_running,
            windows,
        });
    }
    Ok(out)
}

/// Query installed/running applications from the `"sky"` RPC service.
pub async fn get_apps(
    host: &dyn NodeReplHost,
    target: SkyTarget,
    client_id: Option<String>,
) -> Result<Vec<AppStateInfo>, CuaError> {
    let raw = sky_execute(host, "list_apps", vec![], client_id, None).await?;

    if target == SkyTarget::Linux {
        let linux_apps: Vec<ListAppsApp> = serde_json::from_value(raw)?;
        return linux_apps_to_state(linux_apps);
    }

    let items = raw
        .as_array()
        .ok_or_else(|| CuaError::Rpc("list_apps did not return an array.".to_string()))?;

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let obj = item
            .as_object()
            .ok_or_else(|| CuaError::Rpc("list_apps element is not an object.".to_string()))?;
        let id = obj
            .get("id")
            .or_else(|| obj.get("app"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let display_name = obj
            .get("displayName")
            .or_else(|| obj.get("display_name"))
            .or_else(|| obj.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(&id)
            .to_string();
        let windows = obj
            .get("windows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let is_running = obj
            .get("isRunning")
            .or_else(|| obj.get("is_running"))
            .and_then(Value::as_bool)
            .unwrap_or(!windows.is_empty());

        out.push(AppStateInfo {
            id,
            display_name,
            is_running,
            windows,
        });
    }

    Ok(out)
}

/// Merge user and managed browser tabs, deduplicating by `id` where managed tabs win.
pub fn merge_browser_tabs(
    user_tabs: Vec<BrowserTabInfo>,
    managed_tabs: Vec<BrowserTabInfo>,
) -> Vec<BrowserTabInfo> {
    let mut order: Vec<String> = Vec::with_capacity(user_tabs.len() + managed_tabs.len());
    let mut by_id: HashMap<String, BrowserTabInfo> = HashMap::new();

    for mut tab in user_tabs {
        tab.managed = false;
        if !by_id.contains_key(&tab.id) {
            order.push(tab.id.clone());
            by_id.insert(tab.id.clone(), tab);
        }
    }

    for mut tab in managed_tabs {
        tab.managed = true;
        if !by_id.contains_key(&tab.id) {
            order.push(tab.id.clone());
        }
        by_id.insert(tab.id.clone(), tab);
    }

    order
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect()
}

/// Query browser tabs for an optional `browser_id`, applying user + managed deduplication where managed wins.
pub async fn get_browser_tabs(
    host: &dyn NodeReplHost,
    browser_id: Option<&str>,
) -> Result<Vec<BrowserTabInfo>, CuaError> {
    let mut req = serde_json::Map::new();
    req.insert("type".to_string(), json!("list_tabs"));
    if let Some(id) = browser_id {
        req.insert("browserId".to_string(), json!(id));
    }

    let raw = host.rpc("browser", Value::Object(req)).await?;
    parse_and_dedupe_tabs(raw, browser_id)
}

pub(crate) fn parse_and_dedupe_tabs(
    raw: Value,
    default_browser_id: Option<&str>,
) -> Result<Vec<BrowserTabInfo>, CuaError> {
    let fill_browser = |mut tabs: Vec<BrowserTabInfo>| -> Vec<BrowserTabInfo> {
        if let Some(bid) = default_browser_id {
            for tab in &mut tabs {
                if tab.browser_id.is_none() {
                    tab.browser_id = Some(bid.to_string());
                }
            }
        }
        tabs
    };

    if let Some(obj) = raw.as_object() {
        if obj.contains_key("user") || obj.contains_key("managed") {
            let user: Vec<BrowserTabInfo> = obj
                .get("user")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            let managed: Vec<BrowserTabInfo> = obj
                .get("managed")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            return Ok(merge_browser_tabs(fill_browser(user), fill_browser(managed)));
        }
        if let Some(tabs_val) = obj.get("tabs") {
            let all: Vec<BrowserTabInfo> = serde_json::from_value(tabs_val.clone())?;
            return Ok(split_and_merge_tabs(fill_browser(all)));
        }
    }

    let all: Vec<BrowserTabInfo> = serde_json::from_value(raw)?;
    Ok(split_and_merge_tabs(fill_browser(all)))
}

fn split_and_merge_tabs(tabs: Vec<BrowserTabInfo>) -> Vec<BrowserTabInfo> {
    let mut user = Vec::new();
    let mut managed = Vec::new();
    for tab in tabs {
        if tab.managed {
            managed.push(tab);
        } else {
            user.push(tab);
        }
    }
    merge_browser_tabs(user, managed)
}

/// Query available browsers and their deduplicated tab lists from the `"browser"` RPC service.
pub async fn get_browsers(host: &dyn NodeReplHost) -> Result<Vec<BrowserStateInfo>, CuaError> {
    let raw = host
        .rpc("browser", json!({ "type": "list_browsers" }))
        .await?;

    let list_val = if let Some(browsers) = raw.get("browsers") {
        browsers.clone()
    } else {
        raw
    };

    let items = list_val
        .as_array()
        .ok_or_else(|| CuaError::Rpc("list_browsers did not return an array.".to_string()))?;

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let obj = item
            .as_object()
            .ok_or_else(|| CuaError::Rpc("list_browsers element is not an object.".to_string()))?;
        let id = obj
            .get("id")
            .or_else(|| obj.get("browserId"))
            .and_then(Value::as_str)
            .ok_or_else(|| CuaError::Rpc("Browser entry missing id.".to_string()))?
            .to_string();
        let name = obj.get("name").and_then(Value::as_str).map(String::from);
        let source = obj.get("source").and_then(Value::as_str).map(String::from);
        let doc = obj
            .get("doc")
            .or_else(|| obj.get("documentation"))
            .and_then(Value::as_str)
            .map(String::from);

        let tabs = if obj.contains_key("userTabs") || obj.contains_key("managedTabs") {
            let user: Vec<BrowserTabInfo> = obj
                .get("userTabs")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            let managed: Vec<BrowserTabInfo> = obj
                .get("managedTabs")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            merge_browser_tabs(user, managed)
        } else if let Some(tabs_val) = obj.get("tabs") {
            parse_and_dedupe_tabs(tabs_val.clone(), Some(&id))?
        } else {
            get_browser_tabs(host, Some(&id)).await?
        };

        out.push(BrowserStateInfo {
            id,
            name,
            source,
            doc,
            tabs,
        });
    }

    Ok(out)
}

/// Collect unified apps and browsers state, recording surface errors without aborting the entire snapshot.
pub async fn get_state(
    host: &dyn NodeReplHost,
    target: Option<SkyTarget>,
    client_id: Option<String>,
    include_computer: bool,
    include_browser: bool,
) -> CuaState {
    let mut state = CuaState::default();

    if include_computer {
        if let Some(target) = target {
            match get_apps(host, target, client_id).await {
                Ok(apps) => state.apps = apps,
                Err(err) => state.errors.push(format!("apps: {err}")),
            }
        }
    }

    if include_browser {
        match get_browsers(host).await {
            Ok(browsers) => state.browsers = browsers,
            Err(err) => state.errors.push(format!("browsers: {err}")),
        }
    }

    state
}
