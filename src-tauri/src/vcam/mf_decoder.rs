//! Windows Media Foundation hardware/inbox H.264 MFT decoder (`NV12` output).

use anyleap_vcam_ipc::nv12_frame_size;
use windows::core::{GUID, HRESULT};
use windows::Win32::Media::MediaFoundation::{
    IMFTransform, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video,
    MFVideoFormat_H264, MFVideoFormat_NV12, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

const CLSID_CMS_H264_DECODER_MFT: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);
const CODECAPI_AV_LOW_LATENCY_MODE: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);
const MF_E_TRANSFORM_STREAM_CHANGE_HR: HRESULT = HRESULT(0xC00D_6D61u32 as i32);
const MF_E_TRANSFORM_NEED_MORE_INPUT_HR: HRESULT = HRESULT(0xC00D_6D72u32 as i32);

#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub nv12: Vec<u8>,
    pub pts_100ns: i64,
}

fn unpack_u64(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32)
}

pub struct MfH264Decoder {
    mft: IMFTransform,
    width: u32,
    height: u32,
    stride: u32,
    pending_config: Vec<u8>,
}

impl MfH264Decoder {
    pub fn new(initial_width: u32, initial_height: u32) -> Result<Self, String> {
        let mft: IMFTransform = unsafe {
            CoCreateInstance(&CLSID_CMS_H264_DECODER_MFT, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("CoCreateInstance(CMSH264DecoderMFT) failed: {e:?}"))?
        };
        unsafe {
            if let Ok(attrs) = mft.GetAttributes() {
                let _ = attrs.SetUINT32(&CODECAPI_AV_LOW_LATENCY_MODE, 1);
            }
        }

        let mut dec = Self {
            mft,
            width: initial_width.max(2),
            height: initial_height.max(2),
            stride: initial_width.max(2),
            pending_config: Vec::new(),
        };
        dec.configure_input()?;
        dec.negotiate_output()?;
        unsafe {
            let _ = dec
                .mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = dec
                .mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        }
        Ok(dec)
    }

