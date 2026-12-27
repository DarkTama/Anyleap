#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct MonitorDisplay {
    pub id: String,
    #[serde(default)]
    pub device_name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    /// Width and height of the panel in millimetres; left out when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mm: Option<[i32; 2]>,
}

impl MonitorDisplay {
    /// Stable monitor identifier across reconnects (`device_name`, falling back to `id`).
    pub fn effective_id(&self) -> &str {
        if !self.device_name.is_empty() {
            &self.device_name
        } else {
            &self.id
        }
    }
}

#[cfg(any(windows, test))]
/// The panel size in millimetres from a display's EDID block: the image size of the first
/// detailed timing, else the size in whole centimetres.
fn size_from_edid(edid: &[u8]) -> Option<[i32; 2]> {
    if edid.len() < 128 {
        return None; // not a whole base block
    }
    let byte = |i: usize| edid.get(i).map(|&b| i32::from(b));
    // A timing descriptor starts with its pixel clock; any other one with zero.
    let detailed = || {
        if byte(54)? == 0 && byte(55)? == 0 {
            return None;
        }
        let high = byte(68)?;
        let mm = [
            byte(66)? | ((high & 0xF0) << 4),
            byte(67)? | ((high & 0x0F) << 8),
        ];
        (mm[0] > 0 && mm[1] > 0).then_some(mm)
    };
    detailed().or_else(|| {
        let cm = [byte(21)?, byte(22)?];
        (cm[0] > 0 && cm[1] > 0).then_some([cm[0] * 10, cm[1] * 10])
    })
}

/// `mm` when it can be the size of a screen of `px` pixels, turned if only that fits.
pub(super) fn plausible(mm: [i32; 2], px: [i32; 2]) -> Option<[i32; 2]> {
    if !mm.iter().all(|side| (100..=3000).contains(side)) || px[0] <= 0 || px[1] <= 0 {
        return None;
    }
    // The shape in millimetres within 10 % of the shape in pixels.
    let fits = |[w, h]: [i32; 2]| {
        let a = i64::from(w) * i64::from(px[1]);
        let b = i64::from(h) * i64::from(px[0]);
        (a - b).abs() * 10 <= b
    };
    [mm, [mm[1], mm[0]]].into_iter().find(|&size| fits(size))
}

#[cfg(any(windows, test))]
/// Per monitor device path: the resolution its size was read for, and that size.
type KeptSizes = std::collections::BTreeMap<String, ([i32; 2], Option<[i32; 2]>)>;

#[cfg(any(windows, test))]
/// The list is asked for every 2 s, so `read` runs only for a new monitor or resolution.
fn kept_size(
    kept: &mut KeptSizes,
    path: &str,
    px: [i32; 2],
    read: impl FnOnce() -> Option<[i32; 2]>,
) -> Option<[i32; 2]> {
    if let Some(&(for_px, size)) = kept.get(path) {
        if for_px == px {
            return size;
        }
    }
    let size = read().and_then(|mm| plausible(mm, px));
    kept.insert(path.to_string(), (px, size));
    size
}

/// The device path of the one monitor that shows `device_name`; none for mirrored ones.
#[cfg(windows)]
fn monitor_path(device_name: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;

    let source: Vec<u16> = device_name.encode_utf16().chain([0]).collect();
    let mut found = None;
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let more = unsafe {
            EnumDisplayDevicesW(
                PCWSTR(source.as_ptr()),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if !more.as_bool() {
            break;
        }
        if (device.StateFlags & DISPLAY_DEVICE_ACTIVE).0 == 0 {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let id = &device.DeviceID;
        let len = id.iter().position(|&c| c == 0).unwrap_or(id.len());
        found = Some(String::from_utf16_lossy(&id[..len]));
    }
    found
}

/// The EDID block Windows keeps for the monitor at `path`, `\\?\DISPLAY#model#instance#{..}`.
#[cfg(windows)]
fn read_edid(path: &str) -> Option<Vec<u8>> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::*;

    let mut parts = path.split('#').skip(1);
    let (model, instance) = (parts.next()?, parts.next()?);
    let key: Vec<u16> =
        format!(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{model}\{instance}\Device Parameters")
            .encode_utf16()
            .chain([0])
            .collect();
    let mut edid = vec![0u8; 2048];
    let mut len = edid.len() as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            w!("EDID"),
            RRF_RT_REG_BINARY,
            None,
            Some(edid.as_mut_ptr().cast()),
            Some(&mut len),
        )
    }
    .ok()
    .ok()?;
    edid.truncate(len as usize);
    Some(edid)
}

/// The panel size of the monitor that shows `device_name` at `px` pixels.
#[cfg(windows)]
fn panel_size(device_name: &str, px: [i32; 2]) -> Option<[i32; 2]> {
    static KEPT: std::sync::Mutex<KeptSizes> = std::sync::Mutex::new(KeptSizes::new());
    let path = monitor_path(device_name)?;
    let mut kept = KEPT.lock().ok()?;
    kept_size(&mut kept, &path, px, || size_from_edid(&read_edid(&path)?))
}

