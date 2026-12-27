use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub const SVC_PAIRING: &str = "_adb-tls-pairing._tcp";
pub const SVC_CONNECT: &str = "_adb-tls-connect._tcp";
pub const SVC_LEGACY: &str = "_adb._tcp";

pub const HW_SERIAL_PROP_SEP: &str = "__ANYLEAP_SEP__";
pub const MSG_NEEDS_REPAIR: &str = "Wireless debugging needs to be paired again";
pub const MSG_UNREACHABLE: &str = "Wireless debugging is not reachable. Turn it on on the phone.";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceTransports {
    pub usb: Option<String>,
    pub wifi: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Preferred active adb `-s` serial (USB if live, else Wi-Fi).
    pub serial: String,
    /// Stable hardware serial (`ro.serialno` / `ro.boot.serialno`, or parsed from mDNS).
    pub hw_serial: Option<String>,
    pub state: String,
    pub model: Option<String>,
    pub product: Option<String>,
    pub transports: DeviceTransports,
    /// Set when a paired Companion is this phone (SPEC-35).
    pub companion: Option<crate::phone_link::linking::CompanionInfo>,
}

/// An adb mDNS service entry, as listed by `adb mdns services`.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MdnsService {
    pub name: String,
    pub service_type: String,
    pub host: String,
    pub port: u16,
    pub hw_serial: Option<String>,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReconnectTarget {
    pub hw_serial: Option<String>,
    pub host: String,
    pub port: u16,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReconnectResult {
    /// "already_connected" | "reconnected" | "needs_repair" | "unreachable"
    pub status: String,
    pub serial: Option<String>,
    pub hw_serial: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconnectDecision {
    AlreadyConnected {
        serial: String,
        hw_serial: Option<String>,
        host: Option<String>,
        port: Option<u16>,
    },
    /// Addresses to try in order until one works; never empty.
    Connect {
        candidates: Vec<ConnectCandidate>,
    },
    /// Nothing to try: no live transport, no advertised service, no stored endpoint.
    Unreachable,
    NeedsRepair {
        message: String,
    },
}

/// One address that may be the target phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectCandidate {
    pub host: String,
    pub port: u16,
    pub hw_serial: Option<String>,
    /// Advertised now; otherwise only the saved address.
    pub listed: bool,
}

impl ConnectCandidate {
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeResult {
    pub devices: Vec<DeviceInfo>,
    pub dead_serials: Vec<String>,
}

pub fn is_valid_device_state(state: &str) -> bool {
    matches!(
        state,
        "device"
            | "unauthorized"
            | "offline"
            | "authorizing"
            | "connecting"
            | "no permissions"
            | "bootloader"
            | "recovery"
            | "sideload"
            | "host"
    )
}

/// A wireless transport: `host:port`, or the mDNS service name adb lists it under.
/// Only `split_wifi_serial` promises an address.
pub fn is_wifi_serial(serial: &str) -> bool {
    split_wifi_serial(serial).is_some() || mdns_connect_instance(serial).is_some()
}

/// `adb-<serial>-<suffix>` of `adb-<serial>-<suffix>._adb-tls-connect._tcp`.
pub fn mdns_connect_instance(serial: &str) -> Option<&str> {
    serial
        .trim_end_matches('.')
        .strip_suffix(SVC_CONNECT)?
        .strip_suffix('.')
        .filter(|instance| !instance.is_empty())
}

/// Where a wireless serial connects to. A service name is looked up by instance, else by
/// the hardware serial inside it.
pub fn wireless_endpoint(serial: &str, mdns: &[MdnsService]) -> Option<(String, u16)> {
    if let Some(endpoint) = split_wifi_serial(serial) {
        return Some(endpoint);
    }
    let instance = mdns_connect_instance(serial)?;
    let hw = parse_mdns_instance_serial(instance);
    let connect = || mdns.iter().filter(|s| s.service_type == SVC_CONNECT);
    connect()
        .find(|s| s.name == instance)
        .or_else(|| connect().find(|s| hw.is_some() && s.hw_serial == hw))
        .map(|s| (s.host.clone(), s.port))
}

pub fn split_wifi_serial(serial: &str) -> Option<(String, u16)> {
    let (host, port_str) = serial.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    Some((host.to_string(), port))
}

pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim();
    h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost") || h == "::1" || h == "[::1]"
}

/// Extract the hardware serial from an adb mDNS instance name.
///
/// Android Wireless Debugging advertises `_adb-tls-connect._tcp` and
/// `_adb-tls-pairing._tcp` with instance names shaped `adb-<serial>-<suffix>`
/// (e.g. `adb-100000000A000001-Exhc24`), and legacy `_adb._tcp` as `adb-<serial>`.
/// QR pairing challenges use `adbqr-<hex>` and return `None`.
pub fn parse_mdns_instance_serial(name: &str) -> Option<String> {
    let trimmed = name.trim();
    let rest = trimmed.strip_prefix("adb-")?;
    if rest.is_empty() {
        return None;
    }
    if let Some((serial, suffix)) = rest.rsplit_once('-') {
        if serial.is_empty() || suffix.is_empty() {
            return None;
        }
        Some(serial.to_string())
    } else {
        Some(rest.to_string())
    }
}

/// Resolve hardware serial from `ro.serialno` with fallback to `ro.boot.serialno`.
pub fn parse_hw_serial_props(ro_serialno: &str, ro_boot_serialno: &str) -> Option<String> {
    for candidate in [ro_serialno, ro_boot_serialno] {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown") {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Parse combined `getprop ro.serialno; echo __ANYLEAP_SEP__; getprop ro.boot.serialno` output.
pub fn parse_hw_serial_shell_output(output: &str) -> Option<String> {
    if let Some((first, second)) = output.split_once(HW_SERIAL_PROP_SEP) {
        parse_hw_serial_props(first, second)
    } else {
        parse_hw_serial_props(output, "")
    }
}

/// Parse `adb devices -l` output into structured device records.
///
/// Skips the header line and any `* daemon ...` startup noise, keeps non-`device`
/// states (e.g. `unauthorized`, `offline`) so the UI can guide the user.
pub fn parse_adb_devices(text: &str) -> Vec<DeviceInfo> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("List of devices")
            || line.starts_with('*')
            || line.starts_with("adb ")
            || line.starts_with("error:")
            || line.starts_with("cannot ")
        {
            continue;
        }
        // A service name can hold a space, as in "adb-X-y (2)._adb-tls-connect._tcp".
        let named = line.find(SVC_CONNECT).map(|at| {
            let end = at + SVC_CONNECT.len();
            end + usize::from(line[end..].starts_with('.'))
        });
        let (serial, tail) = match named {
            Some(end) => line.split_at(end),
            None => line.split_once(char::is_whitespace).unwrap_or((line, "")),
        };
        let serial = serial.to_string();
        let mut it = tail.split_whitespace();
        let mut state = match it.next() {
            Some(s) => s.to_string(),
            None => continue,
        };
        let rest: Vec<&str> = it.collect();
        // "no permissions" is the only multi-word state we expect.
        if state == "no" && rest.first() == Some(&"permissions") {
            state = "no permissions".to_string();
        }
        if !is_valid_device_state(&state) {
            continue;
        }
        let mut model = None;
        let mut product = None;
        for tok in &rest {
            if let Some(v) = tok.strip_prefix("model:") {
                model = Some(v.to_string());
            }
            if let Some(v) = tok.strip_prefix("product:") {
                product = Some(v.to_string());
            }
        }
        let wifi = is_wifi_serial(&serial);
        out.push(DeviceInfo {
            hw_serial: if wifi { None } else { Some(serial.clone()) },
            transports: DeviceTransports {
                usb: if wifi { None } else { Some(serial.clone()) },
                wifi: if wifi { Some(serial.clone()) } else { None },
            },
            serial,
            state,
            model,
            product,
            companion: None,
        });
    }
    out
}

/// Parse `adb mdns services` output into structured entries.
///
/// Anchors on the known service-type token (instance names can contain spaces),
/// then reads the following token as `host:port`. Skips the header and any
/// `* daemon ...` noise.
pub fn parse_mdns_services(text: &str) -> Vec<MdnsService> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("List of discovered") || line.starts_with('*') {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        let svc_idx = match toks
            .iter()
            .position(|t| matches!(*t, SVC_PAIRING | SVC_CONNECT | SVC_LEGACY))
        {
            Some(i) if i > 0 && i + 1 < toks.len() => i,
            _ => continue,
        };
        let name = toks[..svc_idx].join(" ");
        let service_type = toks[svc_idx].to_string();
        let (host, port_str) = match toks[svc_idx + 1].rsplit_once(':') {
            Some(hp) => hp,
            None => continue,
        };
        let port = match port_str.parse::<u16>() {
            Ok(p) => p,
            Err(_) => continue,
        };
        if host.is_empty() {
            continue;
        }
        let hw_serial = parse_mdns_instance_serial(&name);
        out.push(MdnsService {
            name,
            service_type,
            host: host.to_string(),
            port,
            hw_serial,
        });
    }
    out
}

