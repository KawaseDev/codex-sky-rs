use std::env;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use serde::Deserialize;
use sky_protocol::Point;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_output, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use crate::virtual_cursor::{
    BASE_SPRITE_SIZE, SkyCursorPhysics, SkyCursorRenderer, VirtualCursorMode, virtual_cursor_mode,
};

const FRAME_INTERVAL: Duration = Duration::from_micros(16_667); // ~60 Hz
const WAIT_TIMEOUT: Duration = Duration::from_millis(1500);
const LOGICAL_SPRITE_SIZE: u32 = BASE_SPRITE_SIZE as u32; // 160x160 logical

enum WaylandCursorCmd {
    MoveTo {
        pos: Point,
        waiter: Option<SyncSender<()>>,
    },
    SetPressed(bool),
    ClickPulse(Point),
    Hide,
    Shutdown,
}

/// Native Wayland / Hyprland `wlr-layer-shell` liquid-glass virtual cursor overlay.
///
/// Renders the exact same 240 Hz Velocity Verlet physics and Kovesi frosted-glass cursor
/// as X11 on an `Overlay` layer surface sized `160x160` logical pixels, moved with zero-copy
/// `set_margin` and empty click-through `wl_region` across all connected outputs.
pub struct WaylandVirtualCursor {
    tx: Sender<WaylandCursorCmd>,
    pos: Arc<Mutex<Point>>,
    join: Option<JoinHandle<()>>,
}

