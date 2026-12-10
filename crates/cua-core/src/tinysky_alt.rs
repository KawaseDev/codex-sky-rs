use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use sky_protocol::{SkyServiceConfiguration, SkyServiceRequest, SkyTarget, Window};

use crate::bootstrap::BootstrapEmitter;
use crate::browser::{BoundTab, BrowserApi, CreateBrowserTabOptions, TabSelector};
use crate::display::{NodeReplHost, display_value, sky_execute};
use crate::error::CuaError;
use crate::linux_app::LinuxApp;
use crate::mac_app::MacApp;
use crate::policy::{DocTarget, DocumentationLoader, WindowsDocMode};
use crate::state::{
    AppStateInfo, BrowserStateInfo, BrowserTabInfo, CuaState, get_apps, get_browsers, get_state,
};
use crate::windows_app::WindowsApp;

/// Parsed surface flags from `CUA_REPL_ENABLED_SURFACES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EnabledSurfaces {
    pub computer: bool,
    pub browser: bool,
}

/// Validate and parse `CUA_REPL_ENABLED_SURFACES` matching `globals.js`.
pub fn parse_enabled_surfaces(env: &HashMap<String, String>) -> Result<EnabledSurfaces, CuaError> {
    let raw = env.get("CUA_REPL_ENABLED_SURFACES").ok_or_else(|| {
        CuaError::Validation("CUA_REPL_ENABLED_SURFACES is required".to_string())
    })?;

    let mut surfaces = EnabledSurfaces::default();

    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        match token {
            "computer" => surfaces.computer = true,
            "browser" => surfaces.browser = true,
            unknown => {
                return Err(CuaError::Validation(format!(
                    "unknown CUA_REPL_ENABLED_SURFACES surface={unknown}"
                )));
            }
        }
    }

    Ok(surfaces)
}

/// Platform-specific desktop application binding returned by [`TinySkyAlt::get_app`].
pub enum TargetApp {
    Linux(LinuxApp),
    Mac(MacApp),
    Windows(WindowsApp),
}

/// Main TinySky Alt runtime entrypoint mirroring `@oai/cua`'s `initTinySkyAlt`.
pub struct TinySkyAlt {
    host: Arc<dyn NodeReplHost>,
    surfaces: EnabledSurfaces,
    sky_config: Option<SkyServiceConfiguration>,
    bootstrap: Arc<BootstrapEmitter>,
    browser_api: Option<BrowserApi>,
}

impl TinySkyAlt {
    /// Initialize TinySky Alt:
    /// 1. Validates `CUA_REPL_ENABLED_SURFACES`
    /// 2. Runs computer (`sky`) and browser setup in parallel
    /// 3. Emits bootstrap documentation and initial state via [`BootstrapEmitter::emit`]
    pub async fn init(host: Arc<dyn NodeReplHost>) -> Result<Self, CuaError> {
        let env = host.env();
        let surfaces = parse_enabled_surfaces(&env)?;

        let computer_setup = async {
            if !surfaces.computer {
                return Ok::<Option<SkyServiceConfiguration>, CuaError>(None);
            }
            let req = SkyServiceRequest::Setup {
                window_protocol_version: None,
            };
            let raw = host.rpc("sky", serde_json::to_value(req)?).await?;
            let cfg: SkyServiceConfiguration = serde_json::from_value(raw)?;
            Ok(Some(cfg))
        };

        let browser_setup = async {
            if !surfaces.browser {
                return Ok::<Vec<BrowserStateInfo>, CuaError>(Vec::new());
            }
            get_browsers(&*host).await
        };

        let (computer_res, browser_res) = tokio::join!(computer_setup, browser_setup);

        let sky_config = computer_res?;
        let mut init_errors = Vec::new();
        let initial_browsers = match browser_res {
            Ok(browsers) => browsers,
            Err(err) => {
                init_errors.push(format!("browsers: {err}"));
                Vec::new()
            }
        };

        let sky_target = sky_config.as_ref().map(|c| c.target);
        let doc_target = DocTarget::from(sky_target);
        let windows_mode = sky_config.as_ref().and_then(|cfg| {
            if matches!(cfg.target, SkyTarget::Windows | SkyTarget::WindowsDesktop) {
                if cfg.methods.iter().any(|m| m == "select_text") {
                    Some(WindowsDocMode::Background)
                } else {
                    Some(WindowsDocMode::Foreground)
                }
            } else {
                None
            }
        });
        let loader = DocumentationLoader::from_env(&env)
            .with_audio(host.has_emit_audio())
            .with_windows_mode(windows_mode);
        let bootstrap = Arc::new(BootstrapEmitter::new(
            Arc::clone(&host),
            loader,
            doc_target,
        ));

        for browser in &initial_browsers {
            if let Some(ref doc) = browser.doc {
                bootstrap
                    .register_browser_doc(&browser.id, doc.clone())
                    .await;
            }
        }

        let browser_api = surfaces
            .browser
            .then(|| BrowserApi::new(Arc::clone(&host), Some(Arc::clone(&bootstrap))));

        let mut initial_state = CuaState {
            apps: Vec::new(),
            browsers: initial_browsers,
            errors: init_errors,
        };

        if surfaces.computer
            && let Some(target) = sky_target
        {
            match get_apps(&*host, target, None).await {
                Ok(apps) => initial_state.apps = apps,
                Err(err) => initial_state.errors.push(format!("apps: {err}")),
            }
        }

        bootstrap
            .emit(Some(serde_json::to_value(&initial_state)?))
            .await?;

        Ok(Self {
            host,
            surfaces,
            sky_config,
            bootstrap,
            browser_api,
        })
    }

