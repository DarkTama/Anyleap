//! `IMFMediaSourceEx`, `IMFGetService`, and `IKsControl` implementation.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use anyleap_vcam_ipc::{nv12_frame_size, DEFAULT_FPS, DEFAULT_HEIGHT, DEFAULT_WIDTH};
use windows::core::{
    implement, ComObject, ComObjectInterface, IUnknown, Interface, Result, BOOL, GUID, HRESULT,
};
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::KernelStreaming::{
    IKsControl, IKsControl_Impl, KSIDENTIFIER, PINNAME_VIDEO_CAPTURE,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFGetService, IMFGetService_Impl, IMFMediaEvent, IMFMediaEventGenerator,
    IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaSource, IMFMediaSourceEx,
    IMFMediaSourceEx_Impl, IMFMediaSource_Impl, IMFMediaStream, IMFMediaType,
    IMFPresentationDescriptor, MENewStream, MESourceStarted, MESourceStopped, MEUpdatedStream,
    MFCreateAttributes, MFCreateEventQueue, MFCreateMediaType, MFCreatePresentationDescriptor,
    MFCreateStreamDescriptor, MFMediaType_Video, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MFMEDIASOURCE_IS_LIVE,
    MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, MF_DEVICESTREAM_FRAMESERVER_SHARED,
    MF_DEVICESTREAM_STREAM_CATEGORY, MF_DEVICESTREAM_STREAM_ID, MF_E_SHUTDOWN,
    MF_E_UNSUPPORTED_SERVICE, MF_E_UNSUPPORTED_STATE_TRANSITION, MF_MT_ALL_SAMPLES_INDEPENDENT,
    MF_MT_DEFAULT_STRIDE, MF_MT_FIXED_SIZE_SAMPLES, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SAMPLE_SIZE,
    MF_MT_SUBTYPE,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use crate::com::OBJECT_COUNT;
use crate::media_stream::AnyLeapMediaStream;

const ERROR_SET_NOT_FOUND_WIN32: u32 = 1170;

const SUPPORTED_MODES: [(u32, u32, u32); 4] = [
    (DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS),
    (1920, 1080, 30),
    (1280, 720, 60),
    (640, 480, 30),
];

fn pack_u64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

fn create_nv12_media_type(width: u32, height: u32, fps: u32) -> Result<IMFMediaType> {
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        mt.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        mt.SetUINT32(&MF_MT_DEFAULT_STRIDE, width)?;
        mt.SetUINT32(&MF_MT_SAMPLE_SIZE, nv12_frame_size(width, height) as u32)?;
        Ok(mt)
    }
}

#[implement(
    IMFMediaSourceEx,
    IMFMediaSource,
    IMFMediaEventGenerator,
    IMFGetService,
    IKsControl
)]
pub struct AnyLeapMediaSource {
    events: IMFMediaEventQueue,
    presentation_desc: IMFPresentationDescriptor,
    stream_attrs: IMFAttributes,
    source_attrs: IMFAttributes,
    stream: ComObject<AnyLeapMediaStream>,
    started_once: AtomicBool,
    shutdown: AtomicBool,
}

impl AnyLeapMediaSource {
    pub fn create(activate_attrs: Option<&IMFAttributes>) -> Result<ComObject<Self>> {
        unsafe {
            let events = MFCreateEventQueue()?;
            let mut media_types = Vec::with_capacity(SUPPORTED_MODES.len());
            for &(w, h, fps) in &SUPPORTED_MODES {
                media_types.push(Some(create_nv12_media_type(w, h, fps)?));
            }
            let default_mt = media_types[0].clone().unwrap();

            let sd = MFCreateStreamDescriptor(0, &media_types)?;
            let handler = sd.GetMediaTypeHandler()?;
            handler.SetCurrentMediaType(&default_mt)?;

            sd.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
            sd.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
            sd.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
            sd.SetUINT32(&MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, 1)?;

            let mut stream_attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut stream_attrs, 4)?;
            let stream_attrs = stream_attrs.unwrap();
            stream_attrs.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
            stream_attrs.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
            stream_attrs.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
            stream_attrs.SetUINT32(&MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, 1)?;

            let mut source_attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut source_attrs, 4)?;
            let source_attrs = source_attrs.unwrap();
            if let Some(act) = activate_attrs {
                let _ = act.CopyAllItems(&source_attrs);
            }

            let pd = MFCreatePresentationDescriptor(Some(&[Some(sd.clone())]))?;
            pd.SelectStream(0)?;

            let stream = ComObject::new(AnyLeapMediaStream::new(sd)?);
            OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);

            let src = ComObject::new(Self {
                events,
                presentation_desc: pd,
                stream_attrs,
                source_attrs,
                stream,
                started_once: AtomicBool::new(false),
                shutdown: AtomicBool::new(false),
            });

            let as_media_source: IMFMediaSource = src.to_interface();
            src.stream.set_parent(as_media_source);
            Ok(src)
        }
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }
}

