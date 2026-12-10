use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{Rgb, RgbImage, Rgba, RgbaImage};
use sky_protocol::ScreenshotRef;
use x11rb::connection::Connection;
use x11rb::protocol::composite::{self, ConnectionExt as _, Redirect};
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageFormat, MapState};
use x11rb::rust_connection::RustConnection;

/// X11 property marking the virtual cursor overlay window.
pub const VIRTUAL_CURSOR_ATOM_NAME: &str = "_SKY_LINUX_VIRTUAL_CURSOR";

/// JPEG output quality matching `sky_linux_x64`.
pub const JPEG_QUALITY: u8 = 80;
/// Embedded 48×48 RGBA mouse pointer PNG extracted from `sky_linux_x64`.
pub const MOUSE_POINTER_PNG: &[u8] = include_bytes!("../assets/mouse_pointer.png");
/// Base resolution of the embedded RGBA pointer sprite before `Lanczos3` scaling.
pub const MOUSE_POINTER_BASE_PX: u32 = 48;

static MOUSE_POINTER_RGBA: OnceLock<RgbaImage> = OnceLock::new();

/// XComposite-backed offscreen window capture handle.
pub struct WindowBuffer {
    window: u32,
    redirected: bool,
}

impl WindowBuffer {
    pub fn redirect(conn: &RustConnection, window: u32) -> Result<Self> {
        let redirected = composite::redirect_window(conn, window, Redirect::AUTOMATIC)
            .and_then(|c| c.check().map_err(|_| x11rb::errors::ConnectionError::UnknownError))
            .is_ok();
        Ok(Self { window, redirected })
    }

    pub fn window(&self) -> u32 {
        self.window
    }

    pub fn is_redirected(&self) -> bool {
        self.redirected
    }

    /// Capture the window's offscreen XComposite backing pixmap into an RGB8 image.
    pub fn capture_rgb(&self, conn: &RustConnection) -> Result<RgbImage> {
        let geom = conn.get_geometry(self.window)?.reply()?;
        if geom.width == 0 || geom.height == 0 {
            bail!(
                "window {} has empty geometry {}x{}",
                self.window,
                geom.width,
                geom.height
            );
        }

        if self.redirected {
            let pixmap = conn.generate_id()?;
            if conn.composite_name_window_pixmap(self.window, pixmap).is_ok()
                && conn.flush().is_ok()
            {
                let img_res = get_drawable_rgb(conn, pixmap, 0, 0, geom.width, geom.height);
                let _ = conn.free_pixmap(pixmap);
                let _ = conn.flush();
                if let Ok(img) = img_res {
                    return Ok(img);
                }
            }
        }

        // Fallback: direct GetImage on the window drawable
        get_drawable_rgb(conn, self.window, 0, 0, geom.width, geom.height)
    }

    pub fn release(&mut self, conn: &RustConnection) {
        if self.redirected {
            let _ = composite::unredirect_window(conn, self.window, Redirect::AUTOMATIC);
            let _ = conn.flush();
            self.redirected = false;
        }
    }
}

