//! NV12 frame sizing and branded test-card / disconnect-placeholder generators.

/// Returns the exact byte size of an `NV12` frame (`width * height * 3 / 2`).
pub const fn nv12_frame_size(width: u32, height: u32) -> usize {
    (width as usize) * (height as usize) * 3 / 2
}

#[inline]
fn fill_nv12_rect(dst: &mut [u8], width: usize, height: usize, rect: [usize; 4], yuv: [u8; 3]) {
    let x0 = rect[0].min(width);
    let y0 = rect[1].min(height);
    let x1 = rect[2].min(width);
    let y1 = rect[3].min(height);
    let [y_val, u_val, v_val] = yuv;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let y_plane_len = width * height;
    for row in y0..y1 {
        let start = row * width + x0;
        let end = row * width + x1;
        dst[start..end].fill(y_val);
    }

    let uv_x0 = x0 & !1;
    let uv_x1 = (x1 + 1) & !1;
    let uv_y0 = y0 / 2;
    let uv_y1 = y1.div_ceil(2);
    for uv_row in uv_y0..uv_y1 {
        let row_base = y_plane_len + uv_row * width;
        let mut col = uv_x0;
        while col < uv_x1.min(width) {
            dst[row_base + col] = u_val;
            dst[row_base + col + 1] = v_val;
            col += 2;
        }
    }
}

/// Renders a branded Ink & Gold `NV12` test card with a moving indicator bar.
pub fn render_test_card_nv12(dst: &mut [u8], width: u32, height: u32, frame_index: u64) {
    let w = width as usize;
    let h = height as usize;
    let required = nv12_frame_size(width, height);
    if dst.len() < required || w < 2 || h < 2 {
        return;
    }

    // Ink-950 background: deep slate-navy (Y=20, U=134, V=126).
    let y_len = w * h;
    dst[..y_len].fill(20);
    let mut i = y_len;
    while i + 1 < required {
        dst[i] = 134;
        dst[i + 1] = 126;
        i += 2;
    }

    // Top color bar strip (8 SMPTE-inspired / Ink & Gold bars).
    const BARS: [[u8; 3]; 8] = [
        [215, 114, 146], // Gold-400
        [235, 128, 128], // White
        [170, 166, 16],  // Cyan
        [145, 54, 34],   // Green
        [106, 202, 222], // Magenta
        [81, 90, 240],   // Red
        [41, 240, 110],  // Blue
        [36, 132, 128],  // Ink-800
    ];

    let bar_top = h / 10;
    let bar_bottom = (h * 45) / 100;
    let bar_w = w / BARS.len();
    for (idx, &yuv) in BARS.iter().enumerate() {
        let x0 = idx * bar_w;
        let x1 = if idx + 1 == BARS.len() {
            w
        } else {
            (idx + 1) * bar_w
        };
        fill_nv12_rect(dst, w, h, [x0, bar_top, x1, bar_bottom], yuv);
    }

    // Center badge frame (Ink-900 + Gold accent border).
    let card_x0 = w / 4;
    let card_x1 = (w * 3) / 4;
    let card_y0 = (h * 52) / 100;
    let card_y1 = (h * 74) / 100;
    fill_nv12_rect(
        dst,
        w,
        h,
        [card_x0, card_y0, card_x1, card_y1],
        [34, 132, 128],
    );
    fill_nv12_rect(
        dst,
        w,
        h,
        [card_x0, card_y0, card_x1, card_y0 + 6],
        [205, 106, 148],
    );

    // Moving gold indicator bar at the bottom so consumers see live motion.
    let strip_y0 = (h * 82) / 100;
    let strip_y1 = (h * 88) / 100;
    let runner_w = (w / 10).max(24);
    let travel = w.saturating_sub(runner_w);
    let x0 = if travel == 0 {
        0
    } else {
        ((frame_index as usize) * 10) % travel
    };
    fill_nv12_rect(
        dst,
        w,
        h,
        [x0, strip_y0, x0 + runner_w, strip_y1],
        [215, 104, 150],
    );
}