fn mdns_hw_for_endpoint(mdns: &[MdnsService], serial: &str) -> Option<String> {
    if let Some(instance) = mdns_connect_instance(serial) {
        return parse_mdns_instance_serial(instance);
    }
    let (host, port) = split_wifi_serial(serial)?;
    let mut best: Option<&MdnsService> = None;
    for svc in mdns {
        if svc.host == host && svc.port == port && svc.hw_serial.is_some() {
            match best {
                None => best = Some(svc),
                Some(prev) => {
                    if svc.service_type == SVC_CONNECT && prev.service_type != SVC_CONNECT {
                        best = Some(svc);
                    }
                }
            }
        }
    }
    best.and_then(|s| s.hw_serial.clone())
}

fn state_rank(state: &str) -> u8 {
    match state {
        "device" => 3,
        "unauthorized" | "authorizing" => 2,
        _ => 1,
    }
}

/// Merge raw `adb devices -l` entries by `hw_serial`, preferring live USB transport
/// when both USB and Wi-Fi are online, and identifying dead `IP:port` entries that
/// belong to a merged/live device.
pub fn merge_devices(
    raw: Vec<DeviceInfo>,
    hw_serials: &HashMap<String, String>,
    mdns: &[MdnsService],
) -> MergeResult {
    struct Enriched {
        info: DeviceInfo,
        hw: Option<String>,
        is_wifi: bool,
    }

    let mut enriched = Vec::with_capacity(raw.len());
    for mut dev in raw {
        let is_wifi = is_wifi_serial(&dev.serial);
        let hw = hw_serials.get(&dev.serial).cloned().or_else(|| {
            if is_wifi {
                mdns_hw_for_endpoint(mdns, &dev.serial)
            } else {
                Some(dev.serial.clone())
            }
        });
        dev.hw_serial = hw.clone();
        enriched.push(Enriched {
            info: dev,
            hw,
            is_wifi,
        });
    }

    // Track live Wi-Fi endpoints and active mDNS connect endpoints per non-loopback host
    // so stale `offline` IP:port entries on the same phone IP are detected and cleaned up.
    let mut live_wifi_ports_by_host: HashMap<String, HashSet<u16>> = HashMap::new();
    let mut live_hw_set: HashSet<String> = HashSet::new();
    for item in &enriched {
        if item.info.state == "device" {
            if let Some(ref hw) = item.hw {
                live_hw_set.insert(hw.clone());
            }
            if item.is_wifi {
                if let Some((host, port)) = split_wifi_serial(&item.info.serial) {
                    if !is_loopback_host(&host) {
                        live_wifi_ports_by_host
                            .entry(host)
                            .or_default()
                            .insert(port);
                    }
                }
            }
        }
    }

    let mut mdns_connect_ports_by_host: HashMap<String, HashSet<u16>> = HashMap::new();
    for svc in mdns {
        if svc.service_type == SVC_CONNECT && !is_loopback_host(&svc.host) {
            mdns_connect_ports_by_host
                .entry(svc.host.clone())
                .or_default()
                .insert(svc.port);
        }
    }

    let mut dead_serials = Vec::new();
    let mut group_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<Enriched>> = HashMap::new();

    for item in enriched {
        if item.is_wifi && item.info.state == "offline" {
            let dead_by_hw = item.hw.as_ref().is_some_and(|hw| live_hw_set.contains(hw));
            let dead_by_host = split_wifi_serial(&item.info.serial).is_some_and(|(host, port)| {
                !is_loopback_host(&host)
                    && (live_wifi_ports_by_host
                        .get(&host)
                        .is_some_and(|ports| !ports.contains(&port))
                        || mdns_connect_ports_by_host
                            .get(&host)
                            .is_some_and(|ports| !ports.contains(&port)))
            });
            if dead_by_hw || dead_by_host {
                dead_serials.push(item.info.serial);
                continue;
            }
        }

        let key = item.hw.clone().unwrap_or_else(|| item.info.serial.clone());
        if !groups.contains_key(&key) {
            group_order.push(key.clone());
        }
        groups.entry(key).or_default().push(item);
    }

    let mut devices = Vec::with_capacity(group_order.len());
    for key in group_order {
        let Some(items) = groups.remove(&key) else {
            continue;
        };

        let mut usb_items: Vec<DeviceInfo> = Vec::new();
        let mut wifi_items: Vec<DeviceInfo> = Vec::new();
        let mut resolved_hw: Option<String> = None;

        for item in items {
            if resolved_hw.is_none() {
                resolved_hw = item.hw;
            }
            if item.is_wifi {
                wifi_items.push(item.info);
            } else {
                usb_items.push(item.info);
            }
        }

        usb_items.sort_by_key(|b| std::cmp::Reverse(state_rank(&b.state)));
        // Among equals, `host:port` first: it can be parsed, saved and reconnected.
        wifi_items.sort_by_key(|b| {
            (
                std::cmp::Reverse(state_rank(&b.state)),
                split_wifi_serial(&b.serial).is_none(),
            )
        });

        let best_usb = usb_items.first().cloned();
        let best_wifi = wifi_items.first().cloned();

        // Any extra offline Wi-Fi entries in the same hw_serial group are dead.
        for extra in wifi_items.into_iter().skip(1) {
            if extra.state == "offline" {
                dead_serials.push(extra.serial);
            }
        }

        let usb_live = best_usb.as_ref().is_some_and(|d| d.state == "device");
        let wifi_live = best_wifi.as_ref().is_some_and(|d| d.state == "device");

        let primary = match (best_usb.as_ref(), best_wifi.as_ref()) {
            (Some(u), Some(_)) if usb_live => u.clone(),
            (Some(_), Some(w)) if wifi_live => w.clone(),
            (Some(u), _) => u.clone(),
            (None, Some(w)) => w.clone(),
            (None, None) => continue,
        };

        let model = best_usb
            .as_ref()
            .and_then(|u| u.model.clone())
            .or_else(|| best_wifi.as_ref().and_then(|w| w.model.clone()));
        let product = best_usb
            .as_ref()
            .and_then(|u| u.product.clone())
            .or_else(|| best_wifi.as_ref().and_then(|w| w.product.clone()));

        devices.push(DeviceInfo {
            serial: primary.serial,
            hw_serial: resolved_hw,
            state: primary.state,
            model,
            product,
            transports: DeviceTransports {
                usb: best_usb.map(|u| u.serial),
                wifi: best_wifi.map(|w| w.serial),
            },
            companion: None,
        });
    }

    MergeResult {
        devices,
        dead_serials,
    }
}

