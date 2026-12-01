//! COM class factory, `IMFActivate` wrapper, and `DllRegisterServer` / `DllUnregisterServer`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use anyleap_vcam_ipc::{VCAM_CLSID_STR, VCAM_CLSID_U128};
use windows::core::{
    implement, ComObject, IUnknown, Interface, Result, BOOL, GUID, HRESULT, PCWSTR, PWSTR,
};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER, HMODULE, S_FALSE, S_OK,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFActivate_Impl, IMFAttributes, IMFAttributes_Impl, IMFMediaSource,
    IMFMediaSourceEx, MFCreateAttributes, MF_ATTRIBUTES_MATCH_TYPE, MF_ATTRIBUTE_TYPE,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

use crate::media_source::AnyLeapMediaSource;

pub static OBJECT_COUNT: AtomicU32 = AtomicU32::new(0);
pub static LOCK_COUNT: AtomicU32 = AtomicU32::new(0);

pub const VCAM_CLSID: GUID = GUID::from_u128(VCAM_CLSID_U128);

/// Thread-safe wrapper for COM interface pointers moved onto a dedicated worker thread.
pub struct SendCom<T>(pub T);
unsafe impl<T> Send for SendCom<T> {}
unsafe impl<T> Sync for SendCom<T> {}

#[implement(IClassFactory)]
struct AnyLeapVcamFactory;

