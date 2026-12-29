use super::proto::{
    defaults_switched_to, defaults_to_restore, mapping_end, next_mapping_region,
    select_local_replay_endpoint, RenderEndpoint,
};
use super::*;

#[test]
fn status_serialises_to_the_frontend_names() {
    let json = serde_json::to_value(SarStatus {
        installed: true,
        accessible: false,
    })
    .unwrap();
    assert_eq!(json["installed"], true);
    assert_eq!(json["accessible"], false);
}

#[test]
fn status_default_is_not_installed() {
    let status = SarStatus::default();
    assert!(!status.installed);
    assert!(!status.accessible);
}

#[cfg(not(windows))]
#[test]
fn run_endpoint_reports_windows_only_without_windows() {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    let request = EndpointRequest {
        id: "AnyLeap-Phone-test".to_string(),
        name: "Test".to_string(),
        on_frame: Arc::new(|_| {}),
        replay_local: None,
        keep_default: false,
    };
    let err = run_endpoint(request, Arc::new(AtomicBool::new(false))).unwrap_err();
    assert!(err.contains("Windows"));
}

#[cfg(not(windows))]
#[test]
fn probe_is_not_installed_without_windows() {
    assert_eq!(probe(), SarStatus::default());
}

fn endpoint(id: &str, sar_id: &str) -> RenderEndpoint {
    RenderEndpoint {
        id: id.to_string(),
        sar_id: sar_id.to_string(),
    }
}

#[test]
fn local_replay_never_selects_a_sar_endpoint() {
    // A physical default (even an older role) wins over SAR endpoints.
    let snapshot = [
        Some("sar".to_string()),
        Some("speakers".to_string()),
        Some("headset".to_string()),
    ];
    let active = [
        endpoint("sar", "AnyLeap-Phone-1"),
        endpoint("speakers", ""),
        endpoint("headset", ""),
    ];
    assert_eq!(
        select_local_replay_endpoint(&snapshot, &active),
        Some("speakers".to_string())
    );

    // Every snapshotted endpoint is a SAR endpoint: fall back to the first
    // active non-SAR endpoint.
    let all_sar = [
        Some("sar-a".to_string()),
        Some("sar-b".to_string()),
        Some("sar-c".to_string()),
    ];
    let active = [
        endpoint("sar-a", "AnyLeap-Phone-1"),
        endpoint("sar-b", "AnyLeap-PC-2"),
        endpoint("speakers", ""),
    ];
    assert_eq!(
        select_local_replay_endpoint(&all_sar, &active),
        Some("speakers".to_string())
    );

    // Only SAR endpoints are active: no local replay at all.
    let only_sar = [endpoint("sar-a", "AnyLeap-Phone-1")];
    assert_eq!(select_local_replay_endpoint(&all_sar, &only_sar), None);

    // A snapshot id missing from the active list is not trusted.
    let missing = [Some("gone".to_string()), None, None];
    let active = [endpoint("sar", "AnyLeap-Phone-1"), endpoint("speakers", "")];
    assert_eq!(
        select_local_replay_endpoint(&missing, &active),
        Some("speakers".to_string())
    );

    // Nothing active, nothing selectable.
    assert_eq!(select_local_replay_endpoint(&[None, None, None], &[]), None);
}

#[test]
fn mapping_arithmetic_rejects_wrap_and_stalled_regions() {
    assert_eq!(mapping_end(0x10000, 0x110000), Some(0x120000));
    assert_eq!(mapping_end(0, 0), None);
    assert_eq!(mapping_end(usize::MAX, 1), None);
    assert_eq!(mapping_end(usize::MAX - 3, 4), None);

    assert_eq!(next_mapping_region(0x10000, 0x1000, 0x10000), Ok(0x11000));
    assert_eq!(
        next_mapping_region(usize::MAX - 0xF, 0x10, 0),
        Err("region end overflows the address space")
    );
    assert!(next_mapping_region(0x10000, 0x1000, 0x11000).is_err());
    assert!(next_mapping_region(0x10000, 0, 0x10000).is_err());
}

#[test]
fn defaults_to_restore_only_moves_roles_that_changed() {
    let snapshot = [
        Some("speakers".to_string()),
        Some("headphones".to_string()),
        Some("chat".to_string()),
    ];
    assert!(defaults_to_restore(&snapshot, &snapshot, false).is_empty());
    let switched = [
        Some("sar".to_string()),
        Some("headphones".to_string()),
        Some("sar".to_string()),
    ];
    assert_eq!(
        defaults_to_restore(&snapshot, &switched, false),
        vec![(0, "speakers".to_string()), (2, "chat".to_string())]
    );
    // The user's choice to keep the SAR default disables all restores.
    assert!(defaults_to_restore(&snapshot, &switched, true).is_empty());
    assert!(defaults_switched_to(&switched, "sar"));
    assert!(!defaults_switched_to(&switched, "speakers"));
    assert!(!defaults_switched_to(&switched, ""));
}
