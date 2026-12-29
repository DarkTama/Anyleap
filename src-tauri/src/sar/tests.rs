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