pub fn is_auth_connect_error(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    low.contains("failed to authenticate")
        || low.contains("unauthorized")
        || low.contains("authorizing")
        || low.contains("not paired")
        || low.contains("rejected")
}

/// Every address that may be the target phone, in the order to try them: the advertised ones
/// (the saved one first), then the saved one. One phone can be advertised more than once, with
/// only one of its ports open, and nothing but connecting tells which.
pub fn connect_candidates(target: &ReconnectTarget, mdns: &[MdnsService]) -> Vec<ConnectCandidate> {
    let saved = (!target.host.is_empty() && target.port > 0).then(|| ConnectCandidate {
        host: target.host.clone(),
        port: target.port,
        hw_serial: target.hw_serial.clone(),
        listed: false,
    });
    let mut found: Vec<ConnectCandidate> = Vec::new();
    for s in mdns {
        let same_phone = match target.hw_serial {
            Some(_) => s.hw_serial == target.hw_serial,
            None => !target.host.is_empty() && s.host == target.host,
        };
        if s.service_type != SVC_CONNECT || !same_phone {
            continue;
        }
        if found.iter().any(|c| c.host == s.host && c.port == s.port) {
            continue;
        }
        found.push(ConnectCandidate {
            host: s.host.clone(),
            port: s.port,
            hw_serial: s.hw_serial.clone().or_else(|| target.hw_serial.clone()),
            listed: true,
        });
    }
    if let Some(saved) = saved {
        match found.iter().position(|c| c.address() == saved.address()) {
            Some(at) => found[..=at].rotate_right(1),
            None => found.push(saved),
        }
    }
    found
}