impl WaylandVirtualCursor {
    /// Start the Wayland layer-shell virtual cursor thread.
    ///
    /// Returns `None` when `SKY_LINUX_WINDOW_CURSOR` is disabled or when Wayland /
    /// `zwlr_layer_shell_v1` is unavailable.
    pub fn new() -> Option<Self> {
        let mode = virtual_cursor_mode();
        if mode == VirtualCursorMode::Disabled {
            return None;
        }

        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<()>>(1);
        let pos = Arc::new(Mutex::new(Point { x: 0, y: 0 }));
        let pos_thread = Arc::clone(&pos);

        let join = thread::Builder::new()
            .name("sky-wayland-cursor".to_string())
            .spawn(move || {
                run_wayland_cursor_thread(mode, rx, pos_thread, ready_tx);
            })
            .ok()?;

        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => Some(Self {
                tx,
                pos,
                join: Some(join),
            }),
            _ => {
                let _ = join.join();
                None
            }
        }
    }

    pub fn move_to(&self, pos: Point) {
        let _ = self.tx.send(WaylandCursorCmd::MoveTo { pos, waiter: None });
    }

    /// Move to `pos` and wait until the arrival animation settles (capped at 1500 ms).
    pub fn move_to_and_wait(&self, pos: Point) {
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(WaylandCursorCmd::MoveTo {
                pos,
                waiter: Some(done_tx),
            })
            .is_ok()
        {
            let _ = done_rx.recv_timeout(WAIT_TIMEOUT);
        }
    }

    pub fn set_pressed(&self, pressed: bool) {
        let _ = self.tx.send(WaylandCursorCmd::SetPressed(pressed));
    }

    pub fn click_pulse(&self, pos: Point) {
        let _ = self.tx.send(WaylandCursorCmd::ClickPulse(pos));
    }

    pub fn hide(&self) {
        let _ = self.tx.send(WaylandCursorCmd::Hide);
    }

    pub fn position(&self) -> Point {
        *self.pos.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for WaylandVirtualCursor {
    fn drop(&mut self) {
        let _ = self.tx.send(WaylandCursorCmd::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct HyprMonitor {
    #[serde(default)]
    name: String,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
    #[serde(default = "default_scale")]
    scale: f32,
    #[serde(default)]
    transform: i32,
    #[serde(default)]
    focused: bool,
}

fn default_scale() -> f32 {
    1.0
}

#[derive(Debug, Clone)]
struct OutputGeometry {
    name: String,
    x: i32,
    y: i32,
    logical_w: i32,
    logical_h: i32,
    int_scale: i32,
    focused: bool,
}

impl OutputGeometry {
    fn contains(&self, gx: i32, gy: i32) -> bool {
        gx >= self.x
            && gx < self.x + self.logical_w.max(1)
            && gy >= self.y
            && gy < self.y + self.logical_h.max(1)
    }

    fn distance_sq(&self, gx: i32, gy: i32) -> i64 {
        let cx = gx.clamp(self.x, self.x + (self.logical_w - 1).max(0));
        let cy = gy.clamp(self.y, self.y + (self.logical_h - 1).max(0));
        let dx = i64::from(gx - cx);
        let dy = i64::from(gy - cy);
        dx * dx + dy * dy
    }
}

/// Compute non-negative `(margin_left, margin_top)` and in-buffer logical `(pivot_x, pivot_y)`
/// so the `160x160` layer surface stays strictly within the output bounds while placing the
/// cursor tip at exact `(gx, gy)`.
fn compute_surface_placement(
    out: &OutputGeometry,
    gx: f32,
    gy: f32,
    logical_size: u32,
) -> (i32, i32, f32, f32) {
    let half = (logical_size / 2) as i32;
    let local_x = gx - out.x as f32;
    let local_y = gy - out.y as f32;
    let max_left = (out.logical_w - logical_size as i32).max(0);
    let max_top = (out.logical_h - logical_size as i32).max(0);

    let margin_left = (local_x.round() as i32 - half).clamp(0, max_left);
    let margin_top = (local_y.round() as i32 - half).clamp(0, max_top);
    let pivot_x = local_x - margin_left as f32;
    let pivot_y = local_y - margin_top as f32;

    (margin_left, margin_top, pivot_x, pivot_y)
}

fn find_hyprland_socket() -> Option<PathBuf> {
    let sig = env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    if sig.trim().is_empty() {
        return None;
    }
    if let Ok(xdg) = env::var("XDG_RUNTIME_DIR") {
        let candidate = PathBuf::from(xdg)
            .join("hypr")
            .join(&sig)
            .join(".socket.sock");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    let fallback = PathBuf::from("/tmp/hypr").join(&sig).join(".socket.sock");
    if fallback.exists() {
        return Some(fallback);
    }
    None
}

fn query_hyprland_monitors() -> Vec<HyprMonitor> {
    let Some(sock) = find_hyprland_socket() else {
        return Vec::new();
    };
    let Ok(mut stream) = UnixStream::connect(sock) else {
        return Vec::new();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    if stream.write_all(b"j/monitors").is_err() {
        return Vec::new();
    }
    let _ = stream.flush();
    let mut raw = String::new();
    if stream.read_to_string(&mut raw).is_err() {
        return Vec::new();
    }
    serde_json::from_str(&raw).unwrap_or_default()
}

struct BoundOutput {
    wl_output: wl_output::WlOutput,
    geom: OutputGeometry,
}

struct DoubleShmBuffers {
    file: File,
    pool: wl_shm_pool::WlShmPool,
    buffers: [wl_buffer::WlBuffer; 2],
    busy: [bool; 2],
    frame_bytes: usize,
    pixel_size: u32,
    buffer_scale: i32,
}

impl DoubleShmBuffers {
    fn new(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<WaylandState>,
        pixel_size: u32,
        buffer_scale: i32,
        surface_idx: usize,
    ) -> Result<Self> {
        let stride = (pixel_size * 4) as i32;
        let frame_bytes = (stride as usize) * (pixel_size as usize);
        let total_bytes = frame_bytes * 2;

        let file = tempfile::tempfile()?;
        file.set_len(total_bytes as u64)?;

        let pool = shm.create_pool(file.as_fd(), total_bytes as i32, qh, ());
        let b0 = pool.create_buffer(
            0,
            pixel_size as i32,
            pixel_size as i32,
            stride,
            wl_shm::Format::Argb8888,
            qh,
            (surface_idx, 0),
        );
        let b1 = pool.create_buffer(
            frame_bytes as i32,
            pixel_size as i32,
            pixel_size as i32,
            stride,
            wl_shm::Format::Argb8888,
            qh,
            (surface_idx, 1),
        );

        Ok(Self {
            file,
            pool,
            buffers: [b0, b1],
            busy: [false, false],
            frame_bytes,
            pixel_size,
            buffer_scale,
        })
    }

    fn write_and_pick_slot(&mut self, bgra: &[u8]) -> Result<usize> {
        let slot = if !self.busy[0] {
            0
        } else if !self.busy[1] {
            1
        } else {
            0
        };
        let offset = (slot * self.frame_bytes) as u64;
        self.file.write_all_at(bgra, offset)?;
        self.busy[slot] = true;
        Ok(slot)
    }

    fn destroy(self) {
        self.buffers[0].destroy();
        self.buffers[1].destroy();
        self.pool.destroy();
    }
}

struct OutputOverlay {
    geom: OutputGeometry,
    surface: wl_surface::WlSurface,
    layer_surface: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    shm: DoubleShmBuffers,
    renderer: SkyCursorRenderer,
    configured: bool,
    closed: bool,
    visible: bool,
}

struct WaylandState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    outputs: Vec<BoundOutput>,
    overlays: Vec<OutputOverlay>,
}

impl WaylandState {
    fn new() -> Self {
        Self {
            compositor: None,
            shm: None,
            layer_shell: None,
            outputs: Vec::new(),
            overlays: Vec::new(),
        }
    }

    fn pick_overlay_for_point(&self, gx: i32, gy: i32) -> Option<usize> {
        if self.overlays.is_empty() {
            return None;
        }
        if let Some((idx, _)) = self
            .overlays
            .iter()
            .enumerate()
            .find(|(_, o)| !o.closed && o.geom.contains(gx, gy))
        {
            return Some(idx);
        }
        self.overlays
            .iter()
            .enumerate()
            .filter(|(_, o)| !o.closed)
            .min_by_key(|(_, o)| (o.geom.distance_sq(gx, gy), !o.geom.focused))
            .map(|(idx, _)| idx)
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    let comp: wl_compositor::WlCompositor =
                        registry.bind(name, version.min(4), qh, ());
                    state.compositor = Some(comp);
                }
                "wl_shm" => {
                    let shm: wl_shm::WlShm = registry.bind(name, version.min(1), qh, ());
                    state.shm = Some(shm);
                }
                "zwlr_layer_shell_v1" => {
                    let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
                        registry.bind(name, version.min(4), qh, ());
                    state.layer_shell = Some(shell);
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let out: wl_output::WlOutput = registry.bind(name, version.min(4), qh, idx);
                    state.outputs.push(BoundOutput {
                        wl_output: out,
                        geom: OutputGeometry {
                            name: String::new(),
                            x: 0,
                            y: 0,
                            logical_w: 1920,
                            logical_h: 1080,
                            int_scale: 1,
                            focused: idx == 0,
                        },
                    });
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_region::WlRegion, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_region::WlRegion,
        _: wl_region::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, (usize, usize)> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        &(overlay_idx, slot): &(usize, usize),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event
            && let Some(ov) = state.overlays.get_mut(overlay_idx)
            && slot < 2
        {
            ov.shm.busy[slot] = false;
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        &idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(bound) = state.outputs.get_mut(idx) else {
            return;
        };
        match event {
            wl_output::Event::Geometry { x, y, .. } => {
                bound.geom.x = x;
                bound.geom.y = y;
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let is_current = match flags {
                    WEnum::Value(mode) => mode.contains(wl_output::Mode::Current),
                    WEnum::Unknown(bits) => (bits & 1) != 0,
                };
                if is_current && width > 0 && height > 0 {
                    let s = bound.geom.int_scale.max(1);
                    bound.geom.logical_w = (width / s).max(1);
                    bound.geom.logical_h = (height / s).max(1);
                }
            }
            wl_output::Event::Scale { factor } => {
                let new_scale = factor.clamp(1, 4);
                let old_scale = bound.geom.int_scale.max(1);
                if new_scale != old_scale {
                    let phys_w = bound.geom.logical_w * old_scale;
                    let phys_h = bound.geom.logical_h * old_scale;
                    bound.geom.int_scale = new_scale;
                    bound.geom.logical_w = (phys_w / new_scale).max(1);
                    bound.geom.logical_h = (phys_h / new_scale).max(1);
                }
            }
            wl_output::Event::Name { name } => {
                bound.geom.name = name;
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &zwlr_layer_shell_v1::ZwlrLayerShellV1,
        _: zwlr_layer_shell_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, usize> for WaylandState {
    fn event(
        state: &mut Self,
        layer_surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        &overlay_idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, .. } => {
                layer_surface.ack_configure(serial);
                if let Some(ov) = state.overlays.get_mut(overlay_idx) {
                    ov.configured = true;
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(ov) = state.overlays.get_mut(overlay_idx) {
                    ov.closed = true;
                    ov.visible = false;
                }
            }
            _ => {}
        }
    }
}

fn init_wayland_session() -> Result<(
    Connection,
    EventQueue<WaylandState>,
    WaylandState,
    wl_region::WlRegion,
)> {
    let conn = Connection::connect_to_env()?;
    let display = conn.display();
    let mut event_queue = conn.new_event_queue::<WaylandState>();
    let qh = event_queue.handle();

    let mut state = WaylandState::new();
    let _registry = display.get_registry(&qh, ());
    event_queue.roundtrip(&mut state)?;
    // Second roundtrip collects wl_output geometry, mode, scale, and name events
    event_queue.roundtrip(&mut state)?;

    let compositor = state
        .compositor
        .clone()
        .ok_or_else(|| anyhow!("Wayland wl_compositor unavailable"))?;
    let shm = state
        .shm
        .clone()
        .ok_or_else(|| anyhow!("Wayland wl_shm unavailable"))?;
    let layer_shell = state
        .layer_shell
        .clone()
        .ok_or_else(|| anyhow!("Wayland zwlr_layer_shell_v1 unavailable"))?;

    // Enrich output geometries with exact Hyprland monitor layout when available
    let hypr_monitors = query_hyprland_monitors();
    for bound in &mut state.outputs {
        if let Some(m) = hypr_monitors.iter().find(|m| m.name == bound.geom.name) {
            let s = if m.scale.is_finite() && m.scale > 0.0 {
                m.scale
            } else {
                1.0
            };
            let rotated = matches!(m.transform, 1 | 3 | 5 | 7);
            let (raw_w, raw_h) = if rotated {
                (m.height, m.width)
            } else {
                (m.width, m.height)
            };
            bound.geom.x = m.x;
            bound.geom.y = m.y;
            bound.geom.logical_w = ((raw_w as f32) / s).round().max(1.0) as i32;
            bound.geom.logical_h = ((raw_h as f32) / s).round().max(1.0) as i32;
            // Use integer scale <= 4 for crisp HiDPI buffer_scale when scale is near-integer, else 1
            let rounded_s = s.round().clamp(1.0, 4.0);
            bound.geom.int_scale = if (s - rounded_s).abs() < 0.05 {
                rounded_s as i32
            } else {
                1
            };
            bound.geom.focused = m.focused;
        }
    }

    let empty_region = compositor.create_region(&qh, ());

    // Create one lightweight 160x160 Overlay layer surface per wl_output (or one default surface)
    let specs: Vec<(Option<wl_output::WlOutput>, OutputGeometry)> = if state.outputs.is_empty() {
        vec![(
            None,
            OutputGeometry {
                name: "default".to_string(),
                x: 0,
                y: 0,
                logical_w: 2560,
                logical_h: 1440,
                int_scale: 1,
                focused: true,
            },
        )]
    } else {
        state
            .outputs
            .iter()
            .map(|b| (Some(b.wl_output.clone()), b.geom.clone()))
            .collect()
    };

    for (idx, (out_opt, geom)) in specs.into_iter().enumerate() {
        let surface = compositor.create_surface(&qh, ());
        surface.set_input_region(Some(&empty_region));

        let layer_surface = layer_shell.get_layer_surface(
            &surface,
            out_opt.as_ref(),
            zwlr_layer_shell_v1::Layer::Overlay,
            "sky-virtual-cursor".to_string(),
            &qh,
            idx,
        );
        layer_surface.set_anchor(
            zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Left,
        );
        layer_surface.set_size(LOGICAL_SPRITE_SIZE, LOGICAL_SPRITE_SIZE);
        layer_surface.set_exclusive_zone(-1);
        layer_surface
            .set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
        layer_surface.set_margin(0, 0, 0, 0);
        // Initial empty commit to receive Configure before attaching buffers
        surface.commit();

        let buf_scale = geom.int_scale.clamp(1, 4);
        let renderer = SkyCursorRenderer::new(buf_scale as f32);
        let pixel_size = renderer.sprite_size();
        let shm_bufs = DoubleShmBuffers::new(&shm, &qh, pixel_size, buf_scale, idx)?;

        state.overlays.push(OutputOverlay {
            geom,
            surface,
            layer_surface,
            shm: shm_bufs,
            renderer,
            configured: false,
            closed: false,
            visible: false,
        });
    }

    // Receive and ack initial Configure events on all layer surfaces
    event_queue.roundtrip(&mut state)?;

    if !state.overlays.iter().any(|o| o.configured && !o.closed) {
        return Err(anyhow!(
            "Wayland compositor did not configure any wlr-layer-shell overlay surface"
        ));
    }

    Ok((conn, event_queue, state, empty_region))
}

fn hide_all_overlays(state: &mut WaylandState) {
    for ov in &mut state.overlays {
        if ov.visible && !ov.closed {
            ov.surface.attach(None, 0, 0);
            ov.surface.commit();
            ov.visible = false;
        }
    }
}

fn run_wayland_cursor_thread(
    mode: VirtualCursorMode,
    rx: Receiver<WaylandCursorCmd>,
    shared_pos: Arc<Mutex<Point>>,
    ready_tx: SyncSender<Result<()>>,
) {
    let (conn, mut event_queue, mut state, empty_region) = match init_wayland_session() {
        Ok(session) => {
            let _ = ready_tx.send(Ok(()));
            session
        }
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };

    let mut physics = SkyCursorPhysics::new(mode);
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
                process_wayland_cmd(
                    cmd,
                    &mut physics,
                    &shared_pos,
                    &mut pending_waiters,
                    &mut needs_redraw,
                    &mut shutdown,
                );
                while !shutdown {
                    match rx.try_recv() {
                        Ok(more) => {
                            process_wayland_cmd(
                                more,
                                &mut physics,
                                &shared_pos,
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

        if physics.is_initialized()
            && let Ok(mut guard) = shared_pos.lock()
        {
            *guard = physics.point();
        }

        if physics.is_position_settled() && !pending_waiters.is_empty() {
            for w in pending_waiters.drain(..) {
                let _ = w.try_send(());
            }
        }

        let vis = physics.visual_state();
        if vis.opacity <= 0.001 {
            if state.overlays.iter().any(|o| o.visible) {
                hide_all_overlays(&mut state);
                let _ = conn.flush();
                let _ = event_queue.roundtrip(&mut state);
            }
            needs_redraw = false;
            continue;
        }

        if needs_redraw || was_animating || physics.is_animating() {
            let target_idx = state.pick_overlay_for_point(vis.x.round() as i32, vis.y.round() as i32);
            if let Some(active_idx) = target_idx {
                // Hide any inactive monitor overlays
                for (i, ov) in state.overlays.iter_mut().enumerate() {
                    if i != active_idx && ov.visible && !ov.closed {
                        ov.surface.attach(None, 0, 0);
                        ov.surface.commit();
                        ov.visible = false;
                    }
                }

                if let Some(ov) = state.overlays.get_mut(active_idx)
                    && ov.configured
                    && !ov.closed
                {
                    let (margin_left, margin_top, pivot_x_logical, pivot_y_logical) =
                        compute_surface_placement(&ov.geom, vis.x, vis.y, LOGICAL_SPRITE_SIZE);
                    let scale_f = ov.shm.buffer_scale as f32;
                    let bgra = ov.renderer.render_bgra_at_pivot(
                        &vis,
                        pivot_x_logical * scale_f,
                        pivot_y_logical * scale_f,
                        None,
                    );

                    if let Ok(slot) = ov.shm.write_and_pick_slot(&bgra) {
                        ov.layer_surface.set_margin(margin_top, 0, 0, margin_left);
                        ov.surface.set_input_region(Some(&empty_region));
                        if ov.surface.version() >= 3 {
                            ov.surface.set_buffer_scale(ov.shm.buffer_scale);
                        }
                        ov.surface.attach(Some(&ov.shm.buffers[slot]), 0, 0);
                        let px = ov.shm.pixel_size as i32;
                        if ov.surface.version() >= 4 {
                            ov.surface.damage_buffer(0, 0, px, px);
                        } else {
                            ov.surface.damage(
                                0,
                                0,
                                LOGICAL_SPRITE_SIZE as i32,
                                LOGICAL_SPRITE_SIZE as i32,
                            );
                        }
                        ov.surface.commit();
                        ov.visible = true;
                    }
                }

                if conn.flush().is_err() || event_queue.roundtrip(&mut state).is_err() {
                    // Wayland display disconnected; exit cleanly
                    for w in pending_waiters.drain(..) {
                        let _ = w.try_send(());
                    }
                    break;
                }
            }
            needs_redraw = false;
        }
    }

    // Clean teardown
    hide_all_overlays(&mut state);
    for ov in state.overlays.drain(..) {
        ov.layer_surface.destroy();
        ov.surface.destroy();
        ov.shm.destroy();
    }
    empty_region.destroy();
    let _ = conn.flush();
}

#[allow(clippy::too_many_arguments)]
fn process_wayland_cmd(
    cmd: WaylandCursorCmd,
    physics: &mut SkyCursorPhysics,
    shared_pos: &Arc<Mutex<Point>>,
    pending_waiters: &mut Vec<SyncSender<()>>,
    needs_redraw: &mut bool,
    shutdown: &mut bool,
) {
    match cmd {
        WaylandCursorCmd::MoveTo { pos, waiter } => {
            physics.move_to(f32::from(pos.x), f32::from(pos.y));
            if let Ok(mut g) = shared_pos.lock() {
                *g = physics.point();
            }
            *needs_redraw = true;
            if let Some(w) = waiter {
                if physics.mode() == VirtualCursorMode::Instant || physics.is_position_settled() {
                    let _ = w.try_send(());
                } else {
                    pending_waiters.push(w);
                }
            }
        }
        WaylandCursorCmd::SetPressed(pressed) => {
            physics.set_pressed(pressed);
            *needs_redraw = true;
        }
        WaylandCursorCmd::ClickPulse(pos) => {
            physics.click_pulse(f32::from(pos.x), f32::from(pos.y));
            if let Ok(mut g) = shared_pos.lock() {
                *g = physics.point();
            }
            *needs_redraw = true;
        }
        WaylandCursorCmd::Hide => {
            physics.hide_immediately();
            for w in pending_waiters.drain(..) {
                let _ = w.try_send(());
            }
            *needs_redraw = false;
        }
        WaylandCursorCmd::Shutdown => {
            *shutdown = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_outputs() -> Vec<OutputGeometry> {
        vec![
            OutputGeometry {
                name: "DP-1".to_string(),
                x: 0,
                y: 0,
                logical_w: 2560,
                logical_h: 1440,
                int_scale: 1,
                focused: true,
            },
            OutputGeometry {
                name: "HDMI-A-1".to_string(),
                x: 2560,
                y: 0,
                logical_w: 1920,
                logical_h: 1080,
                int_scale: 1,
                focused: false,
            },
        ]
    }

    #[test]
    fn surface_placement_centers_interior_and_clamps_edges() {
        let out = &sample_outputs()[0];

        // Interior point: margin places pivot right at center (80, 80)
        let (ml, mt, px, py) = compute_surface_placement(out, 1280.0, 720.0, 160);
        assert_eq!((ml, mt), (1200, 640));
        assert!((px - 80.0).abs() < 1e-4);
        assert!((py - 80.0).abs() < 1e-4);

        // Top-left corner: non-negative margin (0, 0), pivot shifts to (10, 15)
        let (ml, mt, px, py) = compute_surface_placement(out, 10.0, 15.0, 160);
        assert_eq!((ml, mt), (0, 0));
        assert!((px - 10.0).abs() < 1e-4);
        assert!((py - 15.0).abs() < 1e-4);

        // Bottom-right corner: margin clamped to (2400, 1280), pivot shifts to (155, 150)
        let (ml, mt, px, py) = compute_surface_placement(out, 2555.0, 1430.0, 160);
        assert_eq!((ml, mt), (2400, 1280));
        assert!((px - 155.0).abs() < 1e-4);
        assert!((py - 150.0).abs() < 1e-4);
    }

    #[test]
    fn surface_placement_translates_secondary_monitor_origin() {
        let secondary = &sample_outputs()[1];
        assert!(secondary.contains(3000, 500));
        assert!(!secondary.contains(1000, 500));

        // Global (3000, 500) on monitor at x=2560 -> local (440, 500) -> margin (360, 420)
        let (ml, mt, px, py) = compute_surface_placement(secondary, 3000.0, 500.0, 160);
        assert_eq!((ml, mt), (360, 420));
        assert!((px - 80.0).abs() < 1e-4);
        assert!((py - 80.0).abs() < 1e-4);
    }

    #[test]
    fn hypr_monitor_json_parses_layout_and_transform() {
        let json = r#"[
            {"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0,"focused":true},
            {"name":"DP-2","x":2560,"y":0,"width":3840,"height":2160,"scale":2.0,"transform":1,"focused":false}
        ]"#;
        let monitors: Vec<HyprMonitor> = serde_json::from_str(json).unwrap();
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].name, "DP-1");
        assert!(monitors[0].focused);
        assert_eq!(monitors[1].scale, 2.0);
        assert_eq!(monitors[1].transform, 1);
    }

    #[test]
    fn output_geometry_nearest_distance_selects_closest_monitor() {
        let outputs = sample_outputs();
        assert!(outputs[0].distance_sq(2500, 700) < outputs[1].distance_sq(2500, 700));
        assert!(outputs[1].distance_sq(2600, 700) < outputs[0].distance_sq(2600, 700));
        // Point below secondary monitor still closer to secondary than primary
        assert!(outputs[1].distance_sq(3000, 1200) < outputs[0].distance_sq(3000, 1200));
    }
}