/// Capture the full X11 root desktop or a specific window and write a quality-80 JPEG to temp dir.
pub fn capture_x11_screenshot(
    conn: &RustConnection,
    screen_num: usize,
    target_window: Option<u32>,
    mouse_size_px: u32,
    override_cursor_pos: Option<(i32, i32)>,
) -> Result<ScreenshotRef> {
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;

    let (mut rgb, origin_x, origin_y) = if let Some(wid) = target_window {
        let geom = conn.get_geometry(wid)?.reply()?;
        let trans = conn.translate_coordinates(wid, root, 0, 0)?.reply()?;
        let mut buf = WindowBuffer::redirect(conn, wid)?;
        let img = match buf.capture_rgb(conn) {
            Ok(img) => img,
            Err(_) => {
                // Fallback to cropping root window
                let rx = trans.dst_x.max(0);
                let ry = trans.dst_y.max(0);
                let max_w = (i32::from(screen.width_in_pixels) - i32::from(rx)).max(1) as u16;
                let max_h = (i32::from(screen.height_in_pixels) - i32::from(ry)).max(1) as u16;
                get_drawable_rgb(
                    conn,
                    root,
                    rx,
                    ry,
                    geom.width.min(max_w),
                    geom.height.min(max_h),
                )?
            }
        };
        buf.release(conn);
        (img, i32::from(trans.dst_x), i32::from(trans.dst_y))
    } else {
        let img = get_drawable_rgb(
            conn,
            root,
            0,
            0,
            screen.width_in_pixels,
            screen.height_in_pixels,
        )?;
        (img, 0, 0)
    };

    if target_window.is_none()
        && mouse_size_px > 0
        && !virtual_cursor_is_viewable(conn, root)
    {
        if let Some((cx, cy)) = override_cursor_pos {
            let local_x = cx - origin_x;
            let local_y = cy - origin_y;
            let sprite = render_mouse_pointer(mouse_size_px);
            composite_rgba_over_rgb(&mut rgb, &sprite, local_x, local_y);
        } else {
            stamp_native_or_fallback_cursor(conn, root, &mut rgb, mouse_size_px);
        }
    }

    write_temp_jpeg(&rgb)
}

/// Returns `true` if a viewable root-child window carries `_SKY_LINUX_VIRTUAL_CURSOR == 1`.
pub fn virtual_cursor_is_viewable(conn: &RustConnection, root: u32) -> bool {
    let Ok(atom_cookie) = conn.intern_atom(true, VIRTUAL_CURSOR_ATOM_NAME.as_bytes()) else {
        return false;
    };
    let Ok(atom_reply) = atom_cookie.reply() else {
        return false;
    };
    let atom = atom_reply.atom;
    if atom == x11rb::NONE {
        return false;
    }

    let Ok(tree_cookie) = conn.query_tree(root) else {
        return false;
    };
    let Ok(tree) = tree_cookie.reply() else {
        return false;
    };

    for child in tree.children {
        let Ok(prop_cookie) = conn.get_property(false, child, atom, AtomEnum::ANY, 0, 1) else {
            continue;
        };
        let Ok(prop) = prop_cookie.reply() else {
            continue;
        };
        if prop.format != 32 || prop.value.len() < 4 {
            continue;
        }
        let val = u32::from_ne_bytes([prop.value[0], prop.value[1], prop.value[2], prop.value[3]]);
        if val != 1 {
            continue;
        }
        if let Ok(attr_cookie) = conn.get_window_attributes(child)
            && let Ok(attrs) = attr_cookie.reply()
            && attrs.map_state == MapState::VIEWABLE
        {
            return true;
        }
    }

    false
}

/// Convert XFixes `GetCursorImage` premultiplied ARGB (`0xAARRGGBB`) pixels into straight `RgbaImage`.
pub fn decode_xfixes_argb_to_rgba(
    cursor_image: &[u32],
    width: u32,
    height: u32,
) -> Option<RgbaImage> {
    let expected = (width as usize).checked_mul(height as usize)?;
    if width == 0 || height == 0 || cursor_image.len() != expected {
        return None;
    }
    let mut img = RgbaImage::new(width, height);
    for (idx, &px) in cursor_image.iter().enumerate() {
        let a = ((px >> 24) & 0xff) as u8;
        let r_pre = ((px >> 16) & 0xff) as u8;
        let g_pre = ((px >> 8) & 0xff) as u8;
        let b_pre = (px & 0xff) as u8;
        let (r, g, b) = if a == 0 {
            (0, 0, 0)
        } else if a == 255 {
            (r_pre, g_pre, b_pre)
        } else {
            let af = u16::from(a);
            (
                ((u16::from(r_pre) * 255) / af).min(255) as u8,
                ((u16::from(g_pre) * 255) / af).min(255) as u8,
                ((u16::from(b_pre) * 255) / af).min(255) as u8,
            )
        };
        let x = (idx as u32) % width;
        let y = (idx as u32) / width;
        img.put_pixel(x, y, Rgba([r, g, b, a]));
    }
    Some(img)
}

