use std::env;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use sky_protocol::Point;
use tiny_skia::{
    Color, FillRule, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};
use x11rb::connection::Connection;
use x11rb::protocol::render::ConnectionExt as _;
use x11rb::protocol::render::PictType;
use x11rb::protocol::shape::{self, SK, SO};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClipOrdering, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, ImageFormat, PropMode, StackMode, VisualClass, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// X11 property marking the virtual cursor overlay so window enumeration skips it.
pub const VIRTUAL_CURSOR_ATOM_NAME: &str = "_SKY_LINUX_VIRTUAL_CURSOR";

/// X11 property storing the target window ID the cursor is tracking.
pub const VIRTUAL_CURSOR_TARGET_ATOM_NAME: &str = "_SKY_LINUX_TARGET_WINDOW";

/// Base logical sprite dimension in 1x pixels.
pub const BASE_SPRITE_SIZE: f32 = 160.0;

/// Fixed physics simulation timestep (240 Hz).
pub const PHYSICS_DT: f32 = 1.0 / 240.0;

/// Exact 1x hotspot/pivot coordinate of the Sky cursor path.
pub const CURSOR_PIVOT_X: f32 = 0.10782;
pub const CURSOR_PIVOT_Y: f32 = 2.85552;

const FRAME_INTERVAL: Duration = Duration::from_micros(16_667); // ~60 Hz
const WAIT_TIMEOUT: Duration = Duration::from_millis(1500);
const FADE_DURATION_SECS: f32 = 0.44;
const IDLE_HIDE_DELAY_SECS: f32 = 3.5;
const LONG_MOVE_THRESHOLD: f32 = 196.0;
const CLICK_PULSE_DURATION_SECS: f32 = 0.11;

// Exact sky_linux_x64 spring constants
const MOVE_SPRING_K: f32 = 685.3892;
const MOVE_SPRING_C: f32 = 43.9823;
const HEADING_IDLE_K: f32 = 4873.8787;
const HEADING_IDLE_C: f32 = 120.0787;
const HEADING_VEL_K: f32 = 8056.8199;
const HEADING_VEL_C: f32 = 147.2061;
const SQUASH_Y_K: f32 = 4374.3399;
const SQUASH_Y_C: f32 = 95.2399;
const PRESS_SPRING_K: f32 = 1800.0;
const PRESS_SPRING_C: f32 = 68.0;

/// Virtual cursor operating mode controlled by `SKY_LINUX_WINDOW_CURSOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualCursorMode {
    Animated,
    Instant,
    Disabled,
}

/// Parse an optional `SKY_LINUX_WINDOW_CURSOR` value into a `VirtualCursorMode`.
///
/// Unset (`None`) or `"animated"` (case-insensitive) -> `Animated` (enabled by default).
/// `"instant"` (case-insensitive) -> `Instant`.
/// `"disabled"` or any other string -> `Disabled`.
pub fn parse_virtual_cursor_mode(raw: Option<&str>) -> VirtualCursorMode {
    match raw {
        None => VirtualCursorMode::Animated,
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "animated" => VirtualCursorMode::Animated,
            "instant" => VirtualCursorMode::Instant,
            _ => VirtualCursorMode::Disabled,
        },
    }
}

/// Read `SKY_LINUX_WINDOW_CURSOR` from the process environment.
///
/// - Unset (`NotPresent`) or `"animated"` (case-insensitive) -> `Animated` (enabled by default!)
/// - `"instant"` (case-insensitive) -> `Instant`
/// - `"disabled"`, any other string, or non-UTF8 -> `Disabled`
pub fn virtual_cursor_mode() -> VirtualCursorMode {
    match env::var("SKY_LINUX_WINDOW_CURSOR") {
        Err(env::VarError::NotPresent) => VirtualCursorMode::Animated,
        Err(env::VarError::NotUnicode(_)) => VirtualCursorMode::Disabled,
        Ok(v) => parse_virtual_cursor_mode(Some(&v)),
    }
}

/// Returns `true` when the virtual cursor is not disabled.
pub fn is_virtual_cursor_enabled() -> bool {
    virtual_cursor_mode() != VirtualCursorMode::Disabled
}

/// Evaluate exact CSS `cubic-bezier(0.42, 0.0, 0.58, 1.0)` (ease-in-out) at `x in [0, 1]`.
pub fn css_ease_in_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    // P1 = (0.42, 0.0), P2 = (0.58, 1.0)
    const X1: f32 = 0.42;
    const X2: f32 = 0.58;

    let sample_x = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * X1 + 3.0 * inv * u * u * X2 + u * u * u
    };
    let sample_dx = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * X1 + 6.0 * inv * u * (X2 - X1) + 3.0 * u * u * (1.0 - X2)
    };

    // Solve Bx(u) = x via Newton-Raphson with bracketed bisection fallback
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    let mut u = x;
    for _ in 0..8 {
        let err = sample_x(u) - x;
        if err.abs() < 1e-6 {
            break;
        }
        if err < 0.0 {
            lo = u;
        } else {
            hi = u;
        }
        let d = sample_dx(u);
        let next = if d.abs() > 1e-6 {
            u - err / d
        } else {
            0.5 * (lo + hi)
        };
        if next > lo && next < hi {
            u = next;
        } else {
            u = 0.5 * (lo + hi);
        }
    }

    // With y1 = 0.0, y2 = 1.0: By(u) = 3*(1-u)*u^2 + u^3 = u^2 * (3 - 2*u)
    (u * u * (3.0 - 2.0 * u)).clamp(0.0, 1.0)
}

/// Fast 3-pass Kovesi Gaussian approximation via O(N) separable sliding-window box blur
/// on premultiplied RGBA buffers (`buf.len() >= w * h * 4`).
pub fn kovesi_box_blur_rgba(buf: &mut [u8], w: usize, h: usize, sigma: f32) {
    if sigma <= 0.05 || w == 0 || h == 0 || buf.len() < w * h * 4 {
        return;
    }

    // Peter Kovesi (2010) "Fast Almost-Gaussian Filtering", n = 3 box passes
    const PASSES: usize = 3;
    let w_ideal = ((12.0 * sigma * sigma / PASSES as f32) + 1.0).sqrt();
    let mut wl = (w_ideal.floor() as usize).max(1);
    if wl % 2 == 0 {
        wl = wl.saturating_sub(1).max(1);
    }
    let wu = wl + 2;
    let wl_f = wl as f32;
    let m_ideal = (12.0 * sigma * sigma - (PASSES as f32) * wl_f * wl_f - 4.0 * (PASSES as f32) * wl_f
        - 3.0 * (PASSES as f32))
        / (-4.0 * wl_f - 4.0);
    let m = (m_ideal.round() as isize).clamp(0, PASSES as isize) as usize;

    let mut tmp = vec![0u8; w * h * 4];
    for pass in 0..PASSES {
        let box_w = if pass < m { wl } else { wu };
        let r = (box_w.saturating_sub(1)) / 2;
        if r == 0 {
            continue;
        }
        box_blur_h_rgba(&buf[..w * h * 4], &mut tmp, w, h, r);
        box_blur_v_rgba(&tmp, &mut buf[..w * h * 4], w, h, r);
    }
}

fn box_blur_h_rgba(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let diam = (2 * r + 1) as u32;
    let half = diam / 2;
    let max_x = w - 1;

    for y in 0..h {
        let row = y * w * 4;
        let mut acc = [0u32; 4];

        // Window for x = 0: clamp(k, 0, max_x) for k in -r..=r
        let p0 = row;
        let left_count = (r + 1) as u32;
        for c in 0..4 {
            acc[c] = u32::from(src[p0 + c]) * left_count;
        }
        for k in 1..=r {
            let sx = k.min(max_x);
            let idx = row + sx * 4;
            for c in 0..4 {
                acc[c] += u32::from(src[idx + c]);
            }
        }

        for x in 0..w {
            let out = row + x * 4;
            for c in 0..4 {
                dst[out + c] = ((acc[c] + half) / diam).min(255) as u8;
            }
            // Slide window from x to x + 1: remove (x - r), add (x + 1 + r)
            let rem_x = x.saturating_sub(r);
            let add_x = (x + 1 + r).min(max_x);
            let rem_idx = row + rem_x * 4;
            let add_idx = row + add_x * 4;
            for c in 0..4 {
                acc[c] = acc[c] + u32::from(src[add_idx + c]) - u32::from(src[rem_idx + c]);
            }
        }
    }
}

