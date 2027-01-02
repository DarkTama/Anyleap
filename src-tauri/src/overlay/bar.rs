//! The transfer bar: its rows and its notice (SPEC-38 Part C). Pure; the time is passed
//! in, in milliseconds. File names and notice texts are never logged.
use serde::{Deserialize, Serialize};

const COMPLETED_LINGER_MS: u64 = 1500;
const SAVED_LINGER_MS: u64 = 4500;
const NOTICE_LINGER_MS: u64 = 4000;
const AWAITING_FETCH_TTL_MS: u64 = 10 * 60 * 1000;
const STALE_DRAG_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    AwaitingFetch,
    Active,
    Done,
    Failed,
    Cancelled,
}

/// Payload of `kvm-transfer-progress`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub pct: f64,
    pub state: Option<Status>,
    pub size_bytes: Option<u64>,
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub pct: u8,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
    #[serde(skip)]
    pub expires_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConditionKind {
    Secure,
    Keyguard,
    FlexSecure,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Condition {
    pub serial: String,
    pub kind: ConditionKind,
}

/// Payload of `kvm-continuity-notice`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticeRequest {
    pub text: String,
    pub min_duration_ms: Option<f64>,
    pub condition: Option<Condition>,
}

/// Payload of `secure-state`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecureState {
    pub serial: String,
    pub secure_focused: bool,
    pub keyguard_showing: bool,
    pub focused_display_id: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notice {
    pub id: String,
    pub text: String,
    #[serde(skip)]
    pub expires_at: u64,
    /// While set, the notice stays past its time.
    #[serde(skip)]
    pub condition: Option<Condition>,
}

/// What the window shows, and what it takes to take it away again.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Bar {
    pub transfers: Vec<Item>,
    pub notice: Option<Notice>,
}

impl Bar {
    pub fn is_empty(&self) -> bool {
        self.transfers.is_empty() && self.notice.is_none()
    }

    pub fn progress(&mut self, p: Progress, now: u64) {
        let pct = p.pct.round().clamp(0.0, 100.0) as u8;
        let status = p.state.unwrap_or(if pct >= 100 {
            Status::Done
        } else {
            Status::Active
        });
        let pct = match status {
            Status::AwaitingFetch => 0,
            Status::Done => 100,
            _ => pct,
        };
        let at = self.transfers.iter().position(|t| t.id == p.id);
        let old = at.map(|i| &self.transfers[i]);
        let size_bytes = p.size_bytes.or_else(|| old?.size_bytes);
        let saved_path = p
            .saved_path
            .filter(|s| !s.trim().is_empty())
            .or_else(|| old.filter(|_| status == Status::Done)?.saved_path.clone());
        let linger = match status {
            Status::Done if saved_path.is_some() => Some(SAVED_LINGER_MS),
            Status::Done => Some(COMPLETED_LINGER_MS),
            Status::Failed | Status::Cancelled => Some(NOTICE_LINGER_MS),
            Status::AwaitingFetch => Some(AWAITING_FETCH_TTL_MS),
            // A drag that reached the end and then says nothing more.
            Status::Active => (p.kind == "drag" && pct >= 100).then_some(STALE_DRAG_MS),
        };
        let item = Item {
            id: p.id,
            kind: p.kind,
            name: p.name,
            pct,
            status,
            size_bytes,
            saved_path,
            expires_at: linger.map(|ms| now + ms),
        };
        match at {
            Some(i) => self.transfers[i] = item,
            None => self.transfers.push(item),
        }
    }

    pub fn set_notice(&mut self, request: NoticeRequest, now: u64) {
        let text = request.text.trim();
        if text.is_empty() {
            return;
        }
        let duration = request
            .min_duration_ms
            .filter(|ms| *ms > 0.0)
            .map_or(NOTICE_LINGER_MS, |ms| ms as u64);
        self.notice = Some(Notice {
            id: format!("notice-{now}"),
            text: text.to_string(),
            expires_at: now + duration,
            condition: request.condition,
        });
    }

    fn clear_condition(&mut self, matches: impl FnOnce(&Condition) -> bool) {
        if let Some(notice) = &mut self.notice {
            if notice.condition.as_ref().is_some_and(matches) {
                notice.condition = None;
            }
        }
    }