/// Composite the real native X11 ARGB cursor image via XFixes, falling back to `QueryPointer`
/// plus the embedded `mouse_pointer.png` sprite if XFixes fails.
fn stamp_native_or_fallback_cursor(
    conn: &RustConnection,
    root: u32,
    rgb: &mut RgbImage,
    mouse_size_px: u32,
) {
    if let Ok(cookie) = conn.xfixes_get_cursor_image()
        && let Ok(reply) = cookie.reply()
        && let Some(native) = decode_xfixes_argb_to_rgba(
            &reply.cursor_image,
            u32::from(reply.width),
            u32::from(reply.height),
        )
    {
        let max_dim = u32::from(reply.width.max(reply.height));
        let (sprite, xhot, yhot) = if max_dim > 0 && max_dim != mouse_size_px {
            let scale = f64::from(mouse_size_px) / f64::from(max_dim);
            let new_w = (f64::from(reply.width) * scale).round().max(1.0) as u32;
            let new_h = (f64::from(reply.height) * scale).round().max(1.0) as u32;
            let sxhot = (f64::from(reply.xhot) * scale).round() as i32;
            let syhot = (f64::from(reply.yhot) * scale).round() as i32;
            (
                image::imageops::resize(&native, new_w, new_h, FilterType::Lanczos3),
                sxhot,
                syhot,
            )
        } else {
            (native, i32::from(reply.xhot), i32::from(reply.yhot))
        };
        let draw_x = i32::from(reply.x) - xhot;
        let draw_y = i32::from(reply.y) - yhot;
        composite_rgba_over_rgb(rgb, &sprite, draw_x, draw_y);
        return;
    }

    if let Ok(cookie) = conn.query_pointer(root)
        && let Ok(reply) = cookie.reply()
    {
        let sprite = render_mouse_pointer(mouse_size_px);
        composite_rgba_over_rgb(
            rgb,
            &sprite,
            i32::from(reply.root_x),
            i32::from(reply.root_y),
        );
    }
}

/// Query cursor position using XFixes (`get_cursor_image`), falling back to `query_pointer`.
pub fn query_cursor_position(conn: &RustConnection, root: u32) -> Option<(i32, i32)> {
    if let Ok(cookie) = conn.xfixes_get_cursor_image()
        && let Ok(reply) = cookie.reply()
    {
        return Some((
            i32::from(reply.x) - i32::from(reply.xhot),
            i32::from(reply.y) - i32::from(reply.yhot),
        ));
    }
    if let Ok(cookie) = conn.query_pointer(root)
        && let Ok(reply) = cookie.reply()
    {
        return Some((i32::from(reply.root_x), i32::from(reply.root_y)));
    }
    None
}

/// Capture an X11 drawable (root, window, or pixmap) via `GetImage` (`ZPixmap`) into `RgbImage`.
pub fn get_drawable_rgb(
    conn: &RustConnection,
    drawable: u32,
    x: i16,
    y: i16,
    width: u16,
    height: u16,
) -> Result<RgbImage> {
    if width == 0 || height == 0 {
        bail!("cannot capture empty image ({width}x{height})");
    }
    let reply = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            drawable,
            x,
            y,
            width,
            height,
            u32::MAX,
        )?
        .reply()
        .context("X11 GetImage failed")?;

    let w = u32::from(width);
    let h = u32::from(height);
    let (r_mask, g_mask, b_mask) = find_visual_masks(conn, reply.visual)
        .unwrap_or((0x00ff_0000, 0x0000_ff00, 0x0000_00ff));

    decode_zpixmap_to_rgb(&reply.data, w, h, reply.depth, r_mask, g_mask, b_mask)
}

fn find_visual_masks(conn: &RustConnection, visual_id: u32) -> Option<(u32, u32, u32)> {
    for screen in &conn.setup().roots {
        for depth in &screen.allowed_depths {
            for visual in &depth.visuals {
                if visual.visual_id == visual_id {
                    return Some((visual.red_mask, visual.green_mask, visual.blue_mask));
                }
            }
        }
    }
    None
}