/// Renders a branded standby / phone-disconnected `NV12` placeholder card (never black).
pub fn render_placeholder_nv12(dst: &mut [u8], width: u32, height: u32, frame_index: u64) {
    let w = width as usize;
    let h = height as usize;
    let required = nv12_frame_size(width, height);
    if dst.len() < required || w < 2 || h < 2 {
        return;
    }

    // Ink-900 base (Y=28, U=133, V=127).
    let y_len = w * h;
    dst[..y_len].fill(28);
    let mut i = y_len;
    while i + 1 < required {
        dst[i] = 133;
        dst[i + 1] = 127;
        i += 2;
    }

    // Soft Ink-800 center card with Gold pulse bar.
    let cx0 = w / 5;
    let cx1 = (w * 4) / 5;
    let cy0 = h / 3;
    let cy1 = (h * 2) / 3;
    fill_nv12_rect(dst, w, h, [cx0, cy0, cx1, cy1], [46, 132, 128]);

    let pulse_w = (w / 8).max(20);
    let span = (cx1 - cx0).saturating_sub(pulse_w);
    let px0 = cx0
        + if span == 0 {
            0
        } else {
            ((frame_index as usize) * 8) % span
        };
    fill_nv12_rect(
        dst,
        w,
        h,
        [px0, cy1 - 12, px0 + pulse_w, cy1 - 4],
        [210, 104, 148],
    );
}

/// Framing mode for `NV12` virtual camera output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitMode {
    /// Fills the entire destination frame (center-crops overflow using `pan_x`/`pan_y`).
    Fill,
    /// Fits the entire source frame inside the destination with studio-black bars.
    Fit,
}