    fn configure_input(&self) -> Result<(), String> {
        unsafe {
            let mt = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType failed: {e:?}"))?;
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| format!("SetGUID(MAJOR) failed: {e:?}"))?;
            mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| format!("SetGUID(H264) failed: {e:?}"))?;
            self.mft.SetInputType(0, &mt, 0).map_err(|e| {
                format!(
                    "MFT SetInputType(H264, {}x{}) failed: {e:?}",
                    self.width, self.height
                )
            })?;
        }
        Ok(())
    }

    fn negotiate_output(&mut self) -> Result<(), String> {
        unsafe {
            for idx in 0..32u32 {
                let Ok(mt) = self.mft.GetOutputAvailableType(0, idx) else {
                    break;
                };
                let Ok(subtype) = mt.GetGUID(&MF_MT_SUBTYPE) else {
                    continue;
                };
                if subtype == MFVideoFormat_NV12 {
                    self.mft
                        .SetOutputType(0, &mt, 0)
                        .map_err(|e| format!("MFT SetOutputType(NV12) failed: {e:?}"))?;
                    if let Ok(cur) = self.mft.GetOutputCurrentType(0) {
                        if let Ok(fs) = cur.GetUINT64(&MF_MT_FRAME_SIZE) {
                            let (w, h) = unpack_u64(fs);
                            if w >= 2 && h >= 2 {
                                self.width = w;
                                self.height = h;
                            }
                        }
                        self.stride = (cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(self.width)
                            as i32)
                            .unsigned_abs()
                            .max(self.width);
                    }
                    return Ok(());
                }
            }
        }
        Err("CMSH264DecoderMFT did not offer MFVideoFormat_NV12 output".to_string())
    }

    pub fn push_packet(
        &mut self,
        is_config: bool,
        payload: &[u8],
        pts_us: u64,
    ) -> Result<Vec<DecodedFrame>, String> {
        if payload.is_empty() {
            return Ok(Vec::new());
        }
        if is_config {
            self.pending_config.clear();
            self.pending_config.extend_from_slice(payload);
            return Ok(Vec::new());
        }

        let mut combined = Vec::new();
        let data: &[u8] = if !self.pending_config.is_empty() {
            combined.reserve(self.pending_config.len() + payload.len());
            combined.extend_from_slice(&self.pending_config);
            combined.extend_from_slice(payload);
            self.pending_config.clear();
            &combined
        } else {
            payload
        };

        let pts_100ns = (pts_us as i64).saturating_mul(10);
        unsafe {
            let sample = MFCreateSample().map_err(|e| format!("MFCreateSample failed: {e:?}"))?;
            let buf = MFCreateMemoryBuffer(data.len() as u32)
                .map_err(|e| format!("MFCreateMemoryBuffer failed: {e:?}"))?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)
                .map_err(|e| format!("IMFMediaBuffer::Lock failed: {e:?}"))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            let _ = buf.Unlock();
            let _ = buf.SetCurrentLength(data.len() as u32);
            sample
                .AddBuffer(&buf)
                .map_err(|e| format!("IMFSample::AddBuffer failed: {e:?}"))?;
            let _ = sample.SetSampleTime(pts_100ns);
            let _ = sample.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1);

            self.mft
                .ProcessInput(0, &sample, 0)
                .map_err(|e| format!("MFT ProcessInput failed: {e:?}"))?;
        }

        self.drain_outputs()
    }

    fn drain_outputs(&mut self) -> Result<Vec<DecodedFrame>, String> {
        let mut frames = Vec::new();
        for _ in 0..16 {
            let info = unsafe {
                self.mft
                    .GetOutputStreamInfo(0)
                    .map_err(|e| format!("GetOutputStreamInfo failed: {e:?}"))?
            };
            let min_size = info
                .cbSize
                .max(nv12_frame_size(self.width, self.height) as u32);

            let out_sample = unsafe {
                let sample =
                    MFCreateSample().map_err(|e| format!("MFCreateSample(out) failed: {e:?}"))?;
                let buf = MFCreateMemoryBuffer(min_size)
                    .map_err(|e| format!("MFCreateMemoryBuffer(out) failed: {e:?}"))?;
                sample
                    .AddBuffer(&buf)
                    .map_err(|e| format!("AddBuffer(out) failed: {e:?}"))?;
                sample
            };

            let mut output_buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(out_sample)),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let res = unsafe { self.mft.ProcessOutput(0, &mut output_buffers, &mut status) };

            let taken_sample =
                unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pSample) };
            let _taken_events =
                unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pEvents) };

            match res {
                Ok(()) => {
                    if let Some(sample) = taken_sample {
                        if let Some(frame) = self.extract_nv12(&sample)? {
                            frames.push(frame);
                        }
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT_HR => break,
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE_HR => {
                    self.negotiate_output()?;
                }
                Err(e) => return Err(format!("MFT ProcessOutput failed: {e:?}")),
            }
        }
        Ok(frames)
    }

    fn extract_nv12(
        &self,
        sample: &windows::Win32::Media::MediaFoundation::IMFSample,
    ) -> Result<Option<DecodedFrame>, String> {
        unsafe {
            let Ok(buf) = sample.ConvertToContiguousBuffer() else {
                return Ok(None);
            };
            let mut ptr = std::ptr::null_mut();
            let mut cur_len = 0u32;
            buf.Lock(&mut ptr, None, Some(&mut cur_len))
                .map_err(|e| format!("out Lock failed: {e:?}"))?;

            let w = self.width as usize;
            let h = self.height as usize;
            let stride = (self.stride as usize).max(w);
            let expected = nv12_frame_size(self.width, self.height);
            let mut nv12 = vec![0u8; expected];

            if (cur_len as usize) >= stride * h * 3 / 2 && stride != w {
                let src = std::slice::from_raw_parts(ptr, cur_len as usize);
                for row in 0..h {
                    let s0 = row * stride;
                    let d0 = row * w;
                    nv12[d0..d0 + w].copy_from_slice(&src[s0..s0 + w]);
                }
                let src_uv_base = stride * h;
                let dst_uv_base = w * h;
                for row in 0..(h / 2) {
                    let s0 = src_uv_base + row * stride;
                    let d0 = dst_uv_base + row * w;
                    nv12[d0..d0 + w].copy_from_slice(&src[s0..s0 + w]);
                }
            } else if (cur_len as usize) >= expected {
                let src = std::slice::from_raw_parts(ptr, expected);
                nv12.copy_from_slice(src);
            } else {
                let _ = buf.Unlock();
                return Ok(None);
            }
            let _ = buf.Unlock();

            let pts_100ns = sample.GetSampleTime().unwrap_or(0);
            Ok(Some(DecodedFrame {
                width: self.width,
                height: self.height,
                nv12,
                pts_100ns,
            }))
        }
    }
}

