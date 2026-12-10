use std::env;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use tiny_skia::{Color, FillRule, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
use x11rb::connection::Connection;
use x11rb::protocol::render::{self, ConnectionExt as _, PictType};
use x11rb::protocol::shape::{self, SK, SO};
use x11rb::protocol::xproto::{
    AtomEnum, ClipOrdering, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, ImageFormat, PropMode, VisualClass, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// X11 property marking the virtual cursor overlay so window enumeration skips it.
pub const VIRTUAL_CURSOR_ATOM_NAME: &str = "_SKY_LINUX_VIRTUAL_CURSOR";

const CURSOR_SIZE: u32 = 40;
const FRAME_INTERVAL: Duration = Duration::from_micros(16_667); // ~60 Hz
const MOVE_ANIM_DURATION: Duration = Duration::from_millis(120);

/// Returns `true` when `SKY_LINUX_WINDOW_CURSOR` is enabled in the environment.
pub fn is_virtual_cursor_enabled() -> bool {
    env::var("SKY_LINUX_WINDOW_CURSOR")
        .ok()
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

/// Evaluate a cubic-bezier easing curve `P0=(0,0), P1=(x1,y1), P2=(x2,y2), P3=(1,1)` at `t`.
pub fn cubic_bezier_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    // Smooth ease-out curve (similar to CSS cubic-bezier(0.22, 1.0, 0.36, 1.0))
    let inv = 1.0 - t;
    let p1 = 1.0f32;
    let p2 = 1.0f32;
    3.0 * inv * inv * t * p1 + 3.0 * inv * t * t * p2 + t * t * t
}

/// Separable box blur over a single-channel alpha mask (radius in pixels).
pub fn separable_box_blur(alpha: &mut [u8], width: usize, height: usize, radius: usize) {
    if radius == 0 || width == 0 || height == 0 {
        return;
    }
    let mut temp = vec![0u8; width * height];
    let diam = (2 * radius + 1) as u32;

    // Horizontal pass
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let mut sum = 0u32;
            for dx in -(radius as isize)..=(radius as isize) {
                let sx = (x as isize + dx).clamp(0, width as isize - 1) as usize;
                sum += u32::from(alpha[row + sx]);
            }
            temp[row + x] = (sum / diam) as u8;
        }
    }

    // Vertical pass
    for y in 0..height {
        for x in 0..width {
            let mut sum = 0u32;
            for dy in -(radius as isize)..=(radius as isize) {
                let sy = (y as isize + dy).clamp(0, height as isize - 1) as usize;
                sum += u32::from(temp[sy * width + x]);
            }
            alpha[y * width + x] = (sum / diam) as u8;
        }
    }
}

/// Render an anti-aliased cursor sprite with separable box-blurred drop shadow using `tiny-skia`.
///
/// Returns premultiplied BGRA bytes suitable for a 32-bit ARGB X11 pixmap/window.
pub fn render_cursor_bgra(size: u32, click_scale: f32) -> Result<Vec<u8>> {
    let mut pixmap =
        Pixmap::new(size, size).ok_or_else(|| anyhow!("failed to allocate cursor Pixmap"))?;

    let scale = (size as f32 / 40.0) * click_scale.clamp(0.75, 1.25);
    let mut pb = PathBuilder::new();
    pb.move_to(3.0, 2.0);
    pb.line_to(3.0, 30.0);
    pb.line_to(10.5, 23.0);
    pb.line_to(15.5, 33.5);
    pb.line_to(19.5, 31.5);
    pb.line_to(14.5, 21.0);
    pb.line_to(24.0, 20.5);
    pb.close();
    let path = pb
        .finish()
        .ok_or_else(|| anyhow!("failed to build cursor path"))?;

    let transform = Transform::from_scale(scale, scale);

    // 1. Render shadow silhouette mask and apply separable box blur
    let mut shadow_pm =
        Pixmap::new(size, size).ok_or_else(|| anyhow!("failed to allocate shadow Pixmap"))?;
    let mut shadow_paint = Paint::default();
    shadow_paint.set_color(Color::from_rgba8(0, 0, 0, 140));
    shadow_paint.anti_alias = true;
    shadow_pm.fill_path(
        &path,
        &shadow_paint,
        FillRule::Winding,
        transform.post_translate(2.0, 2.5),
        None,
    );

    let mut alpha_mask: Vec<u8> = shadow_pm.pixels().iter().map(|p| p.alpha()).collect();
    separable_box_blur(&mut alpha_mask, size as usize, size as usize, 2);

    // Paint blurred shadow into destination pixmap (premultiplied RGBA)
    let dst_data = pixmap.data_mut();
    for (i, &a) in alpha_mask.iter().enumerate() {
        dst_data[i * 4] = 0;
        dst_data[i * 4 + 1] = 0;
        dst_data[i * 4 + 2] = 0;
        dst_data[i * 4 + 3] = a;
    }

    // 2. White arrow body
    let mut fill_paint = Paint::default();
    fill_paint.set_color(Color::from_rgba8(255, 255, 255, 255));
    fill_paint.anti_alias = true;
    pixmap.fill_path(&path, &fill_paint, FillRule::Winding, transform, None);

    // 3. Crisp dark outline
    let mut stroke_paint = Paint::default();
    stroke_paint.set_color(Color::from_rgba8(20, 20, 20, 255));
    stroke_paint.anti_alias = true;
    let stroke = Stroke {
        width: 1.8,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &stroke_paint, &stroke, transform, None);

    // Convert tiny-skia premultiplied RGBA -> X11 32-bit premultiplied BGRA
    let rgba = pixmap.data();
    let mut bgra = vec![0u8; rgba.len()];
    for i in (0..rgba.len()).step_by(4) {
        bgra[i] = rgba[i + 2];
        bgra[i + 1] = rgba[i + 1];
        bgra[i + 2] = rgba[i];
        bgra[i + 3] = rgba[i + 3];
    }
    Ok(bgra)
}

