//! The preview of Camera Studio (SPEC-42, after the first test): the pipeline offers its
//! pictures, a thread of its own scales down the newest one and passes it to the open panel.
//! The pipeline never waits for it.

use anyleap_vcam_ipc::nv12_frame_size;
use image::codecs::jpeg::JpegEncoder;
use image::ColorType;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{State, Window};

/// One picture of the virtual camera: width, height, NV12.
pub type Picture = Arc<(u32, u32, Vec<u8>)>;

const WIDTH: u32 = 640;
/// Thirty a second, with room for a source that does not tick evenly.
const EVERY: Duration = Duration::from_micros(33_333);
const EARLY: Duration = Duration::from_millis(8);
/// Nothing is sent while this many pictures are not reported as drawn.
const UNREPORTED: u64 = 2;

/// Which pictures of the stream are taken for the preview.
#[derive(Default)]
pub struct Pace {
    due: Option<Instant>,
}

impl Pace {
    pub fn take(&mut self, now: Instant) -> bool {
        let due = *self.due.get_or_insert(now);
        if now + EARLY < due {
            return false;
        }
        // From the schedule, not from now, so that the rate holds; after a pause, from now.
        self.due = Some((due + EVERY).max(now));
        true
    }
}

/// Where the pictures go. `send` says false once nobody can receive any more.
#[derive(Clone)]
struct Watcher {
    id: u64,
    send: Arc<dyn Fn(Vec<u8>) -> bool + Send + Sync>,
    visible: Arc<dyn Fn() -> bool + Send + Sync>,
}

#[derive(Default)]
struct Inner {
    /// Waits to be sent.
    newest: Option<Picture>,
    /// The last one offered, for a watcher that comes while nothing new does.
    last: Option<Picture>,
    watcher: Option<Watcher>,
    last_id: u64,
    sent: u64,
    drawn: u64,
}

#[derive(Default)]
struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
}

pub struct Preview(Arc<Shared>);

impl Default for Preview {
    fn default() -> Self {
        let shared = Arc::<Shared>::default();
        let own = Arc::clone(&shared);
        std::thread::spawn(move || encode_loop(&own));
        Self(shared)
    }
}

impl Preview {
    /// Takes the place of an earlier watcher; returns the id to stop with.
    pub fn watch(
        &self,
        send: impl Fn(Vec<u8>) -> bool + Send + Sync + 'static,
        visible: impl Fn() -> bool + Send + Sync + 'static,
    ) -> u64 {
        let mut inner = self.0.inner.lock().unwrap();
        inner.last_id += 1;
        let id = inner.last_id;
        inner.watcher = Some(Watcher {
            id,
            send: Arc::new(send),
            visible: Arc::new(visible),
        });
        (inner.sent, inner.drawn) = (0, 0);
        inner.newest = inner.last.clone();
        self.0.changed.notify_one();
        id
    }

    pub fn unwatch(&self, id: u64) {
        self.0.unwatch(id);
    }

    /// How many pictures the panel has drawn since it began to watch.
    pub fn drawn(&self, count: u64) {
        let mut inner = self.0.inner.lock().unwrap();
        // A late report of an earlier watcher cannot count more than was sent.
        inner.drawn = inner.drawn.max(count.min(inner.sent));
        self.0.changed.notify_one();
    }

    /// The session is over: the next panel does not open on its last picture.
    pub fn forget(&self) {
        let mut inner = self.0.inner.lock().unwrap();
        (inner.last, inner.newest) = (None, None);
    }

    /// Newest wins. Never waits for the encoder.
    pub fn offer(&self, picture: Picture) {
        let mut inner = self.0.inner.lock().unwrap();
        if inner.watcher.is_some() {
            inner.newest = Some(picture.clone());
            self.0.changed.notify_one();
        }
        inner.last = Some(picture);
    }
}