/// Convert raw X11 ZPixmap bytes (24/32-bit BGRX/BGRA/RGBX or 16-bit RGB565) into `RgbImage`.
pub fn decode_zpixmap_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    depth: u8,
    r_mask: u32,
    g_mask: u32,
    b_mask: u32,
) -> Result<RgbImage> {
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow!("screenshot dimensions overflow"))?;
    let bpp = if data.len() >= pixel_count * 4 {
        4
    } else if data.len() >= pixel_count * 3 && depth == 24 {
        3
    } else if data.len() >= pixel_count * 2 && depth <= 16 {
        2
    } else {
        bail!(
            "unexpected ZPixmap buffer size {} for {}x{} (depth {})",
            data.len(),
            width,
            height,
            depth
        );
    };

    let mut out = RgbImage::new(width, height);
    let r_shift = r_mask.trailing_zeros();
    let g_shift = g_mask.trailing_zeros();
    let b_shift = b_mask.trailing_zeros();
    let r_max = (r_mask >> r_shift).max(1);
    let g_max = (g_mask >> g_shift).max(1);
    let b_max = (b_mask >> b_shift).max(1);

    let fast_bgrx = bpp == 4 && r_mask == 0x00ff_0000 && g_mask == 0x0000_ff00 && b_mask == 0x0000_00ff;

    for y in 0..height {
        for x in 0..width {
            let idx = ((y as usize) * (width as usize) + (x as usize)) * bpp;
            if fast_bgrx {
                let b = data[idx];
                let g = data[idx + 1];
                let r = data[idx + 2];
                out.put_pixel(x, y, Rgb([r, g, b]));
            } else {
                let pixel = match bpp {
                    4 => u32::from_le_bytes([data[idx], data[idx + 1], data[idx + 2], data[idx + 3]]),
                    3 => u32::from_le_bytes([data[idx], data[idx + 1], data[idx + 2], 0]),
                    2 => u32::from(u16::from_le_bytes([data[idx], data[idx + 1]])),
                    _ => unreachable!(),
                };
                let r = (((pixel & r_mask) >> r_shift) * 255 / r_max) as u8;
                let g = (((pixel & g_mask) >> g_shift) * 255 / g_max) as u8;
                let b = (((pixel & b_mask) >> b_shift) * 255 / b_max) as u8;
                out.put_pixel(x, y, Rgb([r, g, b]));
            }
        }
    }
    Ok(out)
}

/// Lazily decode the embedded 48×48 RGBA mouse pointer PNG from `sky_linux_x64`.
pub fn mouse_pointer_base() -> &'static RgbaImage {
    MOUSE_POINTER_RGBA.get_or_init(|| {
        image::load_from_memory_with_format(MOUSE_POINTER_PNG, image::ImageFormat::Png)
            .expect("embedded mouse_pointer.png must decode as a valid PNG")
            .to_rgba8()
    })
}

/// Return the embedded 48×48 RGBA mouse pointer sprite resized to `target_px` via `Lanczos3`.
pub fn render_mouse_pointer(target_px: u32) -> RgbaImage {
    let base = mouse_pointer_base();
    let size = target_px.max(1);
    if base.width() == size && base.height() == size {
        base.clone()
    } else {
        image::imageops::resize(base, size, size, FilterType::Lanczos3)
    }
}

/// Alpha-blend an `RgbaImage` sprite onto an `RgbImage` at `(offset_x, offset_y)`.
pub fn composite_rgba_over_rgb(
    base: &mut RgbImage,
    overlay: &RgbaImage,
    offset_x: i32,
    offset_y: i32,
) {
    let bw = base.width() as i32;
    let bh = base.height() as i32;

    for oy in 0..overlay.height() {
        let dy = offset_y + oy as i32;
        if dy < 0 || dy >= bh {
            continue;
        }
        for ox in 0..overlay.width() {
            let dx = offset_x + ox as i32;
            if dx < 0 || dx >= bw {
                continue;
            }
            let src = overlay.get_pixel(ox, oy).0;
            let a = u16::from(src[3]);
            if a == 0 {
                continue;
            }
            let dst = base.get_pixel(dx as u32, dy as u32).0;
            let inv_a = 255 - a;
            let r = ((u16::from(src[0]) * a + u16::from(dst[0]) * inv_a) / 255) as u8;
            let g = ((u16::from(src[1]) * a + u16::from(dst[1]) * inv_a) / 255) as u8;
            let b = ((u16::from(src[2]) * a + u16::from(dst[2]) * inv_a) / 255) as u8;
            base.put_pixel(dx as u32, dy as u32, Rgb([r, g, b]));
        }
    }
}