impl Drop for MfH264Decoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::MediaFoundation::{
        MFShutdown, MFStartup, MFSTARTUP_FULL, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    #[test]
    fn mf_h264_decoder_initializes_on_windows() {
        assert_eq!(MF_E_TRANSFORM_STREAM_CHANGE_HR.0 as u32, 0xC00D_6D61);
        assert_eq!(MF_E_TRANSFORM_NEED_MORE_INPUT_HR.0 as u32, 0xC00D_6D72);
        unsafe {
            let co_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            MFStartup(MF_VERSION, MFSTARTUP_FULL).expect("MFStartup should succeed");
            let dec_720 = MfH264Decoder::new(1280, 720);
            assert!(dec_720.is_ok(), "1280x720 init failed: {:?}", dec_720.err());
            let dec_4k = MfH264Decoder::new(4080, 3072);
            assert!(dec_4k.is_ok(), "4080x3072 init failed: {:?}", dec_4k.err());
            drop(dec_720);
            drop(dec_4k);
            let _ = MFShutdown();
            if co_ok {
                CoUninitialize();
            }
        }
    }

    /// Splits a saved Annex-B stream of one slice a picture: what precedes a picture (SPS,
    /// PPS) goes with it.
    fn access_units(data: &[u8]) -> Vec<&[u8]> {
        let starts: Vec<usize> = (0..data.len().saturating_sub(3))
            .filter(|&i| data[i..i + 3] == [0, 0, 1])
            .collect();
        let mut units = Vec::new();
        let mut from = 0;
        for (n, &at) in starts.iter().enumerate() {
            if matches!(data[at + 3] & 0x1f, 1 | 5) {
                let next = starts.get(n + 1).copied().unwrap_or(data.len());
                // The leading zero of a four-byte start code belongs to the next unit.
                let end = next - usize::from(next < data.len() && data[next - 1] == 0);
                units.push(&data[from..end]);
                from = end;
            }
        }
        units
    }

    /// `ANYLEAP_H264=<file saved by the stand-in PC> cargo test ... -- --ignored --nocapture`
    #[test]
    #[ignore = "decodes a stream saved by hand"]
    fn counts_the_pictures_of_a_saved_stream() {
        let path = std::env::var("ANYLEAP_H264").expect("ANYLEAP_H264");
        let data = std::fs::read(path).unwrap();
        let units = access_units(&data);
        unsafe {
            let co_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            MFStartup(MF_VERSION, MFSTARTUP_FULL).expect("MFStartup should succeed");
            let mut decoder = MfH264Decoder::new(1280, 720).unwrap();
            let (mut frames, mut size) = (0, (0, 0));
            for (n, unit) in units.iter().enumerate() {
                for frame in decoder.push_packet(false, unit, n as u64 * 33_333).unwrap() {
                    frames += 1;
                    size = (frame.width, frame.height);
                }
            }
            println!(
                "pictures={} decoded={frames} size={}x{}",
                units.len(),
                size.0,
                size.1
            );
            assert!(frames > 0);
            drop(decoder);
            let _ = MFShutdown();
            if co_ok {
                CoUninitialize();
            }
        }
    }
}
