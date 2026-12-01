//! `IMFMediaStream2` frame-delivery worker reading `frames.shm` and updating `telemetry.shm`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use anyleap_vcam_ipc::win_ipc::{SharedFrameReader, TelemetryWriter};
use anyleap_vcam_ipc::{
    nv12_frame_size, nv12_transform, render_placeholder_nv12, render_test_card_nv12,
    Nv12TransformParams, SharedFrameState, DEFAULT_FPS, DEFAULT_HEIGHT, DEFAULT_WIDTH,
};
use windows::core::{implement, IUnknown, Interface, Result, GUID, HRESULT};
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFMediaEvent, IMFMediaEventGenerator, IMFMediaEventGenerator_Impl,
    IMFMediaEventQueue, IMFMediaSource, IMFMediaStream, IMFMediaStream2, IMFMediaStream2_Impl,
    IMFMediaStream_Impl, IMFStreamDescriptor, MEMediaSample, MEStreamStarted, MEStreamStopped,
    MFCreate2DMediaBuffer, MFCreateEventQueue, MFCreateMemoryBuffer, MFCreateSample,
    MFGetSystemTime, MFSampleExtension_CleanPoint, MFSampleExtension_Token, MFVideoFormat_NV12,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MF_E_INVALIDREQUEST, MF_E_SHUTDOWN, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_STREAM_STATE, MF_STREAM_STATE_RUNNING, MF_STREAM_STATE_STOPPED,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use crate::com::{SendCom, OBJECT_COUNT};

struct StreamShared {
    queue: Mutex<VecDeque<Option<SendCom<IUnknown>>>>,
    cv: Condvar,
    running: AtomicBool,
    shutdown: AtomicBool,
    state: Mutex<MF_STREAM_STATE>,
    negotiated: Mutex<(u32, u32, u32)>,
}

#[implement(IMFMediaStream2, IMFMediaStream, IMFMediaEventGenerator)]
pub struct AnyLeapMediaStream {
    parent: Mutex<Option<IMFMediaSource>>,
    descriptor: IMFStreamDescriptor,
    events: IMFMediaEventQueue,
    shared: Arc<StreamShared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    telemetry: Mutex<Option<TelemetryWriter>>,
    active_consumer: AtomicBool,
}

impl AnyLeapMediaStream {
    pub fn new(descriptor: IMFStreamDescriptor) -> Result<Self> {
        let events = unsafe { MFCreateEventQueue()? };
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        Ok(Self {
            parent: Mutex::new(None),
            descriptor,
            events,
            shared: Arc::new(StreamShared {
                queue: Mutex::new(VecDeque::new()),
                cv: Condvar::new(),
                running: AtomicBool::new(false),
                shutdown: AtomicBool::new(false),
                state: Mutex::new(MF_STREAM_STATE_STOPPED),
                negotiated: Mutex::new((DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS)),
            }),
            worker: Mutex::new(None),
            telemetry: Mutex::new(None),
            active_consumer: AtomicBool::new(false),
        })
    }

    pub fn set_parent(&self, source: IMFMediaSource) {
        *self.parent.lock().unwrap() = Some(source);
    }

    fn mark_consumer_active(&self, active: bool) {
        let prev = self.active_consumer.swap(active, Ordering::SeqCst);
        if prev == active {
            return;
        }
        let mut tel_guard = self.telemetry.lock().unwrap();
        if tel_guard.is_none() {
            if let Ok(writer) = TelemetryWriter::open() {
                *tel_guard = Some(writer);
            }
        }
        if let Some(ref writer) = *tel_guard {
            if active {
                writer.increment_consumer();
            } else {
                writer.decrement_consumer();
            }
        }
    }

    fn read_negotiated_format(&self, active_sd: Option<&IMFStreamDescriptor>) -> (u32, u32, u32) {
        unsafe {
            let sd = active_sd.unwrap_or(&self.descriptor);
            let Ok(handler) = sd.GetMediaTypeHandler() else {
                return (DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS);
            };
            let Ok(mt) = handler.GetCurrentMediaType() else {
                return (DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS);
            };
            let (w, h) = mt
                .GetUINT64(&MF_MT_FRAME_SIZE)
                .map(|v| (((v >> 32) as u32).max(2), ((v & 0xFFFF_FFFF) as u32).max(2)))
                .unwrap_or((DEFAULT_WIDTH, DEFAULT_HEIGHT));
            let fps = mt
                .GetUINT64(&MF_MT_FRAME_RATE)
                .map(|v| {
                    let num = (v >> 32) as u32;
                    let den = (v & 0xFFFF_FFFF) as u32;
                    (num / den.max(1)).clamp(1, 120)
                })
                .unwrap_or(DEFAULT_FPS);
            (w, h, fps)
        }
    }