impl Shared {
    fn unwatch(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap();
        if inner.watcher.as_ref().is_some_and(|w| w.id == id) {
            inner.watcher = None;
            inner.newest = None;
        }
    }
}

/// Scales down and sends with no lock held, so that neither holds up the pipeline.
fn encode_loop(shared: &Shared) {
    loop {
        let (picture, watcher) = {
            let inner = shared.inner.lock().unwrap();
            let mut inner = shared
                .changed
                .wait_while(inner, |i| {
                    i.newest.is_none() || i.watcher.is_none() || i.sent - i.drawn >= UNREPORTED
                })
                .unwrap();
            let both = inner.newest.take().zip(inner.watcher.clone());
            both.expect("waited for both")
        };
        if !(watcher.visible)() {
            continue;
        }
        let (width, height, ref nv12) = *picture;
        let Some(bytes) = preview_picture(width, height, nv12) else {
            continue;
        };
        {
            let mut inner = shared.inner.lock().unwrap();
            if inner.watcher.as_ref().is_none_or(|w| w.id != watcher.id) {
                continue;
            }
            // Counted before it goes, so that its report cannot come first.
            inner.sent += 1;
        }
        if !(watcher.send)(bytes) {
            shared.unwatch(watcher.id);
        }
    }
}

/// What the panel is sent: width and height (`u32`, little endian), then NV12 with even sides,
/// every `step`th pixel of the picture. No conversion and no encoding: the panel draws it.
pub fn preview_picture(width: u32, height: u32, nv12: &[u8]) -> Option<Vec<u8>> {
    if nv12.len() < nv12_frame_size(width, height) {
        return None;
    }
    let step = (width / WIDTH).max(1) as usize;
    let (w, h) = (width as usize, height as usize);
    let (pw, ph) = ((w / step) & !1, (h / step) & !1);
    if pw == 0 || ph == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(8 + nv12_frame_size(pw as u32, ph as u32));
    out.extend((pw as u32).to_le_bytes());
    out.extend((ph as u32).to_le_bytes());
    for py in 0..ph {
        let row = &nv12[py * step * w..][..w];
        out.extend(row.iter().step_by(step).take(pw));
    }
    let chroma = &nv12[w * h..];
    for cy in 0..ph / 2 {
        let row = &chroma[cy * step * w..][..w];
        out.extend(
            row.as_chunks::<2>()
                .0
                .iter()
                .step_by(step)
                .take(pw / 2)
                .flatten(),
        );
    }
    Some(out)
}

pub fn encode_nv12_jpeg_bytes(
    nv12: &[u8],
    width: u32,
    height: u32,
    step: usize,
    quality: u8,
) -> Option<Vec<u8>> {
    let rgb = nv12_to_rgb(nv12, width, height, step)?;
    jpeg(&rgb.0, rgb.1, rgb.2, quality)
}