impl Drop for AnyLeapMediaSource {
    fn drop(&mut self) {
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IMFMediaEventGenerator_Impl for AnyLeapMediaSource_Impl {
    fn GetEvent(&self, dwflags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe { self.events.GetEvent(dwflags.0) }
    }

    fn BeginGetEvent(
        &self,
        pcallback: windows::core::Ref<'_, windows::Win32::Media::MediaFoundation::IMFAsyncCallback>,
        punkstate: windows::core::Ref<'_, IUnknown>,
    ) -> Result<()> {
        if self.is_shutdown() {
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
        if self.is_shutdown() {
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
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe {
            self.events
                .QueueEventParamVar(met, guidextendedtype, hrstatus, pvvalue)
        }
    }
}

impl IMFMediaSource_Impl for AnyLeapMediaSource_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe { self.presentation_desc.Clone() }
    }

    fn Start(
        &self,
        ppresentationdescriptor: windows::core::Ref<'_, IMFPresentationDescriptor>,
        _pguidtimeformat: *const GUID,
        _pvarstartposition: *const PROPVARIANT,
    ) -> Result<()> {
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        let pd = ppresentationdescriptor.ok()?;
        let mut selected = BOOL(0);
        let mut sd = None;
        unsafe {
            pd.GetStreamDescriptorByIndex(0, &mut selected, &mut sd)?;
        }

        if selected.as_bool() {
            let first = !self.started_once.swap(true, Ordering::SeqCst);
            let stream_unk: IUnknown = self.stream.to_interface::<IMFMediaStream>().cast()?;
            let met = if first {
                MENewStream.0 as u32
            } else {
                MEUpdatedStream.0 as u32
            };
            unsafe {
                self.events
                    .QueueEventParamUnk(met, &GUID::zeroed(), S_OK, &stream_unk)?;
            }
            self.stream.start_stream(!first, sd.as_ref())?;
        }

        unsafe {
            self.events.QueueEventParamVar(
                MESourceStarted.0 as u32,
                &GUID::zeroed(),
                S_OK,
                &PROPVARIANT::default(),
            )?;
        }
        Ok(())
    }

    fn Stop(&self) -> Result<()> {
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        self.stream.stop_stream()?;
        unsafe {
            self.events.QueueEventParamVar(
                MESourceStopped.0 as u32,
                &GUID::zeroed(),
                S_OK,
                &PROPVARIANT::default(),
            )?;
        }
        Ok(())
    }

    fn Pause(&self) -> Result<()> {
        Err(MF_E_UNSUPPORTED_STATE_TRANSITION.into())
    }

    fn Shutdown(&self) -> Result<()> {
        if self.shutdown.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.stream.shutdown_stream();
        unsafe {
            let _ = self.events.Shutdown();
        }
        Ok(())
    }
}

impl IMFMediaSourceEx_Impl for AnyLeapMediaSource_Impl {
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(self.source_attrs.clone())
    }

    fn GetStreamAttributes(&self, dwstreamidentifier: u32) -> Result<IMFAttributes> {
        if self.is_shutdown() {
            return Err(MF_E_SHUTDOWN.into());
        }
        if dwstreamidentifier != 0 {
            return Err(windows::Win32::Media::MediaFoundation::MF_E_INVALIDSTREAMNUMBER.into());
        }
        Ok(self.stream_attrs.clone())
    }

    fn SetD3DManager(&self, _pmanager: windows::core::Ref<'_, IUnknown>) -> Result<()> {
        Ok(())
    }
}

impl IMFGetService_Impl for AnyLeapMediaSource_Impl {
    fn GetService(
        &self,
        _guidservice: *const GUID,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if riid.is_null() || ppvobject.is_null() {
            return Err(windows::Win32::Foundation::E_POINTER.into());
        }
        unsafe {
            *ppvobject = std::ptr::null_mut();
            let ks: windows::core::InterfaceRef<'_, IKsControl> =
                ComObjectInterface::<IKsControl>::as_interface_ref(self);
            let unk: IUnknown = ks.cast()?;
            let hr = unk.query(riid, ppvobject);
            if hr.is_err() {
                return Err(MF_E_UNSUPPORTED_SERVICE.into());
            }
        }
        Ok(())
    }
}

impl IKsControl_Impl for AnyLeapMediaSource_Impl {
    fn KsProperty(
        &self,
        _property: *const KSIDENTIFIER,
        _propertylength: u32,
        _propertydata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        unsafe {
            if !bytesreturned.is_null() {
                *bytesreturned = 0;
            }
        }
        Err(HRESULT::from_win32(ERROR_SET_NOT_FOUND_WIN32).into())
    }

    fn KsMethod(
        &self,
        _method: *const KSIDENTIFIER,
        _methodlength: u32,
        _methoddata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        unsafe {
            if !bytesreturned.is_null() {
                *bytesreturned = 0;
            }
        }
        Err(HRESULT::from_win32(ERROR_SET_NOT_FOUND_WIN32).into())
    }

    fn KsEvent(
        &self,
        _event: *const KSIDENTIFIER,
        _eventlength: u32,
        _eventdata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        unsafe {
            if !bytesreturned.is_null() {
                *bytesreturned = 0;
            }
        }
        Err(HRESULT::from_win32(ERROR_SET_NOT_FOUND_WIN32).into())
    }
}