pub fn get_local_monitors() -> Vec<MonitorDisplay> {
    #[cfg(windows)]
    unsafe {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::*;

        let mut list: Vec<MonitorDisplay> = Vec::new();
        let list_ptr = &mut list as *mut Vec<MonitorDisplay> as isize;

        unsafe extern "system" fn monitor_proc(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let list = &mut *(lparam.0 as *mut Vec<MonitorDisplay>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;

            if GetMonitorInfoW(hmonitor, &mut info.monitorInfo).as_bool() {
                let rc = info.monitorInfo.rcMonitor;
                let w = rc.right - rc.left;
                let h = rc.bottom - rc.top;
                let is_primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY = 1
                let nul = info
                    .szDevice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(info.szDevice.len());
                let raw_device = String::from_utf16_lossy(&info.szDevice[..nul]);
                let device_name = if raw_device.is_empty() {
                    format!("mon-{}", list.len() + 1)
                } else {
                    raw_device
                };
                list.push(MonitorDisplay {
                    id: device_name.clone(),
                    device_name,
                    x: rc.left,
                    y: rc.top,
                    width: w,
                    height: h,
                    is_primary,
                    mm: None,
                });
            }
            BOOL(1)
        }

        let _ = EnumDisplayMonitors(None, None, Some(monitor_proc), LPARAM(list_ptr));

        // Tests leave the registry alone; `panel_size` has its own ignored test.
        if !cfg!(test) {
            for m in &mut list {
                m.mm = panel_size(&m.device_name, [m.width, m.height]);
            }
        }

        if !list.is_empty() {
            return list;
        }
    }

    // Fallback
    vec![MonitorDisplay {
        id: r"\\.\DISPLAY1".to_string(),
        device_name: r"\\.\DISPLAY1".to_string(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        is_primary: true,
        mm: None,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_display_deserializes_legacy_and_uses_device_name_as_id() {
        let legacy = r#"{"id":"mon-1","x":0,"y":0,"width":1920,"height":1080,"is_primary":true}"#;
        let m: MonitorDisplay = serde_json::from_str(legacy).expect("deserialize legacy");
        assert_eq!(m.device_name, "");
        assert_eq!(m.effective_id(), "mon-1");

        let modern = MonitorDisplay {
            id: r"\\.\DISPLAY1".into(),
            device_name: r"\\.\DISPLAY1".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
            mm: None,
        };
        assert_eq!(modern.effective_id(), r"\\.\DISPLAY1");

        let local = get_local_monitors();
        assert!(!local.is_empty());
        for mon in &local {
            assert!(!mon.device_name.is_empty());
            assert_eq!(mon.id, mon.device_name);
        }
    }
}

/// True when `now` is another arrangement than `seen`, which it then replaces. Geometry and size:
/// Windows renumbers display names; an empty read (secure desktop) says nothing.
pub fn layout_changed(seen: &mut Vec<MonitorDisplay>, now: Vec<MonitorDisplay>) -> bool {
    let shape = |list: &[MonitorDisplay]| {
        let mut all: Vec<_> = list
            .iter()
            .map(|m| (m.x, m.y, m.width, m.height, m.is_primary, m.mm))
            .collect();
        all.sort_unstable();
        all
    };
    if now.is_empty() || shape(seen) == shape(&now) {
        return false;
    }
    *seen = now;
    true
}

#[cfg(test)]
mod layout_change_tests {
    use super::*;

    fn mon(id: &str, x: i32, width: i32) -> MonitorDisplay {
        MonitorDisplay {
            id: id.into(),
            device_name: id.into(),
            x,
            y: 0,
            width,
            height: 1080,
            is_primary: x == 0,
            mm: None,
        }
    }

    #[test]
    fn reports_a_new_geometry_once_and_ignores_renames_and_empty_reads() {
        let mut seen = vec![mon("a", 0, 1920)];
        assert!(!layout_changed(&mut seen, vec![mon("renumbered", 0, 1920)]));
        assert!(!layout_changed(&mut seen, Vec::new()), "secure desktop");
        let two = vec![mon("a", 0, 1920), mon("b", 1920, 1080)];
        assert!(layout_changed(&mut seen, two.clone()));
        assert!(!layout_changed(&mut seen, two.into_iter().rev().collect()));
        assert!(layout_changed(&mut seen, vec![mon("a", 0, 2560)]));
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    /// A made-up block: one detailed timing of `mm` millimetres and `cm` centimetres.
    fn edid(mm: [u16; 2], cm: [u8; 2]) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[21] = cm[0];
        e[22] = cm[1];
        if mm != [0, 0] {
            e[54] = 1; // a pixel clock: the descriptor is a timing
            e[66] = mm[0] as u8;
            e[67] = mm[1] as u8;
            e[68] = (((mm[0] >> 8) << 4) | (mm[1] >> 8)) as u8;
        }
        e
    }

    #[test]
    fn the_size_comes_from_the_first_detailed_timing_else_the_centimetres() {
        assert_eq!(
            size_from_edid(&edid([302, 188], [30, 19])),
            Some([302, 188])
        );
        assert_eq!(size_from_edid(&edid([600, 340], [0, 0])), Some([600, 340]));
        assert_eq!(size_from_edid(&edid([0, 0], [53, 30])), Some([530, 300]));
        // No pixel clock: a text descriptor, whose bytes are no size.
        let mut text = edid([302, 188], [53, 30]);
        text[54] = 0;
        assert_eq!(size_from_edid(&text), Some([530, 300]));
        assert_eq!(size_from_edid(&edid([0, 0], [0, 0])), None);
        // One centimetre field alone is an aspect ratio, not a size.
        assert_eq!(size_from_edid(&edid([0, 0], [79, 0])), None);
        assert_eq!(size_from_edid(&edid([302, 188], [30, 19])[..60]), None);
        assert_eq!(size_from_edid(&[]), None);
    }

    #[test]
    fn a_size_counts_only_when_it_can_be_that_screen() {
        assert_eq!(plausible([302, 188], [1920, 1200]), Some([302, 188]));
        // Centimetres only, so rounded.
        assert_eq!(plausible([530, 290], [1920, 1080]), Some([530, 290]));
        // A portrait monitor whose data gives its landscape position.
        assert_eq!(plausible([530, 300], [1080, 1920]), Some([300, 530]));
        assert_eq!(plausible([300, 530], [1080, 1920]), Some([300, 530]));
        // 0 x 0, a TV that claims 160 x 90, nonsense.
        assert_eq!(plausible([0, 0], [1920, 1080]), None);
        assert_eq!(plausible([160, 90], [3840, 2160]), None);
        assert_eq!(plausible([3200, 1800], [3840, 2160]), None);
        assert_eq!(plausible([-530, -300], [1920, 1080]), None);
        assert_eq!(plausible([i32::MAX, i32::MAX], [1000, 1000]), None);
        assert_eq!(plausible([530, 300], [0, 0]), None);
        // 10 % off the shape in pixels is in, more is out.
        assert_eq!(plausible([1100, 500], [2000, 1000]), Some([1100, 500]));
        assert_eq!(plausible([1101, 500], [2000, 1000]), None);
        assert_eq!(plausible([900, 500], [2000, 1000]), Some([900, 500]));
        assert_eq!(plausible([899, 500], [2000, 1000]), None);
        // Both ways round fit a nearly square screen: it is not turned.
        assert_eq!(plausible([380, 300], [1280, 1024]), Some([380, 300]));
    }

    #[test]
    fn a_size_is_read_again_only_for_a_new_monitor_or_resolution() {
        let mut kept = KeptSizes::new();
        let reads = std::cell::Cell::new(0);
        let mut ask = |path: &str, px, answer| {
            kept_size(&mut kept, path, px, || {
                reads.set(reads.get() + 1);
                answer
            })
        };
        assert_eq!(ask("a", [1920, 1080], Some([530, 300])), Some([530, 300]));
        assert_eq!(ask("a", [1920, 1080], None), Some([530, 300]));
        assert_eq!(reads.get(), 1);
        // Turned to portrait, then a second monitor, one without a size.
        assert_eq!(ask("a", [1080, 1920], Some([530, 300])), Some([300, 530]));
        assert_eq!(ask("b", [1920, 1080], None), None);
        assert_eq!(ask("b", [1920, 1080], Some([530, 300])), None);
        assert_eq!(reads.get(), 3);
    }

    /// Reads this PC's registry. `cargo test --lib panel_sizes -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn panel_sizes_of_this_pc() {
        for m in get_local_monitors() {
            let size = panel_size(&m.device_name, [m.width, m.height]);
            println!("{}x{} px: {size:?} mm", m.width, m.height);
        }
    }

    #[test]
    fn an_unknown_size_stays_off_the_wire() {
        let json = r#"{"id":"a","x":0,"y":0,"width":1920,"height":1080,"is_primary":true}"#;
        let mut m: MonitorDisplay = serde_json::from_str(json).expect("older peer");
        assert!(!serde_json::to_string(&m).unwrap().contains("mm"));
        m.mm = Some([530, 300]);
        let sent = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<MonitorDisplay>(&sent).unwrap(), m);
    }

    #[test]
    fn a_size_appearing_or_changing_is_a_change() {
        let mon = |mm| MonitorDisplay {
            id: "a".into(),
            device_name: "a".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
            mm,
        };
        let mut seen = vec![mon(None)];
        for mm in [Some([530, 300]), Some([600, 340]), None] {
            let prev = seen.clone();
            assert!(crate::kvm::input_logic::monitors_changed(&prev, &[mon(mm)]));
            assert!(layout_changed(&mut seen, vec![mon(mm)]));
        }
    }
}