    fn ensure_worker(&self) {
        let mut guard = self.worker.lock().unwrap();
        if guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let events = SendCom(self.events.clone());
        let handle = std::thread::spawn(move || {
            let events = events;
            let mut shm_reader: Option<SharedFrameReader> = None;
            let mut fallback_idx = 0u64;
            let mut last_seq = 0u64;
            let mut last_pts = 0i64;
            let mut src_buf = vec![0u8; nv12_frame_size(DEFAULT_WIDTH, DEFAULT_HEIGHT)];
            let mut out_buf = vec![0u8; nv12_frame_size(DEFAULT_WIDTH, DEFAULT_HEIGHT)];

            loop {
                let token_opt = {
                    let mut q = shared.queue.lock().unwrap();
                    while q.is_empty() && !shared.shutdown.load(Ordering::Acquire) {
                        q = shared.cv.wait(q).unwrap();
                    }
                    if shared.shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    q.pop_front()
                };

                let Some(token) = token_opt else {
                    continue;
                };
                if !shared.running.load(Ordering::Acquire) {
                    continue;
                }

                let (target_w, target_h, target_fps) = *shared.negotiated.lock().unwrap();

                if shm_reader.is_none() {
                    if let Ok(r) = SharedFrameReader::open() {
                        shm_reader = Some(r);
                    }
                }

                let wait_ms = (1000 / target_fps.max(1)).min(33);
                let mut used_ipc = false;
                let mut src_w = target_w;
                let mut src_h = target_h;

                if let Some(ref mut r) = shm_reader {
                    let mut snap = r.read_latest(&mut src_buf).ok();
                    if snap.as_ref().is_none_or(|s| s.seq == last_seq) {
                        r.wait_frame_event(wait_ms);
                        if shared.shutdown.load(Ordering::Acquire)
                            || !shared.running.load(Ordering::Acquire)
                        {
                            continue;
                        }
                        snap = r.read_latest(&mut src_buf).ok();
                    }
                    if let Some(snap) = snap {
                        if snap.state != SharedFrameState::Stopped {
                            used_ipc = true;
                            last_seq = snap.seq;
                            src_w = snap.width;
                            src_h = snap.height;
                        }
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(wait_ms as u64));
                    if shared.shutdown.load(Ordering::Acquire)
                        || !shared.running.load(Ordering::Acquire)
                    {
                        continue;
                    }
                }

                let out_len = nv12_frame_size(target_w, target_h);
                out_buf.resize(out_len, 0);

                if used_ipc {
                    if src_w == target_w && src_h == target_h && src_buf.len() >= out_len {
                        out_buf.copy_from_slice(&src_buf[..out_len]);
                    } else if src_buf.len() >= nv12_frame_size(src_w, src_h) {
                        nv12_transform(
                            &src_buf,
                            src_w,
                            src_h,
                            &mut out_buf,
                            target_w,
                            target_h,
                            Nv12TransformParams::default(),
                        );
                    }
                } else {
                    fallback_idx = fallback_idx.wrapping_add(1);
                    if shm_reader.is_some() {
                        render_placeholder_nv12(&mut out_buf, target_w, target_h, fallback_idx);
                    } else {
                        render_test_card_nv12(&mut out_buf, target_w, target_h, fallback_idx);
                    }
                }

                let byte_len = out_len.min(out_buf.len());
                unsafe {
                    if let Ok(sample) = MFCreateSample() {
                        let mut attached = false;
                        if let Ok(buf2d_raw) = MFCreate2DMediaBuffer(
                            target_w,
                            target_h,
                            MFVideoFormat_NV12.data1,
                            false,
                        ) {
                            if let Ok(buf2d) = buf2d_raw.cast::<IMF2DBuffer>() {
                                let mut scanline0 = std::ptr::null_mut();
                                let mut pitch = 0i32;
                                if buf2d.Lock2D(&mut scanline0, &mut pitch).is_ok() {
                                    let _ = buf2d.ContiguousCopyFrom(&out_buf[..byte_len]);
                                    let _ = buf2d.Unlock2D();
                                    let _ = buf2d_raw.SetCurrentLength(byte_len as u32);
                                    let _ = sample.AddBuffer(&buf2d_raw);
                                    attached = true;
                                }
                            }
                        }
                        if !attached {
                            if let Ok(buf) = MFCreateMemoryBuffer(byte_len as u32) {
                                let mut ptr = std::ptr::null_mut();
                                if buf.Lock(&mut ptr, None, None).is_ok() {
                                    std::ptr::copy_nonoverlapping(out_buf.as_ptr(), ptr, byte_len);
                                    let _ = buf.Unlock();
                                    let _ = buf.SetCurrentLength(byte_len as u32);
                                    let _ = sample.AddBuffer(&buf);
                                    attached = true;
                                }
                            }
                        }
                        if attached {
                            let pts = MFGetSystemTime().max(last_pts + 1);
                            last_pts = pts;
                            let _ = sample.SetSampleTime(pts);
                            let _ = sample.SetSampleDuration(10_000_000 / target_fps.max(1) as i64);
                            let _ = sample.SetUINT32(&MFSampleExtension_CleanPoint, 1);
                            if let Some(tok) = token {
                                let _ = sample.SetUnknown(&MFSampleExtension_Token, &tok.0);
                            }
                            if let Ok(sample_unk) = sample.cast::<IUnknown>() {
                                let _ = events.0.QueueEventParamUnk(
                                    MEMediaSample.0 as u32,
                                    &GUID::zeroed(),
                                    S_OK,
                                    &sample_unk,
                                );
                            }
                        }
                    }
                }
            }
        });
        *guard = Some(handle);
    }