    pub fn secure_state(&mut self, state: &SecureState) {
        let elsewhere = state.focused_display_id.is_some_and(|d| d != 0);
        self.clear_condition(|c| {
            c.serial == state.serial
                && match c.kind {
                    ConditionKind::Secure => !state.secure_focused || elsewhere,
                    ConditionKind::Keyguard => !state.keyguard_showing,
                    ConditionKind::FlexSecure => !state.secure_focused || !elsewhere,
                }
        });
    }

    pub fn session_exited(&mut self, serial: &str) {
        self.clear_condition(|c| c.serial == serial);
    }

    pub fn dismiss_transfer(&mut self, id: &str) {
        self.transfers.retain(|t| t.id != id);
    }

    /// `id` is the notice the user saw: a newer one stays.
    pub fn dismiss_notice(&mut self, id: &str) {
        if self.notice.as_ref().is_some_and(|n| n.id == id) {
            self.notice = None;
        }
    }

    pub fn expire(&mut self, now: u64) {
        self.transfers
            .retain(|t| t.expires_at.is_none_or(|at| at > now));
        if self
            .notice
            .as_ref()
            .is_some_and(|n| n.condition.is_none() && n.expires_at <= now)
        {
            self.notice = None;
        }
    }

    /// When [`Bar::expire`] next has something to do.
    pub fn next_deadline(&self) -> Option<u64> {
        let notice = self.notice.as_ref().filter(|n| n.condition.is_none());
        self.transfers
            .iter()
            .filter_map(|t| t.expires_at)
            .chain(notice.map(|n| n.expires_at))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, kind: &str, pct: f64, state: Option<Status>) -> Progress {
        Progress {
            id: id.into(),
            kind: kind.into(),
            name: format!("{id}.bin"),
            pct,
            state,
            ..Default::default()
        }
    }

    fn notice(text: &str) -> NoticeRequest {
        NoticeRequest {
            text: text.into(),
            ..Default::default()
        }
    }

    fn secure(serial: &str, kind: ConditionKind) -> NoticeRequest {
        NoticeRequest {
            text: "Secure".into(),
            min_duration_ms: Some(6000.0),
            condition: Some(Condition {
                serial: serial.into(),
                kind,
            }),
        }
    }

    fn state(focused: bool, keyguard: bool, display: Option<u32>) -> SecureState {
        SecureState {
            serial: "DEV1".into(),
            secure_focused: focused,
            keyguard_showing: keyguard,
            focused_display_id: display,
        }
    }