enum CursorCmd {
    MoveTo(i16, i16),
    ClickPulse,
    Hide,
    Shutdown,
}

/// Animated X11 virtual cursor overlay running on a dedicated 60 Hz background thread.
pub struct VirtualCursor {
    tx: Sender<CursorCmd>,
    join: Option<JoinHandle<()>>,
}

impl VirtualCursor {
    /// Start the virtual cursor overlay if `SKY_LINUX_WINDOW_CURSOR` is enabled.
    pub fn start_if_enabled() -> Option<Self> {
        if !is_virtual_cursor_enabled() {
            return None;
        }
        Self::start().ok()
    }

    /// Explicitly start the virtual cursor overlay thread.
    pub fn start() -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("sky-virtual-cursor".to_string())
            .spawn(move || {
                let _ = run_cursor_thread(rx);
            })?;
        Ok(Self {
            tx,
            join: Some(join),
        })
    }

    pub fn move_to(&self, x: i16, y: i16) {
        let _ = self.tx.send(CursorCmd::MoveTo(x, y));
    }

    pub fn click_pulse(&self) {
        let _ = self.tx.send(CursorCmd::ClickPulse);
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

fn run_cursor_thread(rx: Receiver<CursorCmd>) -> Result<()> {
    let (conn, screen_num) = RustConnection::connect(None)?;
    let root = conn.setup().roots[screen_num].root;

    let argb_visual = find_argb32_visual(&conn, screen_num);
    let (depth, visual, colormap) = if let Some(vis) = argb_visual {
        let cmap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, cmap, root, vis)?;
        (32u8, vis, Some(cmap))
    } else {
        (
            conn.setup().roots[screen_num].root_depth,
            conn.setup().roots[screen_num].root_visual,
            None,
        )
    };

    let win = conn.generate_id()?;
    let mut aux = CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(0)
        .border_pixel(0);
    if let Some(cmap) = colormap {
        aux = aux.colormap(cmap);
    }

    conn.create_window(
        depth,
        win,
        root,
        0,
        0,
        CURSOR_SIZE as u16,
        CURSOR_SIZE as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &aux,
    )?;

    // Tag with `_SKY_LINUX_VIRTUAL_CURSOR = 1` so window enumeration ignores this overlay
    let marker_atom = conn
        .intern_atom(false, VIRTUAL_CURSOR_ATOM_NAME.as_bytes())?
        .reply()?
        .atom;
    conn.change_property32(
        PropMode::REPLACE,
        win,
        marker_atom,
        AtomEnum::CARDINAL,
        &[1u32],
    )?;

    // Empty XShape input region so all clicks pass directly through the cursor overlay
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

    // Optional XRender picture validation
    let _ = render::query_pict_formats(&conn);

    let gc = conn.generate_id()?;
    conn.create_gc(gc, win, &CreateGCAux::new())?;

    let normal_bgra = render_cursor_bgra(CURSOR_SIZE, 1.0)?;
    let pulse_bgra = render_cursor_bgra(CURSOR_SIZE, 0.86)?;

    let mut cur_x = 0.0f32;
    let mut cur_y = 0.0f32;
    let mut start_x = 0.0f32;
    let mut start_y = 0.0f32;
    let mut target_x = 0.0f32;
    let mut target_y = 0.0f32;
    let mut anim_start = Instant::now();
    let mut animating = false;
    let mut mapped = false;
    let mut pulse_until: Option<Instant> = None;

    loop {
        let timeout = if animating || pulse_until.is_some() {
            FRAME_INTERVAL
        } else {
            Duration::from_millis(250)
        };

        match rx.recv_timeout(timeout) {
            Ok(CursorCmd::MoveTo(x, y)) => {
                if !mapped {
                    cur_x = f32::from(x);
                    cur_y = f32::from(y);
                    target_x = cur_x;
                    target_y = cur_y;
                    let _ = conn.configure_window(
                        win,
                        &ConfigureWindowAux::new().x(i32::from(x)).y(i32::from(y)),
                    );
                    let _ = conn.map_window(win);
                    draw_cursor_bytes(&conn, win, gc, depth, &normal_bgra);
                    mapped = true;
                    animating = false;
                } else {
                    start_x = cur_x;
                    start_y = cur_y;
                    target_x = f32::from(x);
                    target_y = f32::from(y);
                    anim_start = Instant::now();
                    animating = true;
                }
            }
            Ok(CursorCmd::ClickPulse) => {
                if mapped {
                    pulse_until = Some(Instant::now() + Duration::from_millis(90));
                    draw_cursor_bytes(&conn, win, gc, depth, &pulse_bgra);
                }
            }
            Ok(CursorCmd::Hide) => {
                if mapped {
                    let _ = conn.unmap_window(win);
                    let _ = conn.flush();
                    mapped = false;
                }
                animating = false;
            }
            Ok(CursorCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        if animating && mapped {
            let elapsed = anim_start.elapsed().as_secs_f32() / MOVE_ANIM_DURATION.as_secs_f32();
            if elapsed >= 1.0 {
                cur_x = target_x;
                cur_y = target_y;
                animating = false;
            } else {
                let eased = cubic_bezier_ease(elapsed);
                cur_x = start_x + (target_x - start_x) * eased;
                cur_y = start_y + (target_y - start_y) * eased;
            }
            let _ = conn.configure_window(
                win,
                &ConfigureWindowAux::new()
                    .x(cur_x.round() as i32)
                    .y(cur_y.round() as i32),
            );
            let _ = conn.flush();
        }

        if let Some(until) = pulse_until
            && Instant::now() >= until
        {
            pulse_until = None;
            if mapped {
                draw_cursor_bytes(&conn, win, gc, depth, &normal_bgra);
            }
        }
    }

    let _ = conn.free_gc(gc);
    let _ = conn.destroy_window(win);
    if let Some(cmap) = colormap {
        let _ = conn.free_colormap(cmap);
    }
    let _ = conn.flush();
    Ok(())
}

fn draw_cursor_bytes(conn: &RustConnection, win: u32, gc: u32, depth: u8, bgra: &[u8]) {
    let _ = conn.put_image(
        ImageFormat::Z_PIXMAP,
        win,
        gc,
        CURSOR_SIZE as u16,
        CURSOR_SIZE as u16,
        0,
        0,
        0,
        depth,
        bgra,
    );
    let _ = conn.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_bezier_endpoints_and_monotonicity() {
        assert_eq!(cubic_bezier_ease(0.0), 0.0);
        assert_eq!(cubic_bezier_ease(1.0), 1.0);
        let mid = cubic_bezier_ease(0.5);
        assert!(mid > 0.5 && mid < 1.0);
    }

    #[test]
    fn separable_box_blur_spreads_impulse() {
        let mut buf = vec![0u8; 9 * 9];
        buf[4 * 9 + 4] = 255;
        separable_box_blur(&mut buf, 9, 9, 1);
        assert!(buf[4 * 9 + 4] > 0 && buf[4 * 9 + 4] < 255);
        assert!(buf[4 * 9 + 3] > 0);
        assert_eq!(buf[0], 0);
    }

    #[test]
    fn tiny_skia_cursor_renders_nonzero_pixels() {
        let bgra = render_cursor_bgra(CURSOR_SIZE, 1.0).unwrap();
        assert_eq!(bgra.len(), (CURSOR_SIZE * CURSOR_SIZE * 4) as usize);
        let opaque_count = bgra.chunks_exact(4).filter(|p| p[3] > 200).count();
        assert!(opaque_count > 50);
    }
}
