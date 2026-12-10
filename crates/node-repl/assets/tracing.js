const { AsyncLocalStorage } = require("node:async_hooks");
const { Buffer } = require("node:buffer");
const { performance } = require("node:perf_hooks");

const responseMetaTraceVersion = 1;
// Reserve room for nested CDP spans and their enclosing command span. At 128,
// children could fill the buffer before the command span ended.
const maxResponseMetaTraceSpans = 1024;
// Keep these bounds aligned with src/otel_traces.rs. Text lengths count Unicode
// code points via string iteration, not UTF-16 code units.
const maxResponseMetaTraceAttrs = 32;
const maxResponseMetaTraceAttrKeyLength = 128;
const maxResponseMetaTraceNameLength = 128;
const maxResponseMetaTraceAttrStringLength = 256;
const maxTraceparentLength = 55;
const maxTracestateLength = 512;

function roundTraceMs(value) {
  return Math.round(value * 1000) / 1000;
}

function isPlainObject(value) {
  return (
    value !== null &&
    typeof value === "object" &&
    (Object.getPrototypeOf(value) === Object.prototype ||
      Object.getPrototypeOf(value) === null)
  );
}

function truncateTraceText(value, maxLength) {
  let result = "";
  let length = 0;
  for (const character of value) {
    if (length === maxLength) break;
    result += character;
    length += 1;
  }
  return result;
}

function sanitizeTraceAttrValue(value) {
  if (typeof value === "boolean") {
    return value;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : undefined;
  }
  if (typeof value === "string") {
    return truncateTraceText(value, maxResponseMetaTraceAttrStringLength);
  }
  return undefined;
}

function sanitizeTraceName(value) {
  const name = String(value);
  if (name.length === 0) {
    return "unknown";
  }
  return truncateTraceText(name, maxResponseMetaTraceNameLength);
}

function sanitizeTraceAttrs(value) {
  if (!isPlainObject(value)) {
    return {};
  }

  const attrs = {};
  let attrCount = 0;
  for (const [key, rawValue] of Object.entries(value)) {
    if (
      typeof key !== "string" ||
      key.length === 0 ||
      truncateTraceText(key, maxResponseMetaTraceAttrKeyLength) !== key
    ) {
      continue;
    }
    const sanitizedValue = sanitizeTraceAttrValue(rawValue);
    if (sanitizedValue === undefined) {
      continue;
    }
    attrs[key] = sanitizedValue;
    attrCount += 1;
    if (attrCount >= maxResponseMetaTraceAttrs) {
      break;
    }
  }
  return attrs;
}

function sanitizeParentTrace(value) {
  if (!isPlainObject(value)) {
    return undefined;
  }
  const { traceparent, tracestate } = value;
  if (
    typeof traceparent !== "string" ||
    traceparent.length === 0 ||
    Buffer.byteLength(traceparent, "utf8") > maxTraceparentLength ||
    (tracestate !== undefined &&
      (typeof tracestate !== "string" ||
        Buffer.byteLength(tracestate, "utf8") > maxTracestateLength))
  ) {
    return undefined;
  }
  return {
    traceparent,
    ...(tracestate === undefined ? {} : { tracestate }),
  };
}

