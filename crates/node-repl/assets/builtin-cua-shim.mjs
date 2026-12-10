// Self-contained builtin shim for @oai/sky and @oai/cua/tinyskyAlt when external
// packages are not installed in NODE_REPL_NODE_MODULE_DIRS.

function decodeBase64ToBytes(b64) {
  if (typeof Buffer !== "undefined") {
    const buf = Buffer.from(b64, "base64");
    return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
  }
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function hydrateWireMedia(value) {
  if (!value || typeof value !== "object") {
    return value;
  }
  if (Array.isArray(value)) {
    return value.map(hydrateWireMedia);
  }
  if (
    typeof value.filepath === "string" &&
    typeof value.data_url === "string" &&
    value.bytes === undefined
  ) {
    const commaIdx = value.data_url.indexOf(",");
    const b64 = commaIdx >= 0 ? value.data_url.slice(commaIdx + 1) : "";
    return {
      ...value,
      bytes: decodeBase64ToBytes(b64),
    };
  }
  const out = {};
  for (const [k, v] of Object.entries(value)) {
    out[k] = hydrateWireMedia(v);
  }
  return out;
}

export function createSkyProxy(repl = globalThis.nodeRepl) {
  let setupPromise = null;

  async function ensureSetup(windowProtocolVersion) {
    if (!setupPromise) {
      const req = { type: "setup" };
      if (windowProtocolVersion !== undefined) {
        req.window_protocol_version = windowProtocolVersion;
      }
      setupPromise = repl.rpc("sky", req);
    }
    return setupPromise;
  }

  async function execute(method, args = [], extra = {}) {
    await ensureSetup(extra.window_protocol_version);
    const result = await repl.rpc("sky", {
      type: "execute",
      method,
      args,
      ...extra,
    });
    return hydrateWireMedia(result);
  }

  const base = {
    setup: ensureSetup,
    async create(options) {
      return repl.rpc("sky", { type: "create", options: options ?? null });
    },
    execute,
    async dragStart(handleId, point, clientId) {
      return repl.rpc("sky", {
        type: "drag_start",
        handle_id: handleId,
        point,
        ...(clientId ? { client_id: clientId } : {}),
      });
    },
    async dragMove(handleId, point, clientId) {
      return repl.rpc("sky", {
        type: "drag_move",
        handle_id: handleId,
        point,
        ...(clientId ? { client_id: clientId } : {}),
      });
    },
    async dragEnd(handleId, clientId) {
      return repl.rpc("sky", {
        type: "drag_end",
        handle_id: handleId,
        ...(clientId ? { client_id: clientId } : {}),
      });
    },
  };

  return new Proxy(base, {
    get(target, prop, receiver) {
      if (prop in target || typeof prop === "symbol" || prop === "then") {
        return Reflect.get(target, prop, receiver);
      }
      return (...args) => execute(String(prop), args);
    },
  });
}

export function createCuaApi(repl = globalThis.nodeRepl) {
  const skyProxy = createSkyProxy(repl);

  async function listApps() {
    return skyProxy.execute("list_apps", []);
  }

  async function listWindows() {
    return skyProxy.execute("list_windows", []);
  }

  async function getState(options = {}) {
    const state = await skyProxy.execute("get_window_state", [options]);
    if (
      options &&
      options.emitScreenshot !== false &&
      state &&
      Array.isArray(state.screenshots)
    ) {
      for (const shot of state.screenshots) {
        if (shot && typeof shot.data_url === "string" && repl && repl.emitImage) {
          repl.emitImage(shot.data_url);
        }
      }
    }
    return state;
  }

  function wrapApp(appInfo) {
    const primaryWindow =
      appInfo && Array.isArray(appInfo.windows) && appInfo.windows.length > 0
        ? appInfo.windows[0]
        : null;
    const windowTarget = primaryWindow ? { id: primaryWindow.id } : undefined;

    return {
      ...appInfo,
      window: primaryWindow,
      async focus() {
        if (!windowTarget) {
          return skyProxy.execute("launch_app", [{ app: appInfo.id || appInfo.name }]);
        }
        return skyProxy.execute("activate_window", [{ window: windowTarget }]);
      },
      async getState(options = {}) {
        return getState({
          ...(windowTarget ? { window: windowTarget } : {}),
          ...options,
        });
      },
      async screenshot() {
        const shot = await skyProxy.execute("get_screenshot", [
          windowTarget ? { window: windowTarget } : {},
        ]);
        if (shot && typeof shot.data_url === "string" && repl && repl.emitImage) {
          repl.emitImage(shot.data_url);
        }
        return shot;
      },
      async click(input = {}) {
        return skyProxy.execute("click", [
          { ...(windowTarget ? { window: windowTarget } : {}), ...input },
        ]);
      },
      async typeText(text, extra = {}) {
        return skyProxy.execute("type_text", [
          {
            text: String(text),
            ...(windowTarget ? { window: windowTarget } : {}),
            ...extra,
          },
        ]);
      },
      async pressKey(key, extra = {}) {
        return skyProxy.execute("press_key", [
          {
            key: String(key),
            ...(windowTarget ? { window: windowTarget } : {}),
            ...extra,
          },
        ]);
      },
      async scroll(input = {}) {
        return skyProxy.execute("scroll", [
          { ...(windowTarget ? { window: windowTarget } : {}), ...input },
        ]);
      },
    };
  }

  async function getApp(nameOrId) {
    const query = String(nameOrId ?? "").toLowerCase();
    const apps = await listApps();
    if (!Array.isArray(apps)) {
      return null;
    }
    const exact = apps.find(
      (a) =>
        a &&
        (String(a.id || "").toLowerCase() === query ||
          String(a.name || "").toLowerCase() === query),
    );
    if (exact) {
      return wrapApp(exact);
    }
    const partial = apps.find(
      (a) =>
        a &&
        (String(a.id || "").toLowerCase().includes(query) ||
          String(a.name || "").toLowerCase().includes(query)),
    );
    return partial ? wrapApp(partial) : null;
  }

  function rewriteDocumentation() {
    return [
      "globalThis.cua (builtin @oai/sky RPC shim):",
      "  - await cua.getState(options?): inspect active or targeted window state & accessibility tree",
      "  - await cua.listApps(): list running desktop applications and their windows",
      "  - await cua.listWindows(): list desktop windows",
      "  - await cua.getApp(nameOrId): get a handle for an app with focus/getState/screenshot/click/typeText/pressKey/scroll",
      "  - cua.sky: direct RPC proxy for @oai/sky methods",
    ].join("\n");
  }

  const cuaApi = {
    getState,
    listApps,
    listWindows,
    getApp,
    rewriteDocumentation,
    sky: skyProxy,
  };

  if (typeof globalThis !== "undefined") {
    globalThis.cua = cuaApi;
  }

  return cuaApi;
}

export const sky = createSkyProxy();
export const cua = createCuaApi();
export default cua;