    pub fn enabled_surfaces(&self) -> EnabledSurfaces {
        self.surfaces
    }

    pub fn sky_target(&self) -> Option<SkyTarget> {
        self.sky_config.as_ref().map(|c| c.target)
    }

    pub fn sky_configuration(&self) -> Option<&SkyServiceConfiguration> {
        self.sky_config.as_ref()
    }

    pub fn bootstrap(&self) -> &Arc<BootstrapEmitter> {
        &self.bootstrap
    }

    pub fn browser(&self) -> Result<&BrowserApi, CuaError> {
        self.browser_api.as_ref().ok_or_else(|| {
            CuaError::Unsupported("Browser surface is not enabled in CUA_REPL_ENABLED_SURFACES.".to_string())
        })
    }

    pub async fn rewrite_documentation(&self) -> Result<bool, CuaError> {
        self.bootstrap.rewrite_documentation().await
    }

    pub async fn get_state(&self, emit: Option<bool>) -> Result<CuaState, CuaError> {
        let state = get_state(
            &*self.host,
            self.sky_target(),
            None,
            self.surfaces.computer,
            self.surfaces.browser,
        )
        .await;
        if emit != Some(false) {
            display_value(&*self.host, &serde_json::to_value(&state)?, emit).await?;
        }
        Ok(state)
    }

    pub async fn list_apps(&self) -> Result<Vec<AppStateInfo>, CuaError> {
        let target = self.require_computer_target()?;
        get_apps(&*self.host, target, None).await
    }

    pub async fn list_windows(&self) -> Result<Vec<Value>, CuaError> {
        let _target = self.require_computer_target()?;
        let raw = sky_execute(&*self.host, "list_windows", vec![], None, None).await?;
        raw.as_array()
            .cloned()
            .ok_or_else(|| CuaError::Rpc("list_windows did not return an array.".to_string()))
    }

    pub async fn get_app(&self, app_id: &str) -> Result<TargetApp, CuaError> {
        let target = self.require_computer_target()?;
        match target {
            SkyTarget::Linux => {
                let apps = self.list_apps().await?;
                let initial_window = apps
                    .into_iter()
                    .find(|a| a.id == app_id || a.display_name == app_id)
                    .and_then(|a| a.windows.into_iter().next())
                    .and_then(|w| serde_json::from_value::<Window>(w).ok());
                Ok(TargetApp::Linux(LinuxApp::new(
                    Arc::clone(&self.host),
                    app_id,
                    initial_window,
                    None,
                )))
            }
            SkyTarget::Mac => Ok(TargetApp::Mac(MacApp::new(
                Arc::clone(&self.host),
                app_id,
                None,
            ))),
            SkyTarget::Windows | SkyTarget::WindowsDesktop => {
                let windows = self.list_windows().await?;
                let matched_window = windows
                    .into_iter()
                    .find(|w| {
                        w.get("app").and_then(Value::as_str) == Some(app_id)
                            || w.get("id").and_then(Value::as_str) == Some(app_id)
                            || w.get("id")
                                .and_then(Value::as_u64)
                                .is_some_and(|id| id.to_string() == app_id)
                    })
                    .unwrap_or_else(|| json!({ "app": app_id, "id": app_id }));
                let win_app = WindowsApp::new(Arc::clone(&self.host), matched_window, None)?;
                Ok(TargetApp::Windows(win_app))
            }
        }
    }

    pub async fn list_browsers(&self) -> Result<Vec<BrowserStateInfo>, CuaError> {
        self.browser()?.list_browsers().await
    }

    pub async fn get_browser(&self, browser_id: &str) -> Result<BrowserStateInfo, CuaError> {
        self.browser()?.get_browser(browser_id).await
    }

    pub async fn list_tabs(
        &self,
        browser_id: Option<&str>,
    ) -> Result<Vec<BrowserTabInfo>, CuaError> {
        self.browser()?.list_tabs(browser_id).await
    }

    pub async fn create_browser_tab(
        &self,
        options: CreateBrowserTabOptions,
    ) -> Result<BoundTab, CuaError> {
        self.browser()?.create_browser_tab(options).await
    }

    pub async fn get_tab(&self, selector: TabSelector) -> Result<BoundTab, CuaError> {
        self.browser()?.get_tab(selector).await
    }

    pub async fn get_tab_from_str(&self, input: &str) -> Result<BoundTab, CuaError> {
        self.browser()?.get_tab_from_str(input).await
    }

    fn require_computer_target(&self) -> Result<SkyTarget, CuaError> {
        if !self.surfaces.computer {
            return Err(CuaError::Unsupported(
                "Computer surface is not enabled in CUA_REPL_ENABLED_SURFACES.".to_string(),
            ));
        }
        self.sky_target().ok_or_else(|| {
            CuaError::State("Computer surface target is not initialized.".to_string())
        })
    }
}