function createResponseMetaTracer({ enabled, getCurrentExecState }) {
  const spanStorage = new AsyncLocalStorage();
  const traces = new Map();

  function isEnabled() {
    if (enabled) {
      return true;
    }
    try {
      return typeof getCurrentExecState().requestMeta?.traceparent === "string";
    } catch {
      return false;
    }
  }

  function isRecording() {
    try {
      const execState = getCurrentExecState();
      if (execState == null) return false;
      if (enabled) return true;
      const traceparent = execState.requestMeta?.traceparent;
      const fields =
        typeof traceparent === "string"
          ? /^([0-9a-f]{2})-([0-9a-f]{32})-([0-9a-f]{16})-([0-9a-f]{2})$/.exec(
              traceparent,
            )
          : null;
      return (
        fields !== null &&
        fields[1] !== "ff" &&
        fields[2] !== "0".repeat(32) &&
        fields[3] !== "0".repeat(16) &&
        (Number.parseInt(fields[4], 16) & 1) === 1
      );
    } catch {
      return false;
    }
  }

  function getTraceState(execState) {
    let state = traces.get(execState.id);
    if (state === undefined) {
      state = {
        droppedSpanCount: 0,
        openSpanCount: 0,
        spanCounter: 0,
        spans: [],
        startedAtMs: performance.now(),
      };
      traces.set(execState.id, state);
    }
    return state;
  }

  function buildTrace(execState) {
    const state = traces.get(execState.id);
    traces.delete(execState.id);
    if (state === undefined || state.spans.length === 0) {
      return null;
    }

    const trace = {
      version: responseMetaTraceVersion,
      started_at_ms: performance.timeOrigin + state.startedAtMs,
      spans: state.spans.slice().sort((a, b) => a.start_ms - b.start_ms),
    };
    if (state.droppedSpanCount > 0) {
      trace.dropped_span_count = state.droppedSpanCount;
    }
    return trace;
  }

  function makeNoopTelemetrySpan() {
    return Object.freeze({
      end() {},
    });
  }

  function telemetryStatus(value) {
    return value === "error" ? "error" : "ok";
  }

  function telemetryErrorKind(error) {
    let name;
    try {
      name = error instanceof Error ? error.name : "other";
    } catch {
      return "other";
    }
    switch (name) {
      case "AbortError":
      case "TimeoutError":
      case "TypeError":
      case "RangeError":
      case "SyntaxError":
      case "ReferenceError":
      case "Error":
        return name;
      default:
        return "other";
    }
  }

  function objectAttrs(value) {
    return value && typeof value === "object" && !Array.isArray(value)
      ? value
      : {};
  }

  function currentParentSpanId() {
    const activeSpan = spanStorage.getStore();
    return typeof activeSpan?.spanId === "string" ? activeSpan.spanId : null;
  }

  function startSpan(name, attrs = {}, options = {}) {
    if (!isEnabled()) {
      return { span: makeNoopTelemetrySpan() };
    }

    let execState;
    try {
      execState = getCurrentExecState();
    } catch {
      return { span: makeNoopTelemetrySpan() };
    }

    const state = getTraceState(execState);
    const spanId = `span-${++state.spanCounter}`;
    const parentSpanId = currentParentSpanId();
    const parentTrace = sanitizeParentTrace(options?.parentTrace);
    const startMs = performance.now();
    let ended = false;

    const span = Object.freeze({
      end(options = {}) {
        if (ended) {
          return;
        }
        ended = true;
        state.openSpanCount -= 1;

        const endMs = performance.now();
        if (state.spans.length >= maxResponseMetaTraceSpans) {
          state.droppedSpanCount += 1;
          return;
        }

        const startAttrs = objectAttrs(attrs);
        const endAttrs = objectAttrs(options.attrs);
        const record = {
          id: spanId,
          name: sanitizeTraceName(name),
          start_ms: roundTraceMs(startMs - state.startedAtMs),
          duration_ms: roundTraceMs(endMs - startMs),
          status: telemetryStatus(options.status),
          attrs: sanitizeTraceAttrs({ ...startAttrs, ...endAttrs }),
        };
        if (parentSpanId != null) {
          record.parent_id = parentSpanId;
        }
        if (parentTrace != null) {
          record.parent_trace = parentTrace;
        }
        state.spans.push(record);
      },
    });

    state.openSpanCount += 1;
    return { span, spanId, startMs };
  }

  function recordTimedSpan(name, options) {
    try {
      if (!isRecording() || !isPlainObject(options)) return;

      const activeSpan = spanStorage.getStore();
      if (typeof activeSpan?.spanId !== "string") return;
      const execState = getCurrentExecState();
      const state = traces.get(execState.id);
      if (state === undefined) return;

      const { startTimeMs, durationMs } = options;
      const endTimeMs = startTimeMs + durationMs;
      if (
        !Number.isFinite(startTimeMs) ||
        !Number.isFinite(durationMs) ||
        durationMs < 0 ||
        !Number.isFinite(endTimeMs) ||
        startTimeMs < state.startedAtMs ||
        startTimeMs < activeSpan.startMs ||
        endTimeMs > performance.now()
      )
        return;

      // Live spans may include concurrent siblings; all need room to end so
      // replayed children cannot eject their parents from the exported trace.
      if (
        state.spans.length >=
        maxResponseMetaTraceSpans - state.openSpanCount
      ) {
        state.droppedSpanCount += 1;
        return;
      }
      state.spans.push({
        id: `span-${++state.spanCounter}`,
        name: sanitizeTraceName(name),
        parent_id: activeSpan.spanId,
        start_ms: roundTraceMs(startTimeMs - state.startedAtMs),
        duration_ms: roundTraceMs(durationMs),
        status: "ok",
        attrs: {},
      });
    } catch {
      // Optional timing diagnostics must not change the command's outcome.
    }
  }

  function resultAttrsFor(result, resultAttrs) {
    if (typeof resultAttrs !== "function") {
      return undefined;
    }
    try {
      const attrs = resultAttrs(result);
      if (attrs && typeof attrs === "object" && !Array.isArray(attrs)) {
        return attrs;
      }
    } catch {
      // Telemetry must not affect runtime behavior.
    }
    return undefined;
  }

  const bridge = Object.freeze({
    isRecording,

    recordTimedSpan,

    startSpan(name, attrs = {}) {
      return startSpan(name, attrs).span;
    },

    async withSpan(name, attrs = {}, operation, options = {}) {
      if (typeof operation !== "function") {
        return undefined;
      }

      const resultAttrs =
        options && typeof options.resultAttrs === "function"
          ? options.resultAttrs
          : null;
      const errorAttrs =
        options && typeof options.errorAttrs === "function"
          ? options.errorAttrs
          : null;
      const { span, spanId, startMs } = startSpan(name, attrs, options);
      const run = async () => {
        try {
          const result = await operation();
          span.end({
            attrs: resultAttrsFor(result, resultAttrs),
            status: "ok",
          });
          return result;
        } catch (error) {
          span.end({
            attrs: {
              "error.kind": telemetryErrorKind(error),
              ...resultAttrsFor(error, errorAttrs),
            },
            status: "error",
          });
          throw error;
        }
      };

      if (!spanId) {
        return await run();
      }
      return await spanStorage.run({ spanId, startMs }, run);
    },
  });

  return Object.freeze({
    bridge,
    buildTrace,
    isEnabled,
  });
}

module.exports = {
  createResponseMetaTracer,
};