    pub fn start_stream(
        &self,
        _selected_before: bool,
        active_sd: Option<&IMFStreamDescriptor>,
    ) -> Result<()> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        *self.shared.negotiated.lock().unwrap() = self.read_negotiated_format(active_sd);
        *self.shared.state.lock().unwrap() = MF_STREAM_STATE_RUNNING;
        self.shared.running.store(true, Ordering::Release);
        self.mark_consumer_active(true);
        self.ensure_worker();
        unsafe {
            self.events.QueueEventParamVar(
                MEStreamStarted.0 as u32,
                &GUID::zeroed(),
                S_OK,
                &PROPVARIANT::default(),
            )?;
        }
        Ok(())
    }

    pub fn stop_stream(&self) -> Result<()> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        self.shared.running.store(false, Ordering::Release);
        *self.shared.state.lock().unwrap() = MF_STREAM_STATE_STOPPED;
        self.shared.queue.lock().unwrap().clear();
        self.shared.cv.notify_all();
        self.mark_consumer_active(false);
        unsafe {
            self.events.QueueEventParamVar(
                MEStreamStopped.0 as u32,
                &GUID::zeroed(),
                S_OK,
                &PROPVARIANT::default(),
            )?;
        }
        Ok(())
    }

    pub fn shutdown_stream(&self) {
        self.shared.running.store(false, Ordering::Release);
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.queue.lock().unwrap().clear();
        self.shared.cv.notify_all();
        self.mark_consumer_active(false);
        if let Some(handle) = self.worker.lock().unwrap().take() {
            let _ = handle.join();
        }
        *self.parent.lock().unwrap() = None;
        unsafe {
            let _ = self.events.Shutdown();
        }
    }
}

impl Drop for AnyLeapMediaStream {
    fn drop(&mut self) {
        self.mark_consumer_active(false);
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IMFMediaEventGenerator_Impl for AnyLeapMediaStream_Impl {
    fn GetEvent(&self, dwflags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe { self.events.GetEvent(dwflags.0) }
    }

    fn BeginGetEvent(
        &self,
        pcallback: windows::core::Ref<'_, windows::Win32::Media::MediaFoundation::IMFAsyncCallback>,
        punkstate: windows::core::Ref<'_, IUnknown>,
    ) -> Result<()> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe {
            self.events
                .BeginGetEvent(pcallback.as_ref(), punkstate.as_ref())
        }
    }

    fn EndGetEvent(
        &self,
        presult: windows::core::Ref<'_, windows::Win32::Media::MediaFoundation::IMFAsyncResult>,
    ) -> Result<IMFMediaEvent> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe { self.events.EndGetEvent(presult.as_ref()) }
    }

    fn QueueEvent(
        &self,
        met: u32,
        guidextendedtype: *const GUID,
        hrstatus: HRESULT,
        pvvalue: *const PROPVARIANT,
    ) -> Result<()> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe {
            self.events
                .QueueEventParamVar(met, guidextendedtype, hrstatus, pvvalue)
        }
    }
}

impl IMFMediaStream_Impl for AnyLeapMediaStream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        self.parent
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| MF_E_SHUTDOWN.into())
    }

    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(self.descriptor.clone())
    }

    fn RequestSample(&self, ptoken: windows::core::Ref<'_, IUnknown>) -> Result<()> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        if !self.shared.running.load(Ordering::Acquire) {
            return Err(MF_E_INVALIDREQUEST.into());
        }
        let tok = ptoken.as_ref().cloned().map(SendCom);
        self.shared.queue.lock().unwrap().push_back(tok);
        self.shared.cv.notify_one();
        Ok(())
    }
}

impl IMFMediaStream2_Impl for AnyLeapMediaStream_Impl {
    fn SetStreamState(&self, value: MF_STREAM_STATE) -> Result<()> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        if value == MF_STREAM_STATE_RUNNING {
            self.start_stream(true, None)
        } else {
            self.stop_stream()
        }
    }

    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(*self.shared.state.lock().unwrap())
    }
}