fn box_blur_v_rgba(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let diam = (2 * r + 1) as u32;
    let half = diam / 2;
    let max_y = h - 1;
    let row_bytes = w * 4;

    let mut col_acc = vec![0u32; row_bytes];
    let top_count = (r + 1) as u32;
    for i in 0..row_bytes {
        col_acc[i] = u32::from(src[i]) * top_count;
    }
    for k in 1..=r {
        let sy = k.min(max_y) * row_bytes;
        for i in 0..row_bytes {
            col_acc[i] += u32::from(src[sy + i]);
        }
    }

    for y in 0..h {
        let out_row = y * row_bytes;
        for i in 0..row_bytes {
            dst[out_row + i] = ((col_acc[i] + half) / diam).min(255) as u8;
        }
        let rem_row = y.saturating_sub(r) * row_bytes;
        let add_row = (y + 1 + r).min(max_y) * row_bytes;
        for i in 0..row_bytes {
            col_acc[i] = col_acc[i] + u32::from(src[add_row + i]) - u32::from(src[rem_row + i]);
        }
    }
}

/// Compute exact Rec.709 luminance contrast dimming factor from `sky_linux_x64`:
/// `t = clamp((Y / 255.0 / 0.026172) * 5.0 - 2.0, 0.0, 1.0)`
/// `factor = (1.0 - 0.1073 * t) * (1.0 - 0.2183 * t)`
pub fn rec709_contrast_dimming(r: f32, g: f32, b: f32) -> f32 {
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let t = ((y / 255.0 / 0.026172) * 5.0 - 2.0).clamp(0.0, 1.0);
    (1.0 - 0.1073 * t) * (1.0 - 0.2183 * t)
}

/// Compute even sprite dimension for a DPI scale: `((ceil(160.0 * s) as u32) + 1) & !1`.
pub fn sprite_size_for_scale(scale: f32) -> u32 {
    let s = scale.clamp(0.5, 4.0);
    (((BASE_SPRITE_SIZE * s).ceil() as u32) + 1) & !1
}

/// Build the exact 1x Codex Sky liquid-glass cursor vector path.
pub fn build_sky_cursor_path() -> Path {
    let mut pb = PathBuilder::new();
    pb.move_to(0.10782, 2.85552);
    pb.cubic_to(-0.42552, 1.16208, 1.11042, -0.44532, 2.72844, 0.11286);
    pb.line_to(15.77412, 4.61736);
    pb.cubic_to(17.56692, 5.23728, 17.70120, 7.83846, 15.98292, 8.65710);
    pb.line_to(10.68174, 11.17944);
    pb.line_to(8.27190, 16.72650);
    pb.cubic_to(7.48998, 18.52650, 5.00418, 18.38628, 4.41180, 16.50906);
    pb.line_to(0.10782, 2.85552);
    pb.close();
    pb.finish().expect("valid static Sky cursor path")
}

/// Reusable 2D spring using Velocity Verlet integration.
#[derive(Debug, Clone, Copy)]
struct Spring1 {
    x: f32,
    v: f32,
    target: f32,
    k: f32,
    c: f32,
}

impl Spring1 {
    fn new(initial: f32, k: f32, c: f32) -> Self {
        Self {
            x: initial,
            v: 0.0,
            target: initial,
            k,
            c,
        }
    }

    fn snap(&mut self, value: f32) {
        self.x = value;
        self.target = value;
        self.v = 0.0;
    }

    fn step_with_kc(&mut self, dt: f32, k: f32, c: f32) {
        let a0 = -k * (self.x - self.target) - c * self.v;
        let x_next = self.x + self.v * dt + 0.5 * a0 * dt * dt;
        let v_half = self.v + 0.5 * a0 * dt;
        let v_next = (v_half - 0.5 * k * (x_next - self.target) * dt) / (1.0 + 0.5 * c * dt);
        self.x = x_next;
        self.v = v_next;
    }

    fn step(&mut self, dt: f32) {
        self.step_with_kc(dt, self.k, self.c);
    }

    fn is_settled(&self, pos_eps: f32, vel_eps: f32) -> bool {
        (self.x - self.target).abs() <= pos_eps && self.v.abs() <= vel_eps
    }
}

#[derive(Debug, Clone, Copy)]
struct Spring2 {
    x: Spring1,
    y: Spring1,
}

impl Spring2 {
    fn new(x: f32, y: f32, k: f32, c: f32) -> Self {
        Self {
            x: Spring1::new(x, k, c),
            y: Spring1::new(y, k, c),
        }
    }

    fn snap(&mut self, x: f32, y: f32) {
        self.x.snap(x);
        self.y.snap(y);
    }

    fn set_target(&mut self, x: f32, y: f32) {
        self.x.target = x;
        self.y.target = y;
    }

    fn step(&mut self, dt: f32) {
        self.x.step(dt);
        self.y.step(dt);
    }

    fn dist_to_target(&self) -> f32 {
        (self.x.x - self.x.target).hypot(self.y.x - self.y.target)
    }

    fn speed(&self) -> f32 {
        self.x.v.hypot(self.y.v)
    }
}

/// Arc-length parameterized cubic Bezier path for long moves (`dist >= 196.0`).
#[derive(Debug, Clone)]
struct CurvedArcPath {
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    /// Cumulative arc length table across `SAMPLES + 1` uniform parameter steps.
    arc_lengths: [f32; 65],
    total_length: f32,
    progress: Spring1,
}

impl CurvedArcPath {
    fn select_path(start: (f32, f32), end: (f32, f32), vel: (f32, f32)) -> Self {
        let dx = end.0 - start.0;
        let dy = end.1 - start.1;
        let dist = dx.hypot(dy).max(1.0);
        let dir_x = dx / dist;
        let dir_y = dy / dist;

        // Perpendicular unit vector
        let perp_x = -dir_y;
        let perp_y = dir_x;

        // Pick a gentle, natural bow side: align with existing lateral velocity if moving,
        // otherwise bow slightly upward (-Y) for a classic sweeping cursor arc.
        let lateral_vel = vel.0 * perp_x + vel.1 * perp_y;
        let sign = if lateral_vel.abs() > 40.0 {
            lateral_vel.signum()
        } else if perp_y <= 0.0 {
            1.0
        } else {
            -1.0
        };

        let bow = (dist * 0.11).clamp(18.0, 92.0) * sign;

        // Small tangent continuity contribution from existing velocity
        let speed = vel.0.hypot(vel.1);
        let vel_scale = if speed > 10.0 {
            (0.05 * speed).min(dist * 0.22) / speed
        } else {
            0.0
        };

        let p0 = start;
        let p1 = (
            start.0 + dx * 0.33 + perp_x * bow + vel.0 * vel_scale,
            start.1 + dy * 0.33 + perp_y * bow + vel.1 * vel_scale,
        );
        let p2 = (
            start.0 + dx * 0.67 + perp_x * bow * 0.85,
            start.1 + dy * 0.67 + perp_y * bow * 0.85,
        );
        let p3 = end;

        let mut arc_lengths = [0.0f32; 65];
        let mut prev = p0;
        let mut accum = 0.0f32;
        for i in 1..=64 {
            let u = i as f32 / 64.0;
            let pt = eval_cubic(p0, p1, p2, p3, u);
            accum += (pt.0 - prev.0).hypot(pt.1 - prev.1);
            arc_lengths[i] = accum;
            prev = pt;
        }
        let total_length = accum.max(1.0);

        // Project initial velocity onto initial path tangent
        let tangent0 = (p1.0 - p0.0, p1.1 - p0.1);
        let t0_len = tangent0.0.hypot(tangent0.1).max(1.0);
        let forward_v = (vel.0 * tangent0.0 + vel.1 * tangent0.1) / t0_len;
        let init_progress_v = (forward_v / total_length).clamp(0.0, 3.0);

        let mut progress = Spring1::new(0.0, MOVE_SPRING_K, MOVE_SPRING_C);
        progress.target = 1.0;
        progress.v = init_progress_v;

        Self {
            p0,
            p1,
            p2,
            p3,
            arc_lengths,
            total_length,
            progress,
        }
    }