    fn ids(bar: &Bar) -> Vec<&str> {
        bar.transfers.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn progress_updates_the_row_in_place() {
        let mut bar = Bar::default();
        bar.progress(row("t1", "clip", 25.0, None), 1000);
        bar.progress(row("t1", "clip", 74.6, None), 2000);
        assert_eq!(ids(&bar), ["t1"]);
        let t = &bar.transfers[0];
        assert_eq!((t.pct, t.status, t.expires_at), (75, Status::Active, None));
    }

    #[test]
    fn a_finished_row_stays_for_a_moment() {
        let mut bar = Bar::default();
        bar.progress(row("t1", "open", 120.0, Some(Status::Done)), 2500);
        bar.progress(row("t2", "clip", 100.0, None), 2500);
        assert_eq!(ids(&bar), ["t1", "t2"]);
        for t in &bar.transfers {
            assert_eq!((t.pct, t.status), (100, Status::Done));
            assert_eq!(t.expires_at, Some(2500 + 1500));
        }
    }

    #[test]
    fn a_large_file_waits_then_runs_then_is_cancelled() {
        let mut bar = Bar::default();
        let mut offer = row("o", "clip", 40.0, Some(Status::AwaitingFetch));
        offer.size_bytes = Some(256 * 1024 * 1024);
        bar.progress(offer, 1000);
        let t = &bar.transfers[0];
        assert_eq!((t.pct, t.expires_at), (0, Some(1000 + 600_000)));

        bar.progress(row("o", "clip", 25.0, Some(Status::Active)), 2000);
        let t = &bar.transfers[0];
        assert_eq!(t.size_bytes, Some(256 * 1024 * 1024));
        assert_eq!((t.pct, t.expires_at), (25, None));

        bar.progress(row("o", "clip", 25.0, Some(Status::Cancelled)), 3000);
        bar.progress(row("f", "drag", 40.0, Some(Status::Failed)), 3500);
        assert_eq!(bar.transfers[0].expires_at, Some(7000));
        assert_eq!(bar.transfers[1].expires_at, Some(7500));
        bar.expire(7000);
        assert_eq!(ids(&bar), ["f"]);
    }

    #[test]
    fn finished_rows_and_notices_expire_and_running_rows_stay() {
        let mut bar = Bar::default();
        bar.progress(row("active", "drag", 30.0, None), 1000);
        bar.progress(row("done", "clip", 100.0, None), 1000);
        bar.set_notice(notice("Transfer failed: disk full"), 1000);
        assert_eq!(bar.next_deadline(), Some(2500));
        bar.expire(2499);
        assert_eq!(bar.transfers.len(), 2);
        bar.expire(2500);
        assert_eq!(ids(&bar), ["active"]);
        assert_eq!(bar.next_deadline(), Some(5000));
        bar.expire(5000);
        assert_eq!(ids(&bar), ["active"]);
        assert!(bar.notice.is_none());
        assert_eq!(bar.next_deadline(), None);
    }

    #[test]
    fn rows_and_notices_can_be_dismissed() {
        let mut bar = Bar::default();
        bar.progress(row("t1", "clip", 50.0, None), 1000);
        bar.set_notice(notice("Warning"), 1000);
        assert_eq!(ids(&bar), ["t1"]);
        assert!(bar.notice.is_some());
        bar.dismiss_transfer("t1");
        assert!(bar.transfers.is_empty());
        bar.dismiss_notice("notice-1000");
        assert!(bar.is_empty());
    }

    #[test]
    fn dismissing_an_older_notice_keeps_the_newer_one() {
        let mut bar = Bar::default();
        bar.set_notice(notice("first"), 1000);
        bar.set_notice(notice("second"), 1200);
        bar.dismiss_notice("notice-1000");
        assert_eq!(bar.notice.unwrap().text, "second");
    }

    #[test]
    fn drag_rows_end_by_state_and_a_stuck_one_after_15s() {
        let mut bar = Bar::default();
        bar.progress(row("d", "drag", 100.0, Some(Status::Done)), 1000);
        bar.progress(row("f", "drag", 60.0, Some(Status::Failed)), 1000);
        bar.progress(row("c", "drag", 20.0, Some(Status::Cancelled)), 1000);
        bar.expire(2500);
        assert_eq!(ids(&bar), ["f", "c"]);
        bar.expire(5000);
        assert!(bar.is_empty());

        bar.progress(row("s", "drag", 100.0, Some(Status::Active)), 5000);
        assert_eq!(bar.transfers[0].expires_at, Some(20_000));
        bar.expire(19_999);
        bar.progress(row("s", "drag", 100.0, Some(Status::Active)), 19_999);
        bar.expire(20_000);
        assert_eq!(ids(&bar), ["s"]);
        bar.expire(34_999);
        assert!(bar.is_empty());
    }

    #[test]
    fn a_saved_file_stays_longer_and_keeps_its_path() {
        let mut bar = Bar::default();
        let mut p = row("f1", "file", 100.0, Some(Status::Done));
        p.saved_path = Some(r"D:\Incoming\movie.mkv".into());
        bar.progress(p, 2000);
        bar.progress(row("f1", "file", 100.0, Some(Status::Done)), 2000);
        let t = &bar.transfers[0];
        assert_eq!(t.saved_path.as_deref(), Some(r"D:\Incoming\movie.mkv"));
        assert_eq!(t.expires_at, Some(2000 + 4500));
        bar.expire(6499);
        assert_eq!(ids(&bar), ["f1"]);
        bar.expire(6500);
        assert!(bar.is_empty());
    }

    #[test]
    fn the_same_text_shows_again_with_a_fresh_id() {
        let mut bar = Bar::default();
        bar.set_notice(notice("  Input blocked  "), 1000);
        bar.expire(5001);
        assert!(bar.notice.is_none());
        bar.set_notice(notice("Input blocked"), 57_000);
        bar.set_notice(notice("   "), 57_100);
        let n = bar.notice.unwrap();
        assert_eq!(
            (n.id.as_str(), n.text.as_str()),
            ("notice-57000", "Input blocked")
        );
        assert_eq!(n.expires_at, 61_000);
    }

    #[test]
    fn a_secure_notice_stays_6s_also_when_its_condition_clears_early() {
        let mut bar = Bar::default();
        bar.set_notice(secure("DEV1", ConditionKind::Secure), 1000);
        bar.secure_state(&state(false, false, Some(0)));
        bar.expire(6999);
        assert!(bar.notice.is_some());
        bar.expire(7000);
        assert!(bar.notice.is_none());
    }

    #[test]
    fn a_secure_notice_stays_while_its_condition_holds() {
        let mut bar = Bar::default();
        bar.set_notice(secure("DEV1", ConditionKind::FlexSecure), 1000);
        bar.expire(16_000);
        assert!(bar.notice.is_some());
        // No deadline that has passed, or the owner task would spin.
        assert_eq!(bar.next_deadline(), None);
        bar.secure_state(&state(true, false, Some(0)));
        bar.expire(16_000);
        assert!(bar.notice.is_none());
    }

    #[test]
    fn what_clears_each_condition() {
        use ConditionKind::{FlexSecure, Keyguard, Secure};
        let cases = [
            (Secure, state(false, false, Some(0)), true),
            (Secure, state(true, false, Some(2)), true),
            (Secure, state(true, false, Some(0)), false),
            (Secure, state(true, false, None), false),
            (Keyguard, state(false, true, Some(0)), false),
            (Keyguard, state(false, false, Some(0)), true),
            (FlexSecure, state(true, false, Some(2)), false),
            (FlexSecure, state(true, false, Some(0)), true),
            (FlexSecure, state(true, false, None), true),
            (FlexSecure, state(false, false, Some(2)), true),
        ];
        for (kind, now, clears) in cases {
            let mut bar = Bar::default();
            bar.set_notice(secure("DEV1", kind), 0);
            bar.secure_state(&now);
            bar.expire(6000);
            assert_eq!(bar.notice.is_none(), clears, "{kind:?} {now:?}");
        }
    }

    #[test]
    fn another_phone_clears_nothing_and_a_session_end_clears_its_own() {
        let mut bar = Bar::default();
        bar.set_notice(secure("DEV2", ConditionKind::Secure), 0);
        bar.secure_state(&state(false, false, Some(0)));
        bar.session_exited("DEV1");
        bar.expire(6000);
        assert!(bar.notice.is_some());
        bar.session_exited("DEV2");
        bar.expire(6000);
        assert!(bar.notice.is_none());
    }

    /// A field renamed by a sender would drop its events without a word.
    #[test]
    fn the_types_the_senders_serialize_are_understood() {
        use crate::secure_watch::{NoticeCondition, NoticeConditionKind, SecureStatePayload};
        let sent = SecureStatePayload {
            serial: "s".into(),
            secure_focused: true,
            keyguard_showing: true,
            focused_display_id: Some(3),
        };
        let got: SecureState = serde_json::from_value(serde_json::to_value(sent).unwrap()).unwrap();
        assert_eq!(
            (
                got.secure_focused,
                got.keyguard_showing,
                got.focused_display_id
            ),
            (true, true, Some(3))
        );
        for (sent, kind) in [
            (NoticeConditionKind::Secure, ConditionKind::Secure),
            (NoticeConditionKind::Keyguard, ConditionKind::Keyguard),
            (NoticeConditionKind::FlexSecure, ConditionKind::FlexSecure),
        ] {
            let sent = NoticeCondition {
                serial: "s".into(),
                kind: sent,
            };
            let got: Condition =
                serde_json::from_value(serde_json::to_value(sent).unwrap()).unwrap();
            assert_eq!(got.kind, kind);
        }
    }

    #[test]
    fn the_payloads_as_they_are_sent() {
        let p: Progress = serde_json::from_str(
            r#"{"id":"a","kind":"file","name":"n","pct":5,"state":"awaiting_fetch","sizeBytes":9,"savedPath":"p"}"#,
        )
        .unwrap();
        assert_eq!(
            (p.state, p.size_bytes),
            (Some(Status::AwaitingFetch), Some(9))
        );
        let n: NoticeRequest = serde_json::from_str(
            r#"{"text":"t","minDurationMs":8000,"condition":{"serial":"s","kind":"flex-secure"}}"#,
        )
        .unwrap();
        assert_eq!(n.condition.unwrap().kind, ConditionKind::FlexSecure);
        serde_json::from_str::<NoticeRequest>(r#"{"text":"t","condition":null}"#).unwrap();

        let mut bar = Bar::default();
        bar.progress(row("a", "clip", 50.0, None), 0);
        bar.set_notice(secure("s", ConditionKind::Secure), 0);
        assert_eq!(
            serde_json::to_value(&bar).unwrap(),
            serde_json::json!({
                "transfers": [{"id":"a","kind":"clip","name":"a.bin","pct":50,"status":"active"}],
                "notice": {"id":"notice-0","text":"Secure"},
            })
        );
    }
}