/// Encode `img` as JPEG (quality 80) into `{temp_dir}/{pid}_{nanos}.jpg`.
pub fn write_temp_jpeg(img: &RgbImage) -> Result<ScreenshotRef> {
    let path = temp_screenshot_path();
    let file = File::create(&path)
        .with_context(|| format!("failed to create screenshot file {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut encoder = JpegEncoder::new_with_quality(&mut writer, JPEG_QUALITY);
    encoder
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .context("JPEG encoding failed")?;
    Ok(ScreenshotRef {
        filepath: path.to_string_lossy().into_owned(),
    })
}

pub fn temp_screenshot_path() -> PathBuf {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("{pid}_{nanos}.jpg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_bgrx_zpixmap_to_rgb() {
        // 2x1 pixels: BGRX = [10, 20, 30, 255], [40, 50, 60, 255]
        let raw = vec![10, 20, 30, 255, 40, 50, 60, 255];
        let img = decode_zpixmap_to_rgb(&raw, 2, 1, 24, 0x00ff_0000, 0x0000_ff00, 0x0000_00ff)
            .unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [30, 20, 10]);
        assert_eq!(img.get_pixel(1, 0).0, [60, 50, 40]);
    }

    #[test]
    fn embedded_mouse_pointer_decodes_resizes_and_composites_cleanly() {
        assert_eq!(MOUSE_POINTER_PNG.len(), 503);

        let base = mouse_pointer_base();
        assert_eq!(
            base.dimensions(),
            (MOUSE_POINTER_BASE_PX, MOUSE_POINTER_BASE_PX)
        );
        assert!(base.pixels().any(|p| p.0[3] > 0));
        assert!(base.pixels().any(|p| p.0[3] > 200));

        let same_size = render_mouse_pointer(MOUSE_POINTER_BASE_PX);
        assert_eq!(
            same_size.dimensions(),
            (MOUSE_POINTER_BASE_PX, MOUSE_POINTER_BASE_PX)
        );
        assert_eq!(same_size.as_raw(), base.as_raw());

        let cursor = render_mouse_pointer(24);
        assert_eq!(cursor.dimensions(), (24, 24));
        assert!(cursor.pixels().any(|p| p.0[3] > 0));

        let mut canvas = RgbImage::from_pixel(64, 64, Rgb([100, 100, 100]));
        let before = canvas.clone();
        composite_rgba_over_rgb(&mut canvas, &cursor, 10, 10);
        assert_ne!(canvas.as_raw(), before.as_raw());

        let shot = write_temp_jpeg(&canvas).unwrap();
        assert!(shot.filepath.ends_with(".jpg"));
        let bytes = std::fs::read(&shot.filepath).unwrap();
        assert!(bytes.starts_with(&[0xff, 0xd8, 0xff]));
        let _ = std::fs::remove_file(&shot.filepath);
    }

    #[test]
    fn decode_xfixes_argb_unpremultiplies_correctly() {
        // 2x1: opaque red (0xffff0000), half-alpha white (0x80808080 -> ~255,255,255,128)
        let pixels = vec![0xffff_0000, 0x8080_8080];
        let img = decode_xfixes_argb_to_rgba(&pixels, 2, 1).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 255, 255, 128]);
        assert!(decode_xfixes_argb_to_rgba(&pixels, 3, 1).is_none());
        assert!(decode_xfixes_argb_to_rgba(&[], 0, 0).is_none());
    }
}