/// The saved address, when nothing advertises it: it may be disconnected while another one is
/// connected.
pub fn stale_address(target: &ReconnectTarget, candidates: &[ConnectCandidate]) -> Option<String> {
    if target.host.is_empty() || target.port == 0 {
        return None;
    }
    let saved = format!("{}:{}", target.host, target.port);
    let listed = |c: &ConnectCandidate| c.listed && c.address() == saved;
    let other = candidates.iter().any(|c| c.listed);
    (other && !candidates.iter().any(listed)).then_some(saved)
}

/// Decide how to reconnect a saved Wi-Fi device given current live devices and mDNS.
pub fn decide_reconnect(
    target: &ReconnectTarget,
    live_devices: &[DeviceInfo],
    mdns: &[MdnsService],
) -> ReconnectDecision {
    let stored_serial = if !target.host.is_empty() && target.port > 0 {
        Some(format!("{}:{}", target.host, target.port))
    } else {
        None
    };

    let matched_live = live_devices.iter().find(|d| {
        if let (Some(thw), Some(dhw)) = (target.hw_serial.as_deref(), d.hw_serial.as_deref()) {
            if thw == dhw {
                return true;
            }
        }
        if let Some(ref ss) = stored_serial {
            if d.transports.wifi.as_deref() == Some(ss.as_str()) || d.serial == *ss {
                return true;
            }
        }
        if !target.host.is_empty() && !is_loopback_host(&target.host) {
            let prefix = format!("{}:", target.host);
            if d.transports.wifi.as_deref().is_some_and(|w| {
                w.starts_with(&prefix)
                    || wireless_endpoint(w, mdns).is_some_and(|(host, _)| host == target.host)
            }) {
                return true;
            }
        }
        false
    });

    if let Some(dev) = matched_live {
        if dev.state == "device" {
            // Live under any name: connecting again would only add a second transport.
            if let Some(ref wifi) = dev.transports.wifi {
                // A phone can be advertised at two ports: the saved one stays when it is one.
                // Only for a name that is not advertised itself: its own entry says its port.
                let unlisted_name = mdns_connect_instance(wifi).is_some_and(|instance| {
                    !mdns
                        .iter()
                        .any(|s| s.service_type == SVC_CONNECT && s.name == instance)
                });
                let kept = unlisted_name
                    && connect_candidates(target, mdns)
                        .iter()
                        .any(|c| c.listed && c.host == target.host && c.port == target.port);
                let (host, port) = if kept {
                    Some((target.host.clone(), target.port))
                } else {
                    wireless_endpoint(wifi, mdns)
                }
                .unzip();
                return ReconnectDecision::AlreadyConnected {
                    serial: dev.serial.clone(),
                    hw_serial: dev.hw_serial.clone(),
                    host,
                    port,
                };
            }
        } else if dev.state == "unauthorized" && dev.transports.usb.is_none() {
            return ReconnectDecision::NeedsRepair {
                message: MSG_NEEDS_REPAIR.to_string(),
            };
        }
    }

    let candidates = connect_candidates(target, mdns);
    if candidates.is_empty() {
        ReconnectDecision::Unreachable
    } else {
        ReconnectDecision::Connect { candidates }
    }
}