/// Live framing parameters for `nv12_transform`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nv12TransformParams {
    pub rotation_deg: u16,
    pub mirror_h: bool,
    pub fit_mode: FitMode,
    pub zoom_x: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for Nv12TransformParams {
    fn default() -> Self {
        Self {
            rotation_deg: 0,
            mirror_h: false,
            fit_mode: FitMode::Fill,
            zoom_x: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

/// Transforms `src` (`NV12`, `src_w x src_h`) into `dst` (`NV12`, `dst_w x dst_h`) with
/// rotation (`0/90/180/270`), horizontal mirror, `Fill` (16:9 crop) or `Fit` (letterbox),
/// digital zoom (`1.0..=3.0`), and pan (`-1.0..=1.0`).
pub fn nv12_transform(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    params: Nv12TransformParams,
) {
    let src_needed = nv12_frame_size(src_w, src_h);
    let dst_needed = nv12_frame_size(dst_w, dst_h);
    if src.len() < src_needed
        || dst.len() < dst_needed
        || src_w < 2
        || src_h < 2
        || dst_w < 2
        || dst_h < 2
    {
        return;
    }

    let rot = match params.rotation_deg % 360 {
        90 => 90,
        180 => 180,
        270 => 270,
        _ => 0,
    };
    let zoom = params.zoom_x.clamp(1.0, 3.0);
    let pan_x = params.pan_x.clamp(-1.0, 1.0);
    let pan_y = params.pan_y.clamp(-1.0, 1.0);

    if src_w == dst_w && src_h == dst_h && rot == 0 && !params.mirror_h && zoom <= 1.001 {
        dst[..dst_needed].copy_from_slice(&src[..src_needed]);
        return;
    }

    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dst_y_len = dw * dh;
    let src_y_len = sw * sh;

    // Fill studio black (Y=16, U=128, V=128).
    dst[..dst_y_len].fill(16);
    dst[dst_y_len..dst_needed].fill(128);

    let (eff_w, eff_h) = if rot == 90 || rot == 270 {
        (sh as f32, sw as f32)
    } else {
        (sw as f32, sh as f32)
    };

    let (crop_w, crop_h, fit_w, fit_h, out_x0, out_y0) = match params.fit_mode {
        FitMode::Fill => {
            let dst_aspect = dw as f32 / dh as f32;
            let eff_aspect = eff_w / eff_h;
            let (base_w, base_h) = if eff_aspect > dst_aspect {
                (eff_h * dst_aspect, eff_h)
            } else {
                (eff_w, eff_w / dst_aspect)
            };
            let cw = (base_w / zoom).clamp(1.0, eff_w);
            let ch = (base_h / zoom).clamp(1.0, eff_h);
            (cw, ch, dw, dh, 0usize, 0usize)
        }
        FitMode::Fit => {
            let cw = eff_w / zoom;
            let ch = eff_h / zoom;
            let scale = (dw as f32 / cw).min(dh as f32 / ch);
            let fw = ((cw * scale).round() as usize).clamp(2, dw) & !1;
            let fh = ((ch * scale).round() as usize).clamp(2, dh) & !1;
            let ox0 = ((dw - fw) / 2) & !1;
            let oy0 = ((dh - fh) / 2) & !1;
            (cw, ch, fw, fh, ox0, oy0)
        }
    };

    let max_pan_x = (eff_w - crop_w) * 0.5;
    let max_pan_y = (eff_h - crop_h) * 0.5;
    let crop_x0 = (max_pan_x + pan_x * max_pan_x).clamp(0.0, eff_w - crop_w);
    let crop_y0 = (max_pan_y + pan_y * max_pan_y).clamp(0.0, eff_h - crop_h);

    let map_to_src = |ox_f: f32, oy_f: f32| -> (usize, usize) {
        let mut ox = (ox_f as isize).clamp(0, eff_w as isize - 1) as usize;
        let oy = (oy_f as isize).clamp(0, eff_h as isize - 1) as usize;
        if params.mirror_h {
            ox = (eff_w as usize - 1).saturating_sub(ox);
        }
        match rot {
            90 => (oy.min(sw - 1), (sh - 1).saturating_sub(ox)),
            180 => ((sw - 1).saturating_sub(ox), (sh - 1).saturating_sub(oy)),
            270 => ((sw - 1).saturating_sub(oy), ox.min(sh - 1)),
            _ => (ox.min(sw - 1), oy.min(sh - 1)),
        }
    };

    for dy in 0..fit_h {
        let oy_f = crop_y0 + ((dy as f32 + 0.5) / fit_h as f32) * crop_h;
        let dst_row = (out_y0 + dy) * dw;
        for dx in 0..fit_w {
            let ox_f = crop_x0 + ((dx as f32 + 0.5) / fit_w as f32) * crop_w;
            let (sx, sy) = map_to_src(ox_f, oy_f);
            dst[dst_row + out_x0 + dx] = src[sy * sw + sx];
        }
    }

    for dy in (0..fit_h).step_by(2) {
        let oy_f = crop_y0 + ((dy as f32 + 1.0) / fit_h as f32) * crop_h;
        let dst_uv_row = dst_y_len + ((out_y0 + dy) / 2) * dw;
        for dx in (0..fit_w).step_by(2) {
            let ox_f = crop_x0 + ((dx as f32 + 1.0) / fit_w as f32) * crop_w;
            let (sx, sy) = map_to_src(ox_f, oy_f);
            let src_uv = src_y_len + (sy / 2) * sw + (sx & !1);
            let dst_uv = dst_uv_row + out_x0 + dx;
            dst[dst_uv] = src[src_uv];
            dst[dst_uv + 1] = src[src_uv + 1];
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Backwards-compatible `Fit` transform helper.
pub fn nv12_transform_fit(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    rotation_deg: u16,
    mirror_h: bool,
    zoom_x: f32,
) {
    nv12_transform(
        src,
        src_w,
        src_h,
        dst,
        dst_w,
        dst_h,
        Nv12TransformParams {
            rotation_deg,
            mirror_h,
            fit_mode: FitMode::Fit,
            zoom_x,
            pan_x: 0.0,
            pan_y: 0.0,
        },
    );
}
