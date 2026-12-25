//! The phone's forwarding list on the wire (SPEC-35 Phase 2b).

use crate::notif::truncate_chars;
use serde::{Deserialize, Serialize};

pub const MAX_APPS: usize = 1000;
pub const MAX_PACKAGE_BYTES: usize = 256;
pub const MAX_LABEL_CHARS: usize = 128;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ForwardingAppWire {
    pub package: String,
    pub label: String,
    pub forwarded: bool,
    /// The app has a launcher entry: its icon can be asked for (v7). Older phones say `false`.
    #[serde(default)]
    pub launcher: bool,
}

/// Applies the wire limits. Both ends call it: the receiver does not trust the sender.
/// Over the cap, apps that are turned off are kept first so a block is never lost.
pub fn cap_apps(mut apps: Vec<ForwardingAppWire>) -> Vec<ForwardingAppWire> {
    apps.retain(|a| a.package.len() <= MAX_PACKAGE_BYTES);
    if apps.len() > MAX_APPS {
        // Stable: turned-off apps first, the rest keeps its order.
        apps.sort_by_key(|a| a.forwarded);
        apps.truncate(MAX_APPS);
    }
    for a in &mut apps {
        truncate_chars(&mut a.label, MAX_LABEL_CHARS);
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(package: String, forwarded: bool) -> ForwardingAppWire {
        ForwardingAppWire {
            package,
            label: "L".into(),
            forwarded,
            launcher: false,
        }
    }

    #[test]
    fn cap_keeps_blocked_apps_first() {
        let mut apps: Vec<_> = (0..1195).map(|i| app(format!("p{i}"), true)).collect();
        apps.extend((0..5).map(|i| app(format!("b{i}"), false)));
        let out = cap_apps(apps);
        assert_eq!(out.len(), 1000);
        assert_eq!(out.iter().filter(|a| !a.forwarded).count(), 5);
    }

    #[test]
    fn long_package_is_dropped() {
        let out = cap_apps(vec![
            app("a".repeat(257), false),
            app("a".repeat(256), true),
        ]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].package.len(), 256);
    }

    #[test]
    fn label_is_cut_on_a_char_boundary() {
        let mut a = app("p".into(), true);
        a.label = "é".repeat(200);
        let out = cap_apps(vec![a]);
        assert_eq!(out[0].label.chars().count(), 128);
    }
}
