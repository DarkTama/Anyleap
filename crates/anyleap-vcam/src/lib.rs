//! Windows 11 Media Foundation virtual camera COM Media Source DLL (`anyleap_vcam.dll`).

#[cfg(windows)]
mod com;
#[cfg(windows)]
mod media_source;
#[cfg(windows)]
mod media_stream;

#[cfg(windows)]
pub use com::{DllCanUnloadNow, DllGetClassObject, DllRegisterServer, DllUnregisterServer};