/// Convert a connect attempt outcome into the IPC `ReconnectResult`.
pub fn finalize_reconnect_result(
    connect_outcome: Result<(), String>,
    host: String,
    port: u16,
    hw_serial: Option<String>,
) -> ReconnectResult {
    match connect_outcome {
        Ok(()) => ReconnectResult {
            status: "reconnected".to_string(),
            serial: Some(format!("{host}:{port}")),
            hw_serial,
            host: Some(host),
            port: Some(port),
            message: None,
        },
        Err(err) => {
            // Only a refused authentication is a pairing problem; a phone with wireless
            // debugging off fails to connect too.
            let (status, message) = if is_auth_connect_error(&err) {
                ("needs_repair", MSG_NEEDS_REPAIR)
            } else {
                ("unreachable", MSG_UNREACHABLE)
            };
            ReconnectResult {
                status: status.to_string(),
                serial: None,
                hw_serial,
                host: Some(host),
                port: Some(port),
                message: Some(message.to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMED: &str = "adb-HW1-abc123._adb-tls-connect._tcp";

    #[test]
    fn mdns_service_serial_is_wireless() {
        assert!(is_wifi_serial(NAMED));
        assert!(is_wifi_serial(&format!("{NAMED}.")));
        assert!(!is_wifi_serial("HW1"));
        assert!(!is_wifi_serial("adb-HW1-abc123._adb-tls-pairing._tcp"));
        // It carries no port of its own.
        assert_eq!(split_wifi_serial(NAMED), None);

        let list = |extra: &str| {
            parse_adb_devices(&format!(
                "List of devices attached\n{NAMED} device\n{extra}"
            ))
        };
        let mdns =
            parse_mdns_services("adb-HW1-abc123\t_adb-tls-connect._tcp\t192.168.1.5:37000\n");
        // Even without a `getprop` answer the hardware serial comes from the name.
        let merged = merge_devices(list(""), &HashMap::new(), &mdns).devices;
        assert_eq!(merged[0].transports.wifi.as_deref(), Some(NAMED));
        assert_eq!(merged[0].transports.usb, None);
        assert_eq!(merged[0].hw_serial.as_deref(), Some("HW1"));

        // The same phone also connected by address: the address form is preferred.
        let hw = HashMap::from([("192.168.1.5:37000".to_string(), "HW1".to_string())]);
        let both = merge_devices(list("192.168.1.5:37000 device\n"), &hw, &mdns).devices;
        assert_eq!(both.len(), 1);
        assert_eq!(
            both[0].transports.wifi.as_deref(),
            Some("192.168.1.5:37000")
        );

        // Offline while the same phone is live by cable: cleaned up like a dead
        // `host:port` entry.
        let listed = parse_adb_devices(&format!(
            "HW1 device
{NAMED} offline
"
        ));
        let result = merge_devices(listed, &HashMap::new(), &mdns);
        assert_eq!(result.dead_serials, vec![NAMED.to_string()]);
        assert_eq!(result.devices[0].transports.wifi, None);

        // Reconnect treats it as connected, by hardware serial or by address.
        for hw_serial in [Some("HW1".to_string()), None] {
            let target = ReconnectTarget {
                hw_serial,
                host: "192.168.1.5".into(),
                port: 40000,
            };
            assert_eq!(
                decide_reconnect(&target, &merged, &mdns),
                ReconnectDecision::AlreadyConnected {
                    serial: NAMED.into(),
                    hw_serial: Some("HW1".into()),
                    host: Some("192.168.1.5".into()),
                    port: Some(37000),
                }
            );
        }
    }

    #[test]
    fn parses_mdns_instance_serial_variants() {
        assert_eq!(
            parse_mdns_instance_serial("adb-100000000A000001-Exhc24").as_deref(),
            Some("100000000A000001")
        );
        assert_eq!(
            parse_mdns_instance_serial("adb-ABC123-TnSdi9").as_deref(),
            Some("ABC123")
        );
        assert_eq!(
            parse_mdns_instance_serial("adb-MY-SER-123-QxJ99a").as_deref(),
            Some("MY-SER-123")
        );
        assert_eq!(
            parse_mdns_instance_serial("adb-ABC123").as_deref(),
            Some("ABC123")
        );
        assert_eq!(parse_mdns_instance_serial("adbqr-1a2b3c4d"), None);
        assert_eq!(parse_mdns_instance_serial("my phone"), None);
        assert_eq!(parse_mdns_instance_serial("adb-"), None);
        assert_eq!(parse_mdns_instance_serial("adb--Exhc24"), None);
        assert_eq!(parse_mdns_instance_serial("adb-ABC123-"), None);
    }

    #[test]
    fn parses_mdns_services_with_hw_serial_host_port() {
        let text = "\
List of discovered mdns services
adb-100000000A000001-Exhc24\t_adb-tls-connect._tcp\t192.168.1.175:46391
adb-100000000A000001-QXjCrW\t_adb-tls-pairing._tcp\t192.168.1.175:33861
adb-LEGACY99\t_adb._tcp\t192.168.1.180:5555
";
        let svcs = parse_mdns_services(text);
        assert_eq!(svcs.len(), 3);
        assert_eq!(svcs[0].hw_serial.as_deref(), Some("100000000A000001"));
        assert_eq!(svcs[0].host, "192.168.1.175");
        assert_eq!(svcs[0].port, 46391);
        assert_eq!(svcs[0].service_type, SVC_CONNECT);
        assert_eq!(svcs[1].hw_serial.as_deref(), Some("100000000A000001"));
        assert_eq!(svcs[2].hw_serial.as_deref(), Some("LEGACY99"));
    }

    #[test]
    fn parses_hw_serial_with_ro_boot_serialno_fallback() {
        assert_eq!(
            parse_hw_serial_props("100000000A000001\n", "fallback").as_deref(),
            Some("100000000A000001")
        );
        assert_eq!(
            parse_hw_serial_props("", "BOOTSER123\r\n").as_deref(),
            Some("BOOTSER123")
        );
        assert_eq!(
            parse_hw_serial_props("unknown\n", "BOOTSER123\n").as_deref(),
            Some("BOOTSER123")
        );
        assert_eq!(parse_hw_serial_props("", "unknown"), None);
        assert_eq!(
            parse_hw_serial_shell_output("\n__ANYLEAP_SEP__\n100000000A000001\n").as_deref(),
            Some("100000000A000001")
        );
    }

    #[test]
    fn merges_mixed_usb_wifi_and_dead_port_duplicates() {
        let adb_out = "\
List of devices attached
100000000A000001       device product:panther model:Pixel_7 device:panther transport_id:1
192.168.1.175:46391    device product:panther model:Pixel_7 device:panther transport_id:2
192.168.1.175:40921    offline transport_id:3
USBONLY999             unauthorized transport_id:4
192.168.1.200:38111    offline transport_id:5
";
        let raw = parse_adb_devices(adb_out);
        assert_eq!(raw.len(), 5);

        let mdns = parse_mdns_services(
            "adb-100000000A000001-Exhc24\t_adb-tls-connect._tcp\t192.168.1.175:46391\n\
             adb-OFFLINEHW88-AbCdEf\t_adb-tls-connect._tcp\t192.168.1.200:38111\n",
        );

        let mut hw_map = HashMap::new();
        hw_map.insert(
            "100000000A000001".to_string(),
            "100000000A000001".to_string(),
        );
        hw_map.insert(
            "192.168.1.175:46391".to_string(),
            "100000000A000001".to_string(),
        );

        let merged = merge_devices(raw, &hw_map, &mdns);
        assert_eq!(merged.dead_serials, vec!["192.168.1.175:40921"]);
        assert_eq!(merged.devices.len(), 3);

        // Merged USB + Wi-Fi prefers USB transport when both are live.
        let pixel = &merged.devices[0];
        assert_eq!(pixel.serial, "100000000A000001");
        assert_eq!(pixel.hw_serial.as_deref(), Some("100000000A000001"));
        assert_eq!(pixel.state, "device");
        assert_eq!(pixel.transports.usb.as_deref(), Some("100000000A000001"));
        assert_eq!(
            pixel.transports.wifi.as_deref(),
            Some("192.168.1.175:46391")
        );

        // Unauthorized USB keeps USB serial as hw_serial.
        let usb_unauth = &merged.devices[1];
        assert_eq!(usb_unauth.serial, "USBONLY999");
        assert_eq!(usb_unauth.hw_serial.as_deref(), Some("USBONLY999"));
        assert_eq!(usb_unauth.state, "unauthorized");

        // Offline Wi-Fi matching mDNS resolves hw_serial from mDNS instance name.
        let offline_wifi = &merged.devices[2];
        assert_eq!(offline_wifi.serial, "192.168.1.200:38111");
        assert_eq!(offline_wifi.hw_serial.as_deref(), Some("OFFLINEHW88"));
        assert_eq!(offline_wifi.state, "offline");
    }

    #[test]
    fn merge_prefers_live_wifi_when_usb_is_unauthorized() {
        let raw = parse_adb_devices(
            "100000000A000001 unauthorized\n192.168.1.175:46391 device model:Pixel_7\n",
        );
        let mut hw_map = HashMap::new();
        hw_map.insert(
            "192.168.1.175:46391".to_string(),
            "100000000A000001".to_string(),
        );
        let merged = merge_devices(raw, &hw_map, &[]);
        assert_eq!(merged.devices.len(), 1);
        assert_eq!(merged.devices[0].serial, "192.168.1.175:46391");
        assert_eq!(merged.devices[0].state, "device");
        assert_eq!(
            merged.devices[0].transports.usb.as_deref(),
            Some("100000000A000001")
        );
        assert_eq!(
            merged.devices[0].transports.wifi.as_deref(),
            Some("192.168.1.175:46391")
        );
    }

    #[test]
    fn reconnect_decision_stale_port_with_mdns_match_reconnects_without_repair() {
        let target = ReconnectTarget {
            hw_serial: Some("100000000A000001".into()),
            host: "192.168.1.175".into(),
            port: 40921,
        };
        let mdns = parse_mdns_services(
            "adb-100000000A000001-Exhc24\t_adb-tls-connect._tcp\t192.168.1.175:46391\n",
        );
        let decision = decide_reconnect(&target, &[], &mdns);
        assert_eq!(
            decision,
            ReconnectDecision::Connect {
                candidates: vec![
                    candidate("192.168.1.175", 46391, "100000000A000001", true),
                    candidate("192.168.1.175", 40921, "100000000A000001", false),
                ]
            }
        );

        let res = finalize_reconnect_result(
            Ok(()),
            "192.168.1.175".into(),
            46391,
            Some("100000000A000001".into()),
        );
        assert_eq!(res.status, "reconnected");
        assert_eq!(res.serial.as_deref(), Some("192.168.1.175:46391"));
        assert_eq!(res.message, None);
    }

    #[test]
    fn reconnect_decision_matches_hw_serial_even_when_ip_changed() {
        let target = ReconnectTarget {
            hw_serial: Some("100000000A000001".into()),
            host: "192.168.1.175".into(),
            port: 40921,
        };
        let mdns = parse_mdns_services(
            "adb-100000000A000001-New999\t_adb-tls-connect._tcp\t192.168.1.88:41234\n",
        );
        let decision = decide_reconnect(&target, &[], &mdns);
        assert_eq!(
            decision,
            ReconnectDecision::Connect {
                candidates: vec![
                    candidate("192.168.1.88", 41234, "100000000A000001", true),
                    candidate("192.168.1.175", 40921, "100000000A000001", false),
                ]
            }
        );
    }

    #[test]
    fn reconnect_decision_no_mdns_match_and_connect_failure_is_unreachable() {
        let target = ReconnectTarget {
            hw_serial: Some("100000000A000001".into()),
            host: "192.168.1.175".into(),
            port: 40921,
        };
        let decision = decide_reconnect(&target, &[], &[]);
        assert_eq!(
            decision,
            ReconnectDecision::Connect {
                candidates: vec![candidate("192.168.1.175", 40921, "100000000A000001", false)]
            }
        );

        let res = finalize_reconnect_result(
            Err("cannot connect to 192.168.1.175:40921: Connection refused".into()),
            "192.168.1.175".into(),
            40921,
            Some("100000000A000001".into()),
        );
        assert_eq!(res.status, "unreachable");
        assert_eq!(res.message.as_deref(), Some(MSG_UNREACHABLE));
    }

    #[test]
    fn reconnect_decision_auth_error_requests_repair() {
        let res = finalize_reconnect_result(
            Err("failed to authenticate to 192.168.1.175:46391".into()),
            "192.168.1.175".into(),
            46391,
            Some("100000000A000001".into()),
        );
        assert_eq!(res.status, "needs_repair");
        assert_eq!(res.message.as_deref(), Some(MSG_NEEDS_REPAIR));
    }

    #[test]
    fn reconnect_with_nothing_to_try_is_unreachable() {
        let target = ReconnectTarget {
            hw_serial: Some("HW1".into()),
            host: String::new(),
            port: 0,
        };
        assert_eq!(
            decide_reconnect(&target, &[], &[]),
            ReconnectDecision::Unreachable
        );
    }

    #[test]
    fn a_connect_timeout_or_unknown_failure_is_unreachable() {
        for err in [
            "adb connect 10.0.0.2:5555 timed out",
            "adb connect failed (no output)",
        ] {
            let res = finalize_reconnect_result(Err(err.into()), "10.0.0.2".into(), 5555, None);
            assert_eq!(res.status, "unreachable", "{err}");
        }
    }

    fn candidate(host: &str, port: u16, hw: &str, listed: bool) -> ConnectCandidate {
        ConnectCandidate {
            host: host.into(),
            port,
            hw_serial: Some(hw.into()),
            listed,
        }
    }

    fn phone(hw: Option<&str>, port: u16) -> ReconnectTarget {
        ReconnectTarget {
            hw_serial: hw.map(String::from),
            host: "192.0.2.10".into(),
            port,
        }
    }

    /// One phone under two instance names, and a second phone.
    fn two_entries(first: u16, second: u16) -> Vec<MdnsService> {
        parse_mdns_services(&format!(
            "adb-HW9-zzz999\t_adb-tls-connect._tcp\t192.0.2.20:30009\n\
             adb-HW1-abc123 (2)\t_adb-tls-connect._tcp\t192.0.2.10:{first}\n\
             adb-HW1-abc123\t_adb-tls-connect._tcp\t192.0.2.10:{second}\n"
        ))
    }

    fn addresses(candidates: &[ConnectCandidate]) -> Vec<String> {
        candidates.iter().map(ConnectCandidate::address).collect()
    }

    #[test]
    fn every_entry_of_the_phone_is_a_candidate_and_no_other_phone() {
        // The saved port is listed: first, whatever its place in the list.
        for hw in [Some("HW1"), None] {
            let found = connect_candidates(&phone(hw, 30002), &two_entries(30001, 30002));
            assert_eq!(
                addresses(&found),
                ["192.0.2.10:30002", "192.0.2.10:30001"],
                "{hw:?}"
            );
            assert_eq!(stale_address(&phone(hw, 30002), &found), None);
        }
    }

    #[test]
    fn a_saved_address_that_is_not_listed_is_the_last_candidate_and_stale() {
        let target = phone(Some("HW1"), 30007);
        let found = connect_candidates(&target, &two_entries(30001, 30002));
        assert_eq!(
            addresses(&found),
            ["192.0.2.10:30001", "192.0.2.10:30002", "192.0.2.10:30007"]
        );
        assert_eq!(
            stale_address(&target, &found).as_deref(),
            Some("192.0.2.10:30007")
        );
    }

    #[test]
    fn an_address_listed_twice_is_one_candidate() {
        let found = connect_candidates(&phone(Some("HW1"), 30001), &two_entries(30001, 30001));
        assert_eq!(addresses(&found), ["192.0.2.10:30001"]);
    }

    #[test]
    fn a_name_with_a_space_is_one_wireless_transport() {
        let named = "adb-HW1-abc123 (2)._adb-tls-connect._tcp";
        for line in [
            format!("{named} device model:M transport_id:4\n"),
            format!("{named}\tdevice\n"),
        ] {
            let listed = parse_adb_devices(&line);
            assert_eq!(listed.len(), 1, "{line}");
            assert_eq!(listed[0].serial, named);
            assert_eq!(listed[0].state, "device");
            assert_eq!(listed[0].transports.wifi.as_deref(), Some(named));
        }
        assert_eq!(
            wireless_endpoint(named, &two_entries(30001, 30002)),
            Some(("192.0.2.10".into(), 30001))
        );
    }

    #[test]
    fn a_named_live_phone_reports_the_saved_port_when_it_is_listed() {
        let live = parse_adb_devices(&format!("{NAMED} device\n"));
        let mdns = two_entries(30001, 30002);
        let merged = merge_devices(live, &HashMap::new(), &mdns).devices;
        let port = |live: &[DeviceInfo], saved: u16| match decide_reconnect(
            &phone(Some("HW1"), saved),
            live,
            &mdns,
        ) {
            ReconnectDecision::AlreadyConnected { port, .. } => port,
            other => panic!("{other:?}"),
        };
        // An advertised name keeps its own entry's port.
        assert_eq!(port(&merged, 30001), Some(30002));
        // A name that is not advertised could be either entry.
        let gone = parse_adb_devices("adb-HW1-old000._adb-tls-connect._tcp device\n");
        let gone = merge_devices(gone, &HashMap::new(), &mdns).devices;
        for saved in [30001, 30002] {
            assert_eq!(port(&gone, saved), Some(saved));
        }
    }
}