/// Every `step`th pixel of the picture as RGB, with its size.
fn nv12_to_rgb(nv12: &[u8], width: u32, height: u32, step: usize) -> Option<(Vec<u8>, u32, u32)> {
    if nv12.len() < nv12_frame_size(width, height) || width < 4 || height < 4 {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let step = step.max(1);
    let pw = (w / step).max(2);
    let ph = (h / step).max(2);
    let y_len = w * h;
    let mut rgb = Vec::with_capacity(pw * ph * 3);

    for py in 0..ph {
        let sy = (py * step).min(h - 1);
        let y_row = sy * w;
        let uv_row = y_len + (sy / 2) * w;
        for px in 0..pw {
            let sx = (px * step).min(w - 1);
            let y = nv12[y_row + sx] as i32 - 16;
            let uv_idx = uv_row + (sx & !1);
            let u = nv12[uv_idx] as i32 - 128;
            let v = nv12[uv_idx + 1] as i32 - 128;

            let c = 298 * y;
            rgb.push(((c + 409 * v + 128) >> 8).clamp(0, 255) as u8);
            rgb.push(((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8);
            rgb.push(((c + 516 * u + 128) >> 8).clamp(0, 255) as u8);
        }
    }
    Some((rgb, pw as u32, ph as u32))
}

fn jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode(rgb, width, height, ColorType::Rgb8.into())
        .ok()?;
    Some(out)
}

#[tauri::command]
pub fn vcam_preview_watch(
    preview: State<'_, Preview>,
    window: Window,
    channel: Channel<InvokeResponseBody>,
) -> u64 {
    preview.watch(
        move |bytes| channel.send(InvokeResponseBody::Raw(bytes)).is_ok(),
        move || window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(true),
    )
}

#[tauri::command]
pub fn vcam_preview_unwatch(preview: State<'_, Preview>, id: u64) {
    preview.unwatch(id);
}

#[tauri::command]
pub fn vcam_preview_drawn(preview: State<'_, Preview>, count: u64) {
    preview.drawn(count);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    fn picture(width: u32, height: u32, luma: u8) -> Picture {
        let mut nv12 = vec![128; nv12_frame_size(width, height)];
        nv12[..(width * height) as usize].fill(luma);
        Arc::new((width, height, nv12))
    }

    /// The size the header of a preview picture names, and its NV12 bytes.
    fn open(sent: &[u8]) -> (u32, u32, &[u8]) {
        let side = |at: usize| u32::from_le_bytes(sent[at..at + 4].try_into().unwrap());
        (side(0), side(4), &sent[8..])
    }

    const WAIT: Duration = Duration::from_secs(5);
    const NONE: Duration = Duration::from_millis(300);

    fn watched(preview: &Preview) -> (u64, mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = mpsc::channel();
        let id = preview.watch(move |jpeg| tx.send(jpeg).is_ok(), || true);
        (id, rx)
    }

    #[test]
    fn thirty_a_second_are_taken_of_any_source() {
        for (source_fps, jitter_ms) in [(30, 4), (60, 0), (15, 0)] {
            let mut pace = Pace::default();
            let start = Instant::now();
            let taken = (0..source_fps * 2)
                .filter(|&i| {
                    let jitter = Duration::from_millis(if i % 2 == 0 { jitter_ms } else { 0 });
                    pace.take(start + Duration::from_secs(1) * i / source_fps + jitter)
                })
                .count();
            let expected = source_fps.min(30) as usize * 2;
            assert!(
                taken.abs_diff(expected) <= 2,
                "{source_fps} fps gave {taken}, not {expected}"
            );
        }
    }

    #[test]
    fn a_preview_picture_is_about_640_wide_with_even_sides() {
        for (width, height, out) in [
            (1920, 1080, (640, 360)),
            (1280, 720, (640, 360)),
            (640, 480, (640, 480)),
            (1434, 1080, (716, 540)),
        ] {
            let p = picture(width, height, 90);
            let sent = preview_picture(width, height, &p.2).unwrap();
            let (w, h, nv12) = open(&sent);
            assert_eq!((w, h), out);
            assert_eq!(nv12.len(), nv12_frame_size(w, h));
        }
    }

    /// Every pixel and every chroma pair comes from the same place of the source.
    #[test]
    fn the_downscale_neither_shifts_nor_swaps() {
        let (width, height) = (1280u32, 720u32);
        let mut nv12 = vec![0; nv12_frame_size(width, height)];
        let (luma, chroma) = nv12.split_at_mut((width * height) as usize);
        for (i, y) in luma.iter_mut().enumerate() {
            let (x, row) = (i as u32 % width, i as u32 / width);
            *y = (x / 8 + row / 8 * 3) as u8;
        }
        for (i, pair) in chroma.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let (cx, cy) = (i as u32 % (width / 2), i as u32 / (width / 2));
            pair.copy_from_slice(&[(cx / 4) as u8, (cy / 4) as u8]);
        }
        let sent = preview_picture(width, height, &nv12).unwrap();
        let (w, h, out) = open(&sent);
        let (out_luma, out_chroma) = out.split_at((w * h) as usize);
        for (x, row) in [(0, 0), (1, 0), (319, 100), (639, 359)] {
            assert_eq!(
                out_luma[(row * w + x) as usize],
                (x * 2 / 8 + row * 2 / 8 * 3) as u8
            );
        }
        for (cx, cy) in [(0, 0), (1, 1), (200, 90), (319, 179)] {
            let at = (cy * w + cx * 2) as usize;
            assert_eq!(
                out_chroma[at..at + 2],
                [(cx * 2 / 4) as u8, (cy * 2 / 4) as u8]
            );
        }
    }

    #[test]
    fn nothing_is_sent_while_two_are_unreported_and_the_newest_goes_next() {
        let preview = Preview::default();
        let (_, pictures) = watched(&preview);
        preview.offer(picture(640, 480, 16));
        pictures.recv_timeout(WAIT).unwrap();
        preview.offer(picture(640, 480, 16));
        pictures.recv_timeout(WAIT).unwrap();
        preview.offer(picture(640, 480, 16));
        preview.offer(picture(640, 480, 235));
        assert!(pictures.recv_timeout(NONE).is_err());
        preview.drawn(1);
        let jpeg = pictures.recv_timeout(WAIT).unwrap();
        assert!(open(&jpeg).2[10] > 200, "the older picture came");
        assert!(pictures.recv_timeout(NONE).is_err());
    }

    #[test]
    fn a_new_watcher_starts_from_zero_and_an_old_stop_changes_nothing() {
        let preview = Preview::default();
        let (first, old) = watched(&preview);
        for _ in 0..2 {
            preview.offer(picture(640, 480, 50));
            old.recv_timeout(WAIT).unwrap();
        }
        let (second, new) = watched(&preview);
        preview.unwatch(first);
        preview.offer(picture(640, 480, 50));
        new.recv_timeout(WAIT).unwrap();
        preview.unwatch(second);
        preview.offer(picture(640, 480, 50));
        assert!(new.recv_timeout(NONE).is_err());
    }

    /// A paused camera offers nothing new: a panel that opens then still shows the picture.
    #[test]
    fn a_new_watcher_gets_the_last_picture_until_the_session_ends() {
        let preview = Preview::default();
        preview.offer(picture(640, 480, 50));
        let (_, pictures) = watched(&preview);
        pictures.recv_timeout(WAIT).unwrap();
        preview.forget();
        let (_, pictures) = watched(&preview);
        assert!(pictures.recv_timeout(NONE).is_err());
    }

    #[test]
    fn a_hidden_window_is_sent_nothing() {
        let preview = Preview::default();
        let shown = Arc::new(AtomicBool::new(false));
        let (tx, pictures) = mpsc::channel();
        let visible = Arc::clone(&shown);
        preview.watch(
            move |jpeg| tx.send(jpeg).is_ok(),
            move || visible.load(Ordering::SeqCst),
        );
        preview.offer(picture(640, 480, 50));
        assert!(pictures.recv_timeout(NONE).is_err());
        shown.store(true, Ordering::SeqCst);
        preview.offer(picture(640, 480, 50));
        pictures.recv_timeout(WAIT).unwrap();
    }

    #[test]
    fn the_pipeline_is_not_held_up_by_a_slow_window() {
        let preview = Preview::default();
        let (entered, inside) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        preview.watch(
            move |_| {
                entered.send(()).unwrap();
                released.lock().unwrap().recv_timeout(WAIT).is_ok()
            },
            || true,
        );
        preview.offer(picture(640, 480, 50));
        inside.recv_timeout(WAIT).unwrap();
        let started = Instant::now();
        preview.offer(picture(640, 480, 50));
        assert!(started.elapsed() < Duration::from_millis(100));
        release.send(()).unwrap();
    }
}
