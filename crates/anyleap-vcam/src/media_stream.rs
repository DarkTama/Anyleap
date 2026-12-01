//! `IMFMediaStream2` frame-delivery worker reading `frames.shm` and updating `telemetry.shm`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use anyleap_vcam_ipc::win_ipc::{SharedFrameReader, TelemetryWriter};
use anyleap_vcam_ipc::{
    nv12_frame_size, render_placeholder_nv12, render_test_card_nv12, SharedFrameState, DEFAULT_FPS,
    DEFAULT_HEIGHT, DEFAULT_WIDTH,
};
use windows::core::{implement, IUnknown, Interface, Result, GUID, HRESULT};
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaEvent, IMFMediaEventGenerator, IMFMediaEventGenerator_Impl, IMFMediaEventQueue,
    IMFMediaSource, IMFMediaStream, IMFMediaStream2, IMFMediaStream2_Impl, IMFMediaStream_Impl,
    IMFStreamDescriptor, MEMediaSample, MEStreamStarted, MEStreamStopped, MFCreateEventQueue,
    MFCreateMemoryBuffer, MFCreateSample, MFGetSystemTime, MFSampleExtension_Token,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MF_E_INVALIDREQUEST, MF_E_SHUTDOWN, MF_STREAM_STATE,
    MF_STREAM_STATE_RUNNING, MF_STREAM_STATE_STOPPED,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use crate::com::{SendCom, OBJECT_COUNT};

struct StreamShared {
    queue: Mutex<VecDeque<Option<SendCom<IUnknown>>>>,
    cv: Condvar,
    running: AtomicBool,
    shutdown: AtomicBool,
    state: Mutex<MF_STREAM_STATE>,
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
            let mut staging = vec![0u8; nv12_frame_size(DEFAULT_WIDTH, DEFAULT_HEIGHT)];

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

                if shm_reader.is_none() {
                    if let Ok(r) = SharedFrameReader::open() {
                        shm_reader = Some(r);
                    }
                }

                let wait_ms = 1000 / DEFAULT_FPS;
                if let Some(ref r) = shm_reader {
                    r.wait_frame_event(wait_ms);
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(wait_ms as u64));
                }

                if shared.shutdown.load(Ordering::Acquire)
                    || !shared.running.load(Ordering::Acquire)
                {
                    continue;
                }

                let mut used_ipc = false;
                let mut frame_w = DEFAULT_WIDTH;
                let mut frame_h = DEFAULT_HEIGHT;

                if let Some(ref mut r) = shm_reader {
                    if let Ok(snap) = r.read_latest(&mut staging) {
                        if snap.state != SharedFrameState::Stopped {
                            used_ipc = true;
                            frame_w = snap.width;
                            frame_h = snap.height;
                        }
                    }
                }

                if !used_ipc {
                    fallback_idx = fallback_idx.wrapping_add(1);
                    let needed = nv12_frame_size(DEFAULT_WIDTH, DEFAULT_HEIGHT);
                    staging.resize(needed, 0);
                    if shm_reader.is_some() {
                        render_placeholder_nv12(
                            &mut staging,
                            DEFAULT_WIDTH,
                            DEFAULT_HEIGHT,
                            fallback_idx,
                        );
                    } else {
                        render_test_card_nv12(
                            &mut staging,
                            DEFAULT_WIDTH,
                            DEFAULT_HEIGHT,
                            fallback_idx,
                        );
                    }
                    frame_w = DEFAULT_WIDTH;
                    frame_h = DEFAULT_HEIGHT;
                }

                let byte_len = nv12_frame_size(frame_w, frame_h).min(staging.len());
                unsafe {
                    if let (Ok(sample), Ok(buf)) =
                        (MFCreateSample(), MFCreateMemoryBuffer(byte_len as u32))
                    {
                        let mut ptr = std::ptr::null_mut();
                        if buf.Lock(&mut ptr, None, None).is_ok() {
                            std::ptr::copy_nonoverlapping(staging.as_ptr(), ptr, byte_len);
                            let _ = buf.Unlock();
                            let _ = buf.SetCurrentLength(byte_len as u32);
                            let _ = sample.AddBuffer(&buf);
                            let pts = MFGetSystemTime();
                            let _ = sample.SetSampleTime(pts);
                            let _ = sample.SetSampleDuration(10_000_000 / DEFAULT_FPS as i64);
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

    pub fn start_stream(&self, _selected_before: bool) -> Result<()> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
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
            self.start_stream(true)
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
