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