    fn sample_arc_fraction(&self, frac: f32) -> (f32, f32) {
        let f = frac.clamp(0.0, 1.0);
        if f <= 0.0 {
            return self.p0;
        }
        if f >= 1.0 {
            return self.p3;
        }
        let target_len = f * self.total_length;
        // Binary search cumulative arc_lengths
        let mut lo = 0usize;
        let mut hi = 64usize;
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if self.arc_lengths[mid] <= target_len {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let seg_start = self.arc_lengths[lo];
        let seg_end = self.arc_lengths[hi];
        let seg_t = if (seg_end - seg_start) > 1e-5 {
            ((target_len - seg_start) / (seg_end - seg_start)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = (lo as f32 + seg_t) / 64.0;
        eval_cubic(self.p0, self.p1, self.p2, self.p3, u)
    }
}

fn eval_cubic(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    u: f32,
) -> (f32, f32) {
    let inv = 1.0 - u;
    let b0 = inv * inv * inv;
    let b1 = 3.0 * inv * inv * u;
    let b2 = 3.0 * inv * u * u;
    let b3 = u * u * u;
    (
        b0 * p0.0 + b1 * p1.0 + b2 * p2.0 + b3 * p3.0,
        b0 * p0.1 + b1 * p1.1 + b2 * p2.1 + b3 * p3.1,
    )
}

/// Snapshot of physics state consumed by `SkyCursorRenderer`.
#[derive(Debug, Clone, Copy)]
pub struct CursorVisualState {
    pub x: f32,
    pub y: f32,
    pub tilt_rad: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub press_scale: f32,
    pub opacity: f32,
}

/// Exact 240 Hz Velocity Verlet physics engine for the Codex Sky virtual cursor.
#[derive(Debug, Clone)]
pub struct SkyCursorPhysics {
    mode: VirtualCursorMode,
    initialized: bool,
    pos_spring: Spring2,
    active_path: Option<CurvedArcPath>,
    vel_x: f32,
    vel_y: f32,
    tilt: Spring1,
    scale_x: f32,
    scale_y: Spring1,
    press_scale: Spring1,
    pressed: bool,
    pulse_remaining: f32,
    fade_target: bool,
    fade_progress: f32,
    idle_elapsed: f32,
    accumulator: f32,
}

impl SkyCursorPhysics {
    pub fn new(mode: VirtualCursorMode) -> Self {
        Self {
            mode,
            initialized: false,
            pos_spring: Spring2::new(0.0, 0.0, MOVE_SPRING_K, MOVE_SPRING_C),
            active_path: None,
            vel_x: 0.0,
            vel_y: 0.0,
            tilt: Spring1::new(0.0, HEADING_IDLE_K, HEADING_IDLE_C),
            scale_x: 1.0,
            scale_y: Spring1::new(1.0, SQUASH_Y_K, SQUASH_Y_C),
            press_scale: Spring1::new(1.0, PRESS_SPRING_K, PRESS_SPRING_C),
            pressed: false,
            pulse_remaining: 0.0,
            fade_target: false,
            fade_progress: 0.0,
            idle_elapsed: 0.0,
            accumulator: 0.0,
        }
    }

    pub fn mode(&self) -> VirtualCursorMode {
        self.mode
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Current pointer position in floating-point coordinates.
    pub fn position(&self) -> (f32, f32) {
        (self.pos_spring.x.x, self.pos_spring.y.x)
    }

    /// Current pointer position rounded to `sky_protocol::Point`.
    pub fn point(&self) -> Point {
        Point {
            x: self
                .pos_spring
                .x
                .x
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16,
            y: self
                .pos_spring
                .y
                .x
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16,
        }
    }

    /// Target pointer position.
    pub fn target(&self) -> (f32, f32) {
        (self.pos_spring.x.target, self.pos_spring.y.target)
    }

    /// Whether a curved Bezier long-move arc is currently active.
    pub fn has_active_curved_path(&self) -> bool {
        self.active_path.is_some()
    }

    /// Current eased visibility opacity in `0.0..=1.0`.
    pub fn opacity(&self) -> f32 {
        css_ease_in_out(self.fade_progress)
    }

    /// Current visual state snapshot for rendering.
    pub fn visual_state(&self) -> CursorVisualState {
        CursorVisualState {
            x: self.pos_spring.x.x,
            y: self.pos_spring.y.x,
            tilt_rad: self.tilt.x,
            scale_x: self.scale_x,
            scale_y: self.scale_y.x.clamp(0.65, 1.35),
            press_scale: self.press_scale.x.clamp(0.55, 1.2),
            opacity: self.opacity(),
        }
    }

    /// Command the cursor to move to `(x, y)`.
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.idle_elapsed = 0.0;
        self.fade_target = true;

        if !self.initialized || self.mode == VirtualCursorMode::Instant {
            self.initialized = true;
            self.active_path = None;
            self.pos_spring.snap(x, y);
            self.vel_x = 0.0;
            self.vel_y = 0.0;
            self.tilt.snap(0.0);
            self.scale_x = 1.0;
            self.scale_y.snap(1.0);
            if self.mode == VirtualCursorMode::Instant {
                self.fade_progress = 1.0;
            }
            return;
        }

        let cur = (self.pos_spring.x.x, self.pos_spring.y.x);
        let dist = (x - cur.0).hypot(y - cur.1);
        self.pos_spring.set_target(x, y);

        if dist >= LONG_MOVE_THRESHOLD {
            self.active_path = Some(CurvedArcPath::select_path(
                cur,
                (x, y),
                (self.vel_x, self.vel_y),
            ));
        } else {
            self.active_path = None;
        }
    }

    /// Set mouse button pressed state (`1.0` released <-> `0.7` pressed).
    pub fn set_pressed(&mut self, pressed: bool) {
        self.pressed = pressed;
        if pressed {
            self.idle_elapsed = 0.0;
            if self.initialized {
                self.fade_target = true;
            }
        }
        if self.mode == VirtualCursorMode::Instant {
            self.press_scale.snap(if pressed { 0.7 } else { 1.0 });
        }
    }

    /// Trigger a click pulse at `(x, y)`.
    pub fn click_pulse(&mut self, x: f32, y: f32) {
        self.move_to(x, y);
        self.pulse_remaining = CLICK_PULSE_DURATION_SECS;
        if self.mode == VirtualCursorMode::Instant {
            self.press_scale.snap(0.7);
        }
    }

    /// Cancel any in-flight movement animation at the current position.
    pub fn cancel(&mut self) {
        self.active_path = None;
        let (x, y) = self.position();
        self.pos_spring.snap(x, y);
        self.vel_x = 0.0;
        self.vel_y = 0.0;
    }

    /// Immediately hide the cursor (e.g. before screenshot capture or explicit hide).
    pub fn hide_immediately(&mut self) {
        self.active_path = None;
        self.pressed = false;
        self.pulse_remaining = 0.0;
        self.fade_target = false;
        self.fade_progress = 0.0;
        self.vel_x = 0.0;
        self.vel_y = 0.0;
        self.tilt.snap(0.0);
        self.scale_x = 1.0;
        self.scale_y.snap(1.0);
        self.press_scale.snap(1.0);
    }

    /// Start graceful idle fade-out (`0.44s` ease-in-out).
    pub fn start_fade_out(&mut self) {
        self.fade_target = false;
    }

    /// True once position has settled at target (used by `move_to_and_wait`).
    pub fn is_position_settled(&self) -> bool {
        if self.active_path.is_some() {
            return false;
        }
        self.pos_spring.dist_to_target() < 0.75 && self.pos_spring.speed() < 12.0
    }

    /// True if any spring, path, pulse, or fade animation is currently active.
    pub fn is_animating(&self) -> bool {
        if !self.is_position_settled() {
            return true;
        }
        if self.pulse_remaining > 0.0 {
            return true;
        }
        let target_fade = if self.fade_target { 1.0 } else { 0.0 };
        if (self.fade_progress - target_fade).abs() > 1e-3 {
            return true;
        }
        if !self.tilt.is_settled(0.002, 0.02) {
            return true;
        }
        if !self.scale_y.is_settled(0.002, 0.02) {
            return true;
        }
        if (self.scale_x - 1.0).abs() > 0.002 {
            return true;
        }
        if !self.press_scale.is_settled(0.002, 0.02) {
            return true;
        }
        false
    }

    /// Time remaining until idle auto-hide triggers (if currently visible and idle).
    pub fn time_until_idle_hide(&self) -> Option<Duration> {
        if !self.initialized || !self.fade_target || self.pressed {
            return None;
        }
        let rem = (IDLE_HIDE_DELAY_SECS - self.idle_elapsed).max(0.0);
        Some(Duration::from_secs_f32(rem))
    }

    /// Advance simulation by `dt_secs` using fixed 240 Hz Velocity Verlet substeps.
    pub fn advance(&mut self, dt_secs: f32) {
        let clamped_dt = dt_secs.clamp(0.0, 0.25);
        self.accumulator += clamped_dt;
        while self.accumulator >= PHYSICS_DT {
            self.step_fixed(PHYSICS_DT);
            self.accumulator -= PHYSICS_DT;
        }
    }

    /// Perform a single fixed `dt = 1/240s` Velocity Verlet step.
    pub fn step_fixed(&mut self, dt: f32) {
        if !self.initialized {
            return;
        }

        // 1. Position step: curved Bezier arc for long moves, direct Spring2 for short moves
        let prev_x = self.pos_spring.x.x;
        let prev_y = self.pos_spring.y.x;

        if let Some(mut path) = self.active_path.take() {
            path.progress.step(dt);
            let frac = path.progress.x.clamp(0.0, 1.0);
            let (nx, ny) = path.sample_arc_fraction(frac);
            let vx = (nx - prev_x) / dt;
            let vy = (ny - prev_y) / dt;
            self.pos_spring.x.x = nx;
            self.pos_spring.y.x = ny;
            self.pos_spring.x.v = vx;
            self.pos_spring.y.v = vy;
            self.vel_x = vx;
            self.vel_y = vy;

            let dist_rem = (nx - path.p3.0).hypot(ny - path.p3.1);
            let finished = (path.progress.x >= 0.985 && dist_rem < 8.0)
                || (path.progress.x >= 1.0 && path.progress.v.abs() < 0.05);
            if !finished {
                self.active_path = Some(path);
            }
        } else {
            self.pos_spring.step(dt);
            self.vel_x = self.pos_spring.x.v;
            self.vel_y = self.pos_spring.y.v;
        }

        // 2. Heading / tilt spring (velocity-aligned when moving, return spring when resting)
        let speed = self.vel_x.hypot(self.vel_y);
        if speed > 15.0 {
            let tilt_target = (self.vel_x / 1800.0).clamp(-1.0, 1.0) * 0.30
                + (self.vel_y / 3600.0).clamp(-1.0, 1.0) * 0.06;
            self.tilt.target = tilt_target.clamp(-0.34, 0.34);
            self.tilt.step_with_kc(dt, HEADING_VEL_K, HEADING_VEL_C);
        } else {
            self.tilt.target = 0.0;
            self.tilt.step_with_kc(dt, HEADING_IDLE_K, HEADING_IDLE_C);
        }

        // 3. Velocity squash & stretch
        // scale_x = 1.0 + 0.38 * s; scale_y spring toward 1.0 - 0.18 * s
        let s = (speed / 2400.0).clamp(0.0, 1.0);
        self.scale_x = 1.0 + 0.38 * s;
        self.scale_y.target = 1.0 - 0.18 * s;
        self.scale_y.step(dt);

        // 4. Press / click pulse scale spring (1.0 <-> 0.7)
        if self.pulse_remaining > 0.0 {
            self.pulse_remaining = (self.pulse_remaining - dt).max(0.0);
        }
        let effective_pressed = self.pressed || self.pulse_remaining > 0.0;
        self.press_scale.target = if effective_pressed { 0.7 } else { 1.0 };
        self.press_scale.step(dt);

        // 5. Idle auto-hide (3.5s when settled and not pressed) & 0.44s ease-in-out fade
        if self.fade_target && !effective_pressed && self.is_position_settled() {
            self.idle_elapsed += dt;
            if self.idle_elapsed >= IDLE_HIDE_DELAY_SECS {
                self.fade_target = false;
            }
        } else if effective_pressed || !self.is_position_settled() {
            self.idle_elapsed = 0.0;
        }

        let fade_rate = 1.0 / FADE_DURATION_SECS;
        if self.fade_target {
            self.fade_progress = (self.fade_progress + dt * fade_rate).min(1.0);
        } else {
            self.fade_progress = (self.fade_progress - dt * fade_rate).max(0.0);
        }
    }
}

/// Reusable Codex Sky liquid-glass cursor renderer shared by X11 and Wayland backends.
pub struct SkyCursorRenderer {
    scale: f32,
    sprite_size: u32,
    fog_size: u32,
    /// Precomputed 3-pass Kovesi-blurred fog mask alpha in `0.0..=1.0` (`fog_size * fog_size`).
    fog_mask: Vec<f32>,
    /// Precomputed frosted sky-blue/white glass aura (premultiplied RGBA, `fog_size * fog_size * 4`).
    frosted_aura_rgba: Vec<u8>,
    cursor_path: Path,
}

impl SkyCursorRenderer {
    /// Construct a renderer for the given DPI scale (clamped to `[0.5, 4.0]`).
    pub fn new(scale: f32) -> Self {
        let scale = scale.clamp(0.5, 4.0);
        let sprite_size = sprite_size_for_scale(scale);
        let fog_size = (114.0 * scale).ceil().max(4.0) as u32;
        let cursor_path = build_sky_cursor_path();

        // 1. Build fog mask: ceil(114.0 * s) square with r = 21.0 * s circle blurred with sigma = 12.0 * s
        let fog_mask = build_fog_mask(fog_size, scale);

        // 2. Build frosted sky-blue glass aura using exact backdrop blend 0.61*win + 0.39*wall
        //    with Rec.709 luminance contrast dimming and sigma = 17.0 * s blur
        let frosted_aura_rgba = build_frosted_aura(fog_size, scale, &fog_mask, None);

        Self {
            scale,
            sprite_size,
            fog_size,
            fog_mask,
            frosted_aura_rgba,
            cursor_path,
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn sprite_size(&self) -> u32 {
        self.sprite_size
    }

    /// Default hotspot offset `(x, y)` in sprite pixels (center of sprite).
    pub fn hotspot(&self) -> (i32, i32) {
        let half = (self.sprite_size / 2) as i32;
        (half, half)
    }

    /// Reference to the precomputed fog mask alpha values (`fog_size * fog_size`).
    pub fn fog_mask(&self) -> &[f32] {
        &self.fog_mask
    }

    pub fn fog_size(&self) -> u32 {
        self.fog_size
    }

    /// Render the liquid-glass cursor frame into premultiplied BGRA bytes (`sprite_size * sprite_size * 4`),
    /// placing the cursor pivot at the default sprite center `(sprite_size/2, sprite_size/2)`.
    pub fn render_bgra(&self, state: &CursorVisualState) -> Vec<u8> {
        let half = (self.sprite_size / 2) as f32;
        self.render_bgra_at_pivot(state, half, half, None)
    }

    /// Render the liquid-glass cursor frame into premultiplied BGRA bytes (`sprite_size * sprite_size * 4`),
    /// placing the cursor pivot `(0.10782, 2.85552)` at `(pivot_x, pivot_y)` in sprite pixel coordinates.
    ///
    /// Optional `backdrop_rgb` overrides the default white (`#FFFFFF`) window sample in the
    /// `0.61 * win + 0.39 * wall` frosted-glass blend.
    pub fn render_bgra_at_pivot(
        &self,
        state: &CursorVisualState,
        pivot_x: f32,
        pivot_y: f32,
        backdrop_rgb: Option<(u8, u8, u8)>,
    ) -> Vec<u8> {
        let rgba = self.render_rgba_at_pivot(state, pivot_x, pivot_y, backdrop_rgb);
        rgba_to_bgra(&rgba)
    }

    /// Render the liquid-glass cursor frame into premultiplied RGBA bytes (`sprite_size * sprite_size * 4`).
    pub fn render_rgba_at_pivot(
        &self,
        state: &CursorVisualState,
        pivot_x: f32,
        pivot_y: f32,
        backdrop_rgb: Option<(u8, u8, u8)>,
    ) -> Vec<u8> {
        let size = self.sprite_size;
        let pixel_count = (size * size) as usize;
        let opacity = state.opacity.clamp(0.0, 1.0);
        if opacity <= 0.001 {
            return vec![0u8; pixel_count * 4];
        }

        let mut pixmap = Pixmap::new(size, size).expect("valid cursor pixmap dimensions");
        let s = self.scale;
        let press = state.press_scale.clamp(0.55, 1.2);
        let sx = state.scale_x.clamp(0.75, 1.6);
        let sy = state.scale_y.clamp(0.65, 1.35);

        // 1. Composite frosted sky-blue liquid-glass halo centered around the arrow centroid
        //    (arrow body center in 1x coords is roughly (7.0, 8.2) relative to pivot (0.10782, 2.85552))
        let aura_buf;
        let aura_slice: &[u8] = if let Some(rgb) = backdrop_rgb {
            aura_buf = build_frosted_aura(self.fog_size, s, &self.fog_mask, Some(rgb));
            &aura_buf
        } else {
            &self.frosted_aura_rgba
        };

        let cos_t = state.tilt_rad.cos();
        let sin_t = state.tilt_rad.sin();
        let local_cx = (7.2 - CURSOR_PIVOT_X) * s * press;
        let local_cy = (8.0 - CURSOR_PIVOT_Y) * s * press;
        let halo_cx = pivot_x + (local_cx * cos_t - local_cy * sin_t);
        let halo_cy = pivot_y + (local_cx * sin_t + local_cy * cos_t);

        blit_aura_premul(
            pixmap.data_mut(),
            size as usize,
            size as usize,
            aura_slice,
            self.fog_size as usize,
            self.fog_size as usize,
            halo_cx,
            halo_cy,
            press,
        );

        // 2. Build arrow transform:
        //    Translate pivot to origin -> scale by DPI * press * squash/stretch -> rotate tilt -> translate to (pivot_x, pivot_y)
        let arrow_transform = Transform::from_translate(-CURSOR_PIVOT_X, -CURSOR_PIVOT_Y)
            .post_scale(s * press * sx, s * press * sy)
            .post_rotate(state.tilt_rad.to_degrees())
            .post_translate(pivot_x, pivot_y);

        // Subtle dark drop shadow right beneath the arrow for contrast on bright white surfaces
        let mut shadow_paint = Paint::default();
        shadow_paint.set_color(Color::from_rgba8(8, 16, 28, 64));
        shadow_paint.anti_alias = true;
        let shadow_stroke = Stroke {
            width: 3.0 * s,
            line_join: LineJoin::Miter,
            miter_limit: 10.0,
            ..Stroke::default()
        };
        let shadow_xform = arrow_transform.post_translate(0.0, 1.25 * s);
        pixmap.stroke_path(
            &self.cursor_path,
            &shadow_paint,
            &shadow_stroke,
            shadow_xform,
            None,
        );

        // 3. Frosted-glass smoked interior fill: exact rgba(0, 0, 0, 41)
        let mut fill_paint = Paint::default();
        fill_paint.set_color(Color::from_rgba8(0, 0, 0, 41));
        fill_paint.anti_alias = true;
        pixmap.fill_path(
            &self.cursor_path,
            &fill_paint,
            FillRule::Winding,
            arrow_transform,
            None,
        );

        // 4. Bright white liquid-glass rim stroke: exact rgba(255, 255, 255, 204), width 2.0 * s, miter 10.0
        let mut stroke_paint = Paint::default();
        stroke_paint.set_color(Color::from_rgba8(255, 255, 255, 204));
        stroke_paint.anti_alias = true;
        let rim_stroke = Stroke {
            width: 2.0 * s,
            line_join: LineJoin::Miter,
            miter_limit: 10.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &self.cursor_path,
            &stroke_paint,
            &rim_stroke,
            arrow_transform,
            None,
        );

        let mut out = pixmap.take();

        // 5. Fade-in / fade-out Gaussian blur: sigma = (1.0 - opacity) * 7.0 * s, then opacity multiply
        if opacity < 0.999 {
            let fade_sigma = (1.0 - opacity) * 7.0 * s;
            if fade_sigma > 0.05 {
                kovesi_box_blur_rgba(&mut out, size as usize, size as usize, fade_sigma);
            }
            for px in out.chunks_exact_mut(4) {
                px[0] = ((f32::from(px[0]) * opacity).round() as u32).min(255) as u8;
                px[1] = ((f32::from(px[1]) * opacity).round() as u32).min(255) as u8;
                px[2] = ((f32::from(px[2]) * opacity).round() as u32).min(255) as u8;
                px[3] = ((f32::from(px[3]) * opacity).round() as u32).min(255) as u8;
            }
        }

        out
    }
}

fn build_fog_mask(fog_size: u32, scale: f32) -> Vec<f32> {
    let mut pm = Pixmap::new(fog_size, fog_size).expect("valid fog pixmap dimensions");
    let center = fog_size as f32 * 0.5;
    let radius = 21.0 * scale;

    if let Some(circle) = PathBuilder::from_circle(center, center, radius) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(255, 255, 255, 255));
        paint.anti_alias = true;
        pm.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
    }

    let mut rgba = pm.take();
    kovesi_box_blur_rgba(&mut rgba, fog_size as usize, fog_size as usize, 12.0 * scale);
    rgba.chunks_exact(4)
        .map(|px| f32::from(px[3]) / 255.0)
        .collect()
}

fn build_frosted_aura(
    fog_size: u32,
    scale: f32,
    fog_mask: &[f32],
    win_override: Option<(u8, u8, u8)>,
) -> Vec<u8> {
    let w = fog_size as usize;
    let h = fog_size as usize;

    // Exact frosted sky-blue glow: #6699CC wall + #FFFFFF (or sampled) win, 0.61*win + 0.39*wall
    let (wr, wg, wb) = win_override
        .map(|(r, g, b)| (f32::from(r), f32::from(g), f32::from(b)))
        .unwrap_or((255.0, 255.0, 255.0));
    let (wall_r, wall_g, wall_b) = (0x66 as f32, 0x99 as f32, 0xCC as f32);

    let blend_r = 0.61 * wr + 0.39 * wall_r;
    let blend_g = 0.61 * wg + 0.39 * wall_g;
    let blend_b = 0.61 * wb + 0.39 * wall_b;

    let factor = rec709_contrast_dimming(blend_r, blend_g, blend_b);
    let tint_r = (blend_r * factor).clamp(0.0, 255.0);
    let tint_g = (blend_g * factor).clamp(0.0, 255.0);
    let tint_b = (blend_b * factor).clamp(0.0, 255.0);

    // Seed with luminous frosted glass halo modulated by fog_mask, then blur with sigma = 17.0 * s
    // and re-mask softly with fog_mask for clean edges inside the fog canvas.
    let mut aura = vec![0u8; w * h * 4];
    for (i, &m) in fog_mask.iter().enumerate() {
        let a = (m * 0.72).clamp(0.0, 1.0);
        aura[i * 4] = (tint_r * a).round().clamp(0.0, 255.0) as u8;
        aura[i * 4 + 1] = (tint_g * a).round().clamp(0.0, 255.0) as u8;
        aura[i * 4 + 2] = (tint_b * a).round().clamp(0.0, 255.0) as u8;
        aura[i * 4 + 3] = (255.0 * a).round().clamp(0.0, 255.0) as u8;
    }

    kovesi_box_blur_rgba(&mut aura, w, h, 17.0 * scale);

    // Re-apply subtle sky-blue inner glass bloom weighted by the 12*s fog mask so core stays crisp
    for (i, &m) in fog_mask.iter().enumerate() {
        let base_a = f32::from(aura[i * 4 + 3]) / 255.0;
        let inner_a = (m * 0.42).clamp(0.0, 1.0);
        let out_a = (base_a + inner_a * (1.0 - base_a)).clamp(0.0, 0.78);
        let out_r = (f32::from(aura[i * 4]) + tint_r * inner_a * (1.0 - base_a)).clamp(0.0, 255.0);
        let out_g =
            (f32::from(aura[i * 4 + 1]) + tint_g * inner_a * (1.0 - base_a)).clamp(0.0, 255.0);
        let out_b =
            (f32::from(aura[i * 4 + 2]) + tint_b * inner_a * (1.0 - base_a)).clamp(0.0, 255.0);
        let max_c = out_a * 255.0;
        aura[i * 4] = out_r.min(max_c).round() as u8;
        aura[i * 4 + 1] = out_g.min(max_c).round() as u8;
        aura[i * 4 + 2] = out_b.min(max_c).round() as u8;
        aura[i * 4 + 3] = max_c.round() as u8;
    }

    aura
}

#[allow(clippy::too_many_arguments)]
fn blit_aura_premul(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    src: &[u8],
    src_w: usize,
    src_h: usize,
    center_x: f32,
    center_y: f32,
    scale_factor: f32,
) {
    let inv_scale = 1.0 / scale_factor.clamp(0.55, 1.25);
    let half_sw = src_w as f32 * 0.5;
    let half_sh = src_h as f32 * 0.5;
    let draw_half_w = half_sw * scale_factor;
    let draw_half_h = half_sh * scale_factor;

    let x0 = ((center_x - draw_half_w).floor() as isize).clamp(0, dst_w as isize) as usize;
    let x1 = ((center_x + draw_half_w).ceil() as isize).clamp(0, dst_w as isize) as usize;
    let y0 = ((center_y - draw_half_h).floor() as isize).clamp(0, dst_h as isize) as usize;
    let y1 = ((center_y + draw_half_h).ceil() as isize).clamp(0, dst_h as isize) as usize;

    for y in y0..y1 {
        let sy_f = (y as f32 - center_y) * inv_scale + half_sh;
        if sy_f < 0.0 || sy_f >= (src_h - 1) as f32 {
            continue;
        }
        let sy = sy_f as usize;
        let fy = sy_f - sy as f32;
        let row0 = sy * src_w * 4;
        let row1 = (sy + 1) * src_w * 4;
        let dst_row = y * dst_w * 4;

        for x in x0..x1 {
            let sx_f = (x as f32 - center_x) * inv_scale + half_sw;
            if sx_f < 0.0 || sx_f >= (src_w - 1) as f32 {
                continue;
            }
            let sx = sx_f as usize;
            let fx = sx_f - sx as f32;

            let i00 = row0 + sx * 4;
            let i10 = i00 + 4;
            let i01 = row1 + sx * 4;
            let i11 = i01 + 4;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            let out = dst_row + x * 4;
            for c in 0..4 {
                let val = f32::from(src[i00 + c]) * w00
                    + f32::from(src[i10 + c]) * w10
                    + f32::from(src[i01 + c]) * w01
                    + f32::from(src[i11 + c]) * w11;
                dst[out + c] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Convert premultiplied RGBA bytes to premultiplied BGRA bytes (X11 32-bit ARGB & Wayland ARGB8888).
pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = vec![0u8; rgba.len()];
    for (dst, src) in bgra.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    bgra
}

enum CursorCmd {
    MoveTo {
        target_window: Option<u32>,
        pos: Point,
        waiter: Option<SyncSender<()>>,
    },
    ReportDesktopPointer {
        target_window: Option<u32>,
        pos: Point,
        pressed: bool,
    },
    SetPressed(bool),
    ClickPulse(Point),
    Cancel,
    Hide,
    Shutdown,
}

/// X11 Codex Sky liquid-glass virtual cursor overlay running on a dedicated 60 Hz render / 240 Hz physics thread.
pub struct VirtualCursor {
    tx: Sender<CursorCmd>,
    join: Option<JoinHandle<()>>,
}

impl VirtualCursor {
    /// Start the X11 virtual cursor overlay for `screen_num`.
    ///
    /// Returns `None` when `SKY_LINUX_WINDOW_CURSOR` is disabled, when X11 cannot connect,
    /// or when no X11 compositor / 32-bit ARGB visual is available.
    pub fn new(screen_num: usize) -> Option<Self> {
        let mode = virtual_cursor_mode();
        if mode == VirtualCursorMode::Disabled {
            return None;
        }

        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<()>>(1);
        let join = thread::Builder::new()
            .name("sky-x11-cursor".to_string())
            .spawn(move || {
                run_x11_cursor_thread(screen_num, mode, rx, ready_tx);
            })
            .ok()?;

        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => Some(Self {
                tx,
                join: Some(join),
            }),
            _ => {
                let _ = join.join();
                None
            }
        }
    }

    pub fn move_to(&self, pos: Point) {
        let _ = self.tx.send(CursorCmd::MoveTo {
            target_window: None,
            pos,
            waiter: None,
        });
    }

    /// Move to `pos` (restacking above `target_window` if provided) and block until the arrival
    /// animation settles or 1500 ms elapses. Instant when `VirtualCursorMode::Instant`.
    pub fn move_to_and_wait(&self, target_window: Option<u32>, pos: Point) {
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(CursorCmd::MoveTo {
                target_window,
                pos,
                waiter: Some(done_tx),
            })
            .is_ok()
        {
            let _ = done_rx.recv_timeout(WAIT_TIMEOUT);
        }
    }

    pub fn report_desktop_pointer(&self, target_window: Option<u32>, pos: Point, pressed: bool) {
        let _ = self.tx.send(CursorCmd::ReportDesktopPointer {
            target_window,
            pos,
            pressed,
        });
    }

    pub fn set_pressed(&self, pressed: bool) {
        let _ = self.tx.send(CursorCmd::SetPressed(pressed));
    }

    pub fn click_pulse(&self, pos: Point) {
        let _ = self.tx.send(CursorCmd::ClickPulse(pos));
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(CursorCmd::Cancel);
    }

    pub fn hide(&self) {
        let _ = self.tx.send(CursorCmd::Hide);
    }
}

impl Drop for VirtualCursor {
    fn drop(&mut self) {
        let _ = self.tx.send(CursorCmd::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

struct X11Atoms {
    wm_name: Atom,
    net_wm_name: Atom,
    utf8_string: Atom,
    net_wm_pid: Atom,
    net_wm_window_type: Atom,
    net_wm_window_type_tooltip: Atom,
    net_wm_bypass_compositor: Atom,
    virtual_cursor: Atom,
    target_window: Atom,
}

impl X11Atoms {
    fn intern(conn: &RustConnection) -> Result<Self> {
        let intern = |name: &str| -> Result<Atom> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        Ok(Self {
            wm_name: intern("WM_NAME")?,
            net_wm_name: intern("_NET_WM_NAME")?,
            utf8_string: intern("UTF8_STRING")?,
            net_wm_pid: intern("_NET_WM_PID")?,
            net_wm_window_type: intern("_NET_WM_WINDOW_TYPE")?,
            net_wm_window_type_tooltip: intern("_NET_WM_WINDOW_TYPE_TOOLTIP")?,
            net_wm_bypass_compositor: intern("_NET_WM_BYPASS_COMPOSITOR")?,
            virtual_cursor: intern(VIRTUAL_CURSOR_ATOM_NAME)?,
            target_window: intern(VIRTUAL_CURSOR_TARGET_ATOM_NAME)?,
        })
    }
}

fn check_x11_compositor(conn: &RustConnection, screen_num: usize) -> Result<()> {
    let cm_name = format!("_NET_WM_CM_S{screen_num}");
    let cm_atom = conn.intern_atom(false, cm_name.as_bytes())?.reply()?.atom;
    let owner = conn.get_selection_owner(cm_atom)?.reply()?.owner;
    if owner == x11rb::NONE {
        return Err(anyhow!("no X11 compositor owns {cm_name}"));
    }
    Ok(())
}

fn query_xft_dpi_scale(conn: &RustConnection, root: u32) -> f32 {
    let reply = conn
        .get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 16384)
        .ok()
        .and_then(|c| c.reply().ok());
    if let Some(reply) = reply {
        if let Ok(text) = std::str::from_utf8(&reply.value) {
            for line in text.lines() {
                if let Some(rest) = line.trim().strip_prefix("Xft.dpi:") {
                    if let Ok(dpi) = rest.trim().parse::<f32>() {
                        if dpi.is_finite() && dpi > 0.0 {
                            return (dpi / 96.0).clamp(0.5, 4.0);
                        }
                    }
                }
            }
        }
    }
    1.0
}

fn find_argb32_visual(conn: &RustConnection, screen_num: usize) -> Option<u32> {
    let screen = &conn.setup().roots[screen_num];
    let formats = conn.render_query_pict_formats().ok()?.reply().ok()?;

    for depth in &screen.allowed_depths {
        if depth.depth != 32 {
            continue;
        }
        for visual in &depth.visuals {
            if visual.class != VisualClass::TRUE_COLOR {
                continue;
            }
            for ps in &formats.screens {
                for pd in &ps.depths {
                    if pd.depth != 32 {
                        continue;
                    }
                    for pv in &pd.visuals {
                        if pv.visual == visual.visual_id
                            && let Some(pf) = formats.formats.iter().find(|f| f.id == pv.format)
                            && pf.type_ == PictType::DIRECT
                            && pf.direct.alpha_mask != 0
                        {
                            return Some(visual.visual_id);
                        }
                    }
                }
            }
        }
    }
    None
}

fn run_x11_cursor_thread(
    requested_screen: usize,
    mode: VirtualCursorMode,
    rx: Receiver<CursorCmd>,
    ready_tx: SyncSender<Result<()>>,
) {
    let setup_res = init_x11_overlay(requested_screen);
    let overlay = match setup_res {
        Ok(o) => {
            let _ = ready_tx.send(Ok(()));
            o
        }
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };

    let mut physics = SkyCursorPhysics::new(mode);
    let mut mapped = false;
    let mut last_target_window: Option<u32> = None;
    let mut pending_waiters: Vec<SyncSender<()>> = Vec::new();
    let mut last_tick = Instant::now();
    let mut needs_redraw = false;

    loop {
        let timeout = if physics.is_animating() || !pending_waiters.is_empty() {
            FRAME_INTERVAL
        } else if let Some(rem) = physics.time_until_idle_hide() {
            rem.min(Duration::from_millis(250))
        } else {
            Duration::from_millis(250)
        };

        let mut shutdown = false;
        match rx.recv_timeout(timeout) {
            Ok(cmd) => {
                process_x11_cmd(
                    cmd,
                    &overlay,
                    &mut physics,
                    &mut mapped,
                    &mut last_target_window,
                    &mut pending_waiters,
                    &mut needs_redraw,
                    &mut shutdown,
                );
                // Drain any queued commands in the same frame batch
                while !shutdown {
                    match rx.try_recv() {
                        Ok(more) => {
                            process_x11_cmd(
                                more,
                                &overlay,
                                &mut physics,
                                &mut mapped,
                                &mut last_target_window,
                                &mut pending_waiters,
                                &mut needs_redraw,
                                &mut shutdown,
                            );
                        }
                        Err(_) => break,
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                shutdown = true;
            }
        }

        if shutdown {
            for w in pending_waiters.drain(..) {
                let _ = w.try_send(());
            }
            break;
        }

        let now = Instant::now();
        let dt = now.saturating_duration_since(last_tick).as_secs_f32();
        last_tick = now;

        let was_animating = physics.is_animating();
        physics.advance(dt);

        if physics.is_position_settled() && !pending_waiters.is_empty() {
            for w in pending_waiters.drain(..) {
                let _ = w.try_send(());
            }
        }

        let vis = physics.visual_state();
        if vis.opacity <= 0.001 {
            if mapped {
                let _ = overlay.conn.unmap_window(overlay.win);
                let _ = overlay.conn.flush();
                mapped = false;
            }
            needs_redraw = false;
            continue;
        }

        if needs_redraw || was_animating || physics.is_animating() || !mapped {
            let (hx, hy) = overlay.renderer.hotspot();
            let win_x = vis.x.round() as i32 - hx;
            let win_y = vis.y.round() as i32 - hy;

            let _ = overlay.conn.configure_window(
                overlay.win,
                &ConfigureWindowAux::new().x(win_x).y(win_y),
            );
            if !mapped {
                let _ = overlay.conn.map_window(overlay.win);
                restack_overlay(&overlay, last_target_window);
                mapped = true;
            }

            let bgra = overlay.renderer.render_bgra(&vis);
            draw_x11_bgra(
                &overlay.conn,
                overlay.win,
                overlay.gc,
                overlay.renderer.sprite_size(),
                &bgra,
            );
            needs_redraw = false;
        }
    }

    overlay.cleanup();
}

#[allow(clippy::too_many_arguments)]
fn process_x11_cmd(
    cmd: CursorCmd,
    overlay: &X11Overlay,
    physics: &mut SkyCursorPhysics,
    mapped: &mut bool,
    last_target_window: &mut Option<u32>,
    pending_waiters: &mut Vec<SyncSender<()>>,
    needs_redraw: &mut bool,
    shutdown: &mut bool,
) {
    match cmd {
        CursorCmd::MoveTo {
            target_window,
            pos,
            waiter,
        } => {
            if target_window != *last_target_window {
                *last_target_window = target_window;
                update_target_window_prop(overlay, target_window);
                if *mapped {
                    restack_overlay(overlay, target_window);
                }
            }
            physics.move_to(f32::from(pos.x), f32::from(pos.y));
            *needs_redraw = true;
            if let Some(w) = waiter {
                if physics.mode() == VirtualCursorMode::Instant || physics.is_position_settled() {
                    let _ = w.try_send(());
                } else {
                    pending_waiters.push(w);
                }
            }
        }
        CursorCmd::ReportDesktopPointer {
            target_window,
            pos,
            pressed,
        } => {
            if target_window != *last_target_window {
                *last_target_window = target_window;
                update_target_window_prop(overlay, target_window);
                if *mapped {
                    restack_overlay(overlay, target_window);
                }
            }
            physics.move_to(f32::from(pos.x), f32::from(pos.y));
            physics.set_pressed(pressed);
            *needs_redraw = true;
        }
        CursorCmd::SetPressed(pressed) => {
            physics.set_pressed(pressed);
            *needs_redraw = true;
        }
        CursorCmd::ClickPulse(pos) => {
            physics.click_pulse(f32::from(pos.x), f32::from(pos.y));
            *needs_redraw = true;
        }
        CursorCmd::Cancel => {
            physics.cancel();
            for w in pending_waiters.drain(..) {
                let _ = w.try_send(());
            }
            *needs_redraw = true;
        }
        CursorCmd::Hide => {
            physics.hide_immediately();
            if *mapped {
                let _ = overlay.conn.unmap_window(overlay.win);
                let _ = overlay.conn.flush();
                *mapped = false;
            }
            for w in pending_waiters.drain(..) {
                let _ = w.try_send(());
            }
            *needs_redraw = false;
        }
        CursorCmd::Shutdown => {
            *shutdown = true;
        }
    }
}

struct X11Overlay {
    conn: RustConnection,
    root: u32,
    win: u32,
    gc: u32,
    colormap: u32,
    atoms: X11Atoms,
    renderer: SkyCursorRenderer,
}

impl X11Overlay {
    fn cleanup(self) {
        let _ = self.conn.unmap_window(self.win);
        let _ = self.conn.free_gc(self.gc);
        let _ = self.conn.destroy_window(self.win);
        let _ = self.conn.free_colormap(self.colormap);
        let _ = self.conn.flush();
    }
}

fn init_x11_overlay(requested_screen: usize) -> Result<X11Overlay> {
    let (conn, default_screen) = RustConnection::connect(None)?;
    let screen_num = if requested_screen < conn.setup().roots.len() {
        requested_screen
    } else {
        default_screen
    };

    check_x11_compositor(&conn, screen_num)?;

    let root = conn.setup().roots[screen_num].root;
    let visual = find_argb32_visual(&conn, screen_num)
        .ok_or_else(|| anyhow!("no 32-bit ARGB TrueColor visual available on X11 screen"))?;

    let scale = query_xft_dpi_scale(&conn, root);
    let renderer = SkyCursorRenderer::new(scale);
    let size = renderer.sprite_size();

    let colormap = conn.generate_id()?;
    conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?;

    let win = conn.generate_id()?;
    let aux = CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(0)
        .border_pixel(0)
        .colormap(colormap);

    conn.create_window(
        32,
        win,
        root,
        0,
        0,
        size as u16,
        size as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &aux,
    )?;

    let atoms = X11Atoms::intern(&conn)?;

    // Exact X11 properties required by Sky Linux virtual cursor
    let title = b"Sky Linux virtual cursor";
    conn.change_property8(
        PropMode::REPLACE,
        win,
        atoms.wm_name,
        AtomEnum::STRING,
        title,
    )?;
    conn.change_property8(
        PropMode::REPLACE,
        win,
        atoms.net_wm_name,
        atoms.utf8_string,
        title,
    )?;

    // WM_HINTS: flags = InputHint (1), input = 0
    let wm_hints: [u32; 9] = [1, 0, 0, 0, 0, 0, 0, 0, 0];
    conn.change_property32(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_HINTS,
        AtomEnum::WM_HINTS,
        &wm_hints,
    )?;

    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms.net_wm_pid,
        AtomEnum::CARDINAL,
        &[std::process::id()],
    )?;

    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms.net_wm_window_type,
        AtomEnum::ATOM,
        &[atoms.net_wm_window_type_tooltip],
    )?;

    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms.net_wm_bypass_compositor,
        AtomEnum::CARDINAL,
        &[0u32],
    )?;

    conn.change_property32(
        PropMode::REPLACE,
        win,
        atoms.virtual_cursor,
        AtomEnum::CARDINAL,
        &[1u32],
    )?;

    // Empty XShape input region -> 100% click-through
    let _ = shape::rectangles(
        &conn,
        SO::SET,
        SK::INPUT,
        ClipOrdering::UNSORTED,
        win,
        0,
        0,
        &[],
    );

    let gc = conn.generate_id()?;
    conn.create_gc(gc, win, &CreateGCAux::new())?;
    conn.flush()?;

    Ok(X11Overlay {
        conn,
        root,
        win,
        gc,
        colormap,
        atoms,
        renderer,
    })
}

fn update_target_window_prop(overlay: &X11Overlay, target_window: Option<u32>) {
    match target_window {
        Some(wid) if wid != 0 => {
            let _ = overlay.conn.change_property32(
                PropMode::REPLACE,
                overlay.win,
                overlay.atoms.target_window,
                AtomEnum::WINDOW,
                &[wid],
            );
        }
        _ => {
            let _ = overlay
                .conn
                .delete_property(overlay.win, overlay.atoms.target_window);
        }
    }
}

fn restack_overlay(overlay: &X11Overlay, target_window: Option<u32>) {
    if let Some(tw) = target_window
        && tw != 0
        && tw != overlay.root
        && tw != overlay.win
    {
        let _ = overlay.conn.configure_window(
            overlay.win,
            &ConfigureWindowAux::new()
                .sibling(tw)
                .stack_mode(StackMode::ABOVE),
        );
    } else {
        let _ = overlay.conn.configure_window(
            overlay.win,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        );
    }
}

fn draw_x11_bgra(conn: &RustConnection, win: u32, gc: u32, size: u32, bgra: &[u8]) {
    let row_bytes = (size as usize) * 4;
    if row_bytes == 0 || bgra.len() < row_bytes * (size as usize) {
        return;
    }
    // Chunk into strips if image is very large (e.g. 4x HiDPI) so we never exceed X11 request size
    let max_chunk_bytes = 240_000usize;
    if bgra.len() <= max_chunk_bytes {
        let _ = conn.put_image(
            ImageFormat::Z_PIXMAP,
            win,
            gc,
            size as u16,
            size as u16,
            0,
            0,
            0,
            32,
            bgra,
        );
    } else {
        let rows_per_strip = (max_chunk_bytes / row_bytes).max(1);
        let mut y = 0usize;
        while y < size as usize {
            let h = (size as usize - y).min(rows_per_strip);
            let start = y * row_bytes;
            let end = (y + h) * row_bytes;
            let _ = conn.put_image(
                ImageFormat::Z_PIXMAP,
                win,
                gc,
                size as u16,
                h as u16,
                0,
                y as i16,
                0,
                32,
                &bgra[start..end],
            );
            y += h;
        }
    }
    let _ = conn.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn mode_parsing_defaults_to_animated_and_handles_all_cases() {
        assert_eq!(parse_virtual_cursor_mode(None), VirtualCursorMode::Animated);
        assert_eq!(
            parse_virtual_cursor_mode(Some("animated")),
            VirtualCursorMode::Animated
        );
        assert_eq!(
            parse_virtual_cursor_mode(Some("  ANIMATED ")),
            VirtualCursorMode::Animated
        );
        assert_eq!(
            parse_virtual_cursor_mode(Some("instant")),
            VirtualCursorMode::Instant
        );
        assert_eq!(
            parse_virtual_cursor_mode(Some("InStAnT")),
            VirtualCursorMode::Instant
        );
        assert_eq!(
            parse_virtual_cursor_mode(Some("disabled")),
            VirtualCursorMode::Disabled
        );
        assert_eq!(
            parse_virtual_cursor_mode(Some("off")),
            VirtualCursorMode::Disabled
        );
        assert_eq!(
            parse_virtual_cursor_mode(Some("")),
            VirtualCursorMode::Disabled
        );
    }

    #[test]
    fn env_virtual_cursor_mode_respects_sky_linux_window_cursor() {
        let _guard = ENV_LOCK.lock().unwrap();
        let prev = env::var_os("SKY_LINUX_WINDOW_CURSOR");

        unsafe {
            env::remove_var("SKY_LINUX_WINDOW_CURSOR");
        }
        assert_eq!(virtual_cursor_mode(), VirtualCursorMode::Animated);
        assert!(is_virtual_cursor_enabled());

        unsafe {
            env::set_var("SKY_LINUX_WINDOW_CURSOR", "instant");
        }
        assert_eq!(virtual_cursor_mode(), VirtualCursorMode::Instant);
        assert!(is_virtual_cursor_enabled());

        unsafe {
            env::set_var("SKY_LINUX_WINDOW_CURSOR", "disabled");
        }
        assert_eq!(virtual_cursor_mode(), VirtualCursorMode::Disabled);
        assert!(!is_virtual_cursor_enabled());

        unsafe {
            env::set_var("SKY_LINUX_WINDOW_CURSOR", "garbage");
        }
        assert_eq!(virtual_cursor_mode(), VirtualCursorMode::Disabled);
        assert!(!is_virtual_cursor_enabled());

        unsafe {
            match prev {
                Some(v) => env::set_var("SKY_LINUX_WINDOW_CURSOR", v),
                None => env::remove_var("SKY_LINUX_WINDOW_CURSOR"),
            }
        }
    }

    #[test]
    fn css_ease_in_out_matches_endpoints_and_symmetry() {
        assert_eq!(css_ease_in_out(0.0), 0.0);
        assert_eq!(css_ease_in_out(1.0), 1.0);
        assert!((css_ease_in_out(0.5) - 0.5).abs() < 1e-4);
        assert!(css_ease_in_out(0.25) < 0.25);
        assert!(css_ease_in_out(0.75) > 0.75);
        assert!(((css_ease_in_out(0.25) + css_ease_in_out(0.75)) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn kovesi_3pass_blur_spreads_impulse_and_preserves_mass() {
        let w = 31usize;
        let h = 31usize;
        let mut buf = vec![0u8; w * h * 4];
        // Place a solid 3x3 block in the center so rounding doesn't zero out mass
        for y in 14..=16 {
            for x in 14..=16 {
                let i = (y * w + x) * 4;
                buf[i] = 200;
                buf[i + 1] = 160;
                buf[i + 2] = 240;
                buf[i + 3] = 255;
            }
        }
        kovesi_box_blur_rgba(&mut buf, w, h, 2.5);

        let center = (15 * w + 15) * 4;
        assert!(buf[center + 3] > 0 && buf[center + 3] < 255);
        let neighbor = (15 * w + 18) * 4;
        assert!(buf[neighbor + 3] > 0);
        // Far corner remains untouched
        assert_eq!(buf[3], 0);
        // Symmetric horizontally and vertically
        assert_eq!(buf[(15 * w + 12) * 4 + 3], buf[(15 * w + 18) * 4 + 3]);
        assert_eq!(buf[(12 * w + 15) * 4 + 3], buf[(18 * w + 15) * 4 + 3]);
    }

    #[test]
    fn physics_short_move_converges_via_240hz_verlet_spring() {
        let mut phys = SkyCursorPhysics::new(VirtualCursorMode::Animated);
        phys.move_to(100.0, 100.0);
        assert_eq!(phys.position(), (100.0, 100.0));

        // Short move (< 196 px) uses direct Spring2, not curved path
        phys.move_to(220.0, 150.0);
        assert!(!phys.has_active_curved_path());

        // Step 0.8s at 240 Hz
        for _ in 0..192 {
            phys.step_fixed(PHYSICS_DT);
        }
        assert!(phys.is_position_settled());
        let (x, y) = phys.position();
        assert!((x - 220.0).abs() < 1.0, "x={x}");
        assert!((y - 150.0).abs() < 1.0, "y={y}");
    }

    #[test]
    fn physics_long_move_uses_curved_bezier_arc_and_converges() {
        let mut phys = SkyCursorPhysics::new(VirtualCursorMode::Animated);
        phys.move_to(100.0, 400.0);

        // Long move (>= 196 px) triggers curved cubic Bezier arc
        phys.move_to(900.0, 400.0);
        assert!(phys.has_active_curved_path());

        let mut max_lateral_dev = 0.0f32;
        for _ in 0..240 {
            phys.step_fixed(PHYSICS_DT);
            let (_, y) = phys.position();
            max_lateral_dev = max_lateral_dev.max((y - 400.0).abs());
        }

        // Curved arc must bow perceptibly off the straight chord
        assert!(
            max_lateral_dev > 10.0,
            "expected curved arc lateral bow > 10px, got {max_lateral_dev}"
        );
        assert!(phys.is_position_settled());
        let (x, y) = phys.position();
        assert!((x - 900.0).abs() < 1.0, "x={x}");
        assert!((y - 400.0).abs() < 1.0, "y={y}");
    }

    #[test]
    fn physics_press_scale_and_idle_autohide() {
        let mut phys = SkyCursorPhysics::new(VirtualCursorMode::Animated);
        phys.move_to(300.0, 300.0);
        // Fade in (0.44s) — step in 0.1s chunks (advance clamps large frame spikes to 0.1s)
        for _ in 0..6 {
            phys.advance(0.1);
        }
        assert!((phys.opacity() - 1.0).abs() < 0.01);

        // Press dips scale toward 0.7
        phys.set_pressed(true);
        for _ in 0..4 {
            phys.advance(0.1);
        }
        assert!(
            (phys.visual_state().press_scale - 0.7).abs() < 0.05,
            "press_scale={}",
            phys.visual_state().press_scale
        );

        // Does not auto-hide while pressed even after 5 seconds
        for _ in 0..50 {
            phys.advance(0.1);
        }
        assert!((phys.opacity() - 1.0).abs() < 0.01);

        // Release -> springs back to 1.0 and auto-hides after 3.5s + 0.44s fade
        phys.set_pressed(false);
        for _ in 0..4 {
            phys.advance(0.1);
        }
        assert!((phys.visual_state().press_scale - 1.0).abs() < 0.05);

        for _ in 0..42 {
            phys.advance(0.1);
        }
        assert!(
            phys.opacity() < 0.01,
            "expected idle fade-out, got opacity={}",
            phys.opacity()
        );
    }

    #[test]
    fn liquid_glass_renderer_produces_nonzero_sprite_at_hotspot() {
        let renderer = SkyCursorRenderer::new(1.0);
        assert_eq!(renderer.sprite_size(), 160);
        assert_eq!(renderer.hotspot(), (80, 80));
        assert_eq!(renderer.fog_size(), 114);

        let state = CursorVisualState {
            x: 500.0,
            y: 500.0,
            tilt_rad: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            press_scale: 1.0,
            opacity: 1.0,
        };
        let bgra = renderer.render_bgra(&state);
        assert_eq!(bgra.len(), 160 * 160 * 4);

        // Verify non-zero translucent halo + bright white rim pixels near hotspot
        let nonzero_alpha = bgra.chunks_exact(4).filter(|p| p[3] > 20).count();
        let bright_rim = bgra
            .chunks_exact(4)
            .filter(|p| p[3] > 180 && p[0] > 160 && p[1] > 160 && p[2] > 160)
            .count();
        assert!(nonzero_alpha > 400, "nonzero_alpha={nonzero_alpha}");
        assert!(bright_rim > 40, "bright_rim={bright_rim}");

        // Check pixel right around hotspot (80, 80) has visible ink from the arrow nose
        let idx = (80 * 160 + 80) * 4;
        assert!(
            bgra[idx + 3] > 100,
            "expected visible cursor nose at hotspot, alpha={}",
            bgra[idx + 3]
        );

        // Zero opacity yields completely transparent buffer
        let hidden_state = CursorVisualState {
            opacity: 0.0,
            ..state
        };
        let hidden = renderer.render_bgra(&hidden_state);
        assert!(hidden.iter().all(|&b| b == 0));
    }

    #[test]
    fn sprite_size_is_always_even_across_dpi_scales() {
        for &s in &[0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0] {
            let sz = sprite_size_for_scale(s);
            assert_eq!(sz % 2, 0, "scale={s} produced odd size {sz}");
            assert!(sz >= 80);
        }
    }
}