impl AnyLeapVcamFactory {
    fn new() -> Self {
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for AnyLeapVcamFactory {
    fn drop(&mut self) {
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IClassFactory_Impl for AnyLeapVcamFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: windows::core::Ref<'_, IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() || riid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *ppvobject = std::ptr::null_mut();
        }
        if !punkouter.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let activate = ComObject::new(AnyLeapVcamActivate::create()?);
        let unk: IUnknown = activate.to_interface();
        let hr = unsafe { unk.query(riid, ppvobject) };
        if hr.is_err() {
            return Err(hr.into());
        }
        Ok(())
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            LOCK_COUNT.fetch_add(1, Ordering::SeqCst);
        } else {
            LOCK_COUNT.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

#[implement(IMFActivate)]
struct AnyLeapVcamActivate {
    attrs: IMFAttributes,
    source: Mutex<Option<ComObject<AnyLeapMediaSource>>>,
}

impl AnyLeapVcamActivate {
    fn create() -> Result<Self> {
        let mut attrs: Option<IMFAttributes> = None;
        unsafe { MFCreateAttributes(&mut attrs, 4)? };
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        Ok(Self {
            attrs: attrs.unwrap(),
            source: Mutex::new(None),
        })
    }
}

impl Drop for AnyLeapVcamActivate {
    fn drop(&mut self) {
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IMFActivate_Impl for AnyLeapVcamActivate_Impl {
    fn ActivateObject(&self, riid: *const GUID, ppv: *mut *mut c_void) -> Result<()> {
        if riid.is_null() || ppv.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *ppv = std::ptr::null_mut();
        }
        let mut guard = self.source.lock().unwrap();
        let need_new = match guard.as_ref() {
            Some(src) => src.is_shutdown(),
            None => true,
        };
        if need_new {
            *guard = Some(AnyLeapMediaSource::create(Some(&self.attrs))?);
        }
        let src = guard.as_ref().unwrap();
        let unk: IUnknown = src.to_interface::<IMFMediaSourceEx>().cast()?;
        let hr = unsafe { unk.query(riid, ppv) };
        if hr.is_err() {
            return Err(hr.into());
        }
        Ok(())
    }

    fn ShutdownObject(&self) -> Result<()> {
        if let Some(src) = self.source.lock().unwrap().take() {
            let media_src: IMFMediaSource = src.to_interface();
            unsafe {
                let _ = media_src.Shutdown();
            }
        }
        Ok(())
    }

    fn DetachObject(&self) -> Result<()> {
        *self.source.lock().unwrap() = None;
        Ok(())
    }
}

impl IMFAttributes_Impl for AnyLeapVcamActivate_Impl {
    fn GetItem(&self, guidkey: *const GUID, pvalue: *mut PROPVARIANT) -> Result<()> {
        unsafe {
            let opt = if pvalue.is_null() { None } else { Some(pvalue) };
            self.attrs.GetItem(guidkey, opt)
        }
    }

    fn GetItemType(&self, guidkey: *const GUID) -> Result<MF_ATTRIBUTE_TYPE> {
        unsafe { self.attrs.GetItemType(guidkey) }
    }

    fn CompareItem(&self, guidkey: *const GUID, value: *const PROPVARIANT) -> Result<BOOL> {
        unsafe { self.attrs.CompareItem(guidkey, value) }
    }

    fn Compare(
        &self,
        ptheirs: windows::core::Ref<'_, IMFAttributes>,
        matchtype: MF_ATTRIBUTES_MATCH_TYPE,
    ) -> Result<BOOL> {
        unsafe { self.attrs.Compare(ptheirs.as_ref(), matchtype) }
    }

    fn GetUINT32(&self, guidkey: *const GUID) -> Result<u32> {
        unsafe { self.attrs.GetUINT32(guidkey) }
    }

    fn GetUINT64(&self, guidkey: *const GUID) -> Result<u64> {
        unsafe { self.attrs.GetUINT64(guidkey) }
    }

    fn GetDouble(&self, guidkey: *const GUID) -> Result<f64> {
        unsafe { self.attrs.GetDouble(guidkey) }
    }

    fn GetGUID(&self, guidkey: *const GUID) -> Result<GUID> {
        unsafe { self.attrs.GetGUID(guidkey) }
    }

    fn GetStringLength(&self, guidkey: *const GUID) -> Result<u32> {
        unsafe { self.attrs.GetStringLength(guidkey) }
    }

    fn GetString(
        &self,
        guidkey: *const GUID,
        pwszvalue: PWSTR,
        cchbufsize: u32,
        pcchlength: *mut u32,
    ) -> Result<()> {
        unsafe {
            (Interface::vtable(&self.attrs).GetString)(
                self.attrs.as_raw(),
                guidkey,
                pwszvalue,
                cchbufsize,
                pcchlength,
            )
            .ok()
        }
    }

    fn GetAllocatedString(
        &self,
        guidkey: *const GUID,
        ppwszvalue: *mut PWSTR,
        pcchlength: *mut u32,
    ) -> Result<()> {
        unsafe {
            self.attrs
                .GetAllocatedString(guidkey, ppwszvalue, pcchlength)
        }
    }

    fn GetBlobSize(&self, guidkey: *const GUID) -> Result<u32> {
        unsafe { self.attrs.GetBlobSize(guidkey) }
    }

    fn GetBlob(
        &self,
        guidkey: *const GUID,
        pbuf: *mut u8,
        cbbufsize: u32,
        pcbblobsize: *mut u32,
    ) -> Result<()> {
        unsafe {
            (Interface::vtable(&self.attrs).GetBlob)(
                self.attrs.as_raw(),
                guidkey,
                pbuf,
                cbbufsize,
                pcbblobsize,
            )
            .ok()
        }
    }

    fn GetAllocatedBlob(
        &self,
        guidkey: *const GUID,
        ppbuf: *mut *mut u8,
        pcbsize: *mut u32,
    ) -> Result<()> {
        unsafe { self.attrs.GetAllocatedBlob(guidkey, ppbuf, pcbsize) }
    }

    fn GetUnknown(
        &self,
        guidkey: *const GUID,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> Result<()> {
        unsafe {
            (Interface::vtable(&self.attrs).GetUnknown)(self.attrs.as_raw(), guidkey, riid, ppv)
                .ok()
        }
    }

    fn SetItem(&self, guidkey: *const GUID, value: *const PROPVARIANT) -> Result<()> {
        unsafe { self.attrs.SetItem(guidkey, value) }
    }

    fn DeleteItem(&self, guidkey: *const GUID) -> Result<()> {
        unsafe { self.attrs.DeleteItem(guidkey) }
    }

    fn DeleteAllItems(&self) -> Result<()> {
        unsafe { self.attrs.DeleteAllItems() }
    }

    fn SetUINT32(&self, guidkey: *const GUID, unvalue: u32) -> Result<()> {
        unsafe { self.attrs.SetUINT32(guidkey, unvalue) }
    }

    fn SetUINT64(&self, guidkey: *const GUID, unvalue: u64) -> Result<()> {
        unsafe { self.attrs.SetUINT64(guidkey, unvalue) }
    }

    fn SetDouble(&self, guidkey: *const GUID, fvalue: f64) -> Result<()> {
        unsafe { self.attrs.SetDouble(guidkey, fvalue) }
    }

    fn SetGUID(&self, guidkey: *const GUID, guidvalue: *const GUID) -> Result<()> {
        unsafe { self.attrs.SetGUID(guidkey, guidvalue) }
    }

    fn SetString(&self, guidkey: *const GUID, wszvalue: &PCWSTR) -> Result<()> {
        unsafe {
            (Interface::vtable(&self.attrs).SetString)(self.attrs.as_raw(), guidkey, *wszvalue).ok()
        }
    }

    fn SetBlob(&self, guidkey: *const GUID, pbuf: *const u8, cbbufsize: u32) -> Result<()> {
        unsafe {
            (Interface::vtable(&self.attrs).SetBlob)(self.attrs.as_raw(), guidkey, pbuf, cbbufsize)
                .ok()
        }
    }

    fn SetUnknown(
        &self,
        guidkey: *const GUID,
        punknown: windows::core::Ref<'_, IUnknown>,
    ) -> Result<()> {
        unsafe { self.attrs.SetUnknown(guidkey, punknown.as_ref()) }
    }

    fn LockStore(&self) -> Result<()> {
        unsafe { self.attrs.LockStore() }
    }

    fn UnlockStore(&self) -> Result<()> {
        unsafe { self.attrs.UnlockStore() }
    }

    fn GetCount(&self) -> Result<u32> {
        unsafe { self.attrs.GetCount() }
    }

    fn GetItemByIndex(
        &self,
        unindex: u32,
        pguidkey: *mut GUID,
        pvalue: *mut PROPVARIANT,
    ) -> Result<()> {
        unsafe {
            let opt = if pvalue.is_null() { None } else { Some(pvalue) };
            self.attrs.GetItemByIndex(unindex, pguidkey, opt)
        }
    }

    fn CopyAllItems(&self, pdest: windows::core::Ref<'_, IMFAttributes>) -> Result<()> {
        unsafe { self.attrs.CopyAllItems(pdest.as_ref()) }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn current_dll_path() -> Option<String> {
    unsafe {
        let mut hmod = HMODULE::default();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(DllGetClassObject as *const u16),
            &mut hmod,
        )
        .ok()?;
        let mut buf = vec![0u16; 1024];
        let len = GetModuleFileNameW(Some(hmod), &mut buf) as usize;
        if len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn reg_set_sz(key: HKEY, name: Option<&str>, value: &str) -> std::result::Result<(), ()> {
    let name_w = name.map(to_wide_null);
    let val_w = to_wide_null(value);
    let bytes = unsafe {
        std::slice::from_raw_parts(
            val_w.as_ptr() as *const u8,
            val_w.len() * std::mem::size_of::<u16>(),
        )
    };
    let status = unsafe {
        RegSetValueExW(
            key,
            name_w
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            Some(0),
            REG_SZ,
            Some(bytes),
        )
    };
    if status.is_ok() {
        Ok(())
    } else {
        Err(())
    }
}

/// COM class-factory entry point called by `FrameServer`.
///
/// # Safety
/// Caller must pass valid COM `rclsid`, `riid`, and `ppv` pointers.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if *rclsid != VCAM_CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory = ComObject::new(AnyLeapVcamFactory::new());
    let unk: IUnknown = factory.to_interface();
    unk.query(riid, ppv)
}

/// COM DLL unload query.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECT_COUNT.load(Ordering::SeqCst) == 0 && LOCK_COUNT.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

/// Registers `InprocServer32` under `HKLM\SOFTWARE\Classes\CLSID\{...}`.
#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    let Some(dll_path) = current_dll_path() else {
        return E_FAIL;
    };
    let subkey = format!(r"SOFTWARE\Classes\CLSID\{VCAM_CLSID_STR}\InprocServer32");
    let subkey_w = to_wide_null(&subkey);
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() {
        return E_FAIL;
    }
    let ok = reg_set_sz(hkey, None, &dll_path).is_ok()
        && reg_set_sz(hkey, Some("ThreadingModel"), "Both").is_ok();
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if ok {
        S_OK
    } else {
        E_FAIL
    }
}

/// Removes `HKLM\SOFTWARE\Classes\CLSID\{...}`.
#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    let subkey = format!(r"SOFTWARE\Classes\CLSID\{VCAM_CLSID_STR}");
    let subkey_w = to_wide_null(&subkey);
    let status = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(subkey_w.as_ptr())) };
    if status.is_ok() {
        S_OK
    } else {
        E_FAIL
    }
}
