//! The cursor badge, the administrator notice and where the small windows go
//! (SPEC-38 Part C). Pure; the time is passed in, in milliseconds.

const BADGE_MS: u64 = 1800;
const NOTICE_MS: u64 = 4000;
const HUD_MARGIN: f64 = 16.0;
const BAR_MARGIN: f64 = 24.0;

pub const BADGE_SIZE: (f64, f64) = (200.0, 36.0);
pub const NOTICE_SIZE: (f64, f64) = (460.0, 44.0);
pub const BAR_SIZE: (f64, f64) = (340.0, 40.0);

/// What decides whether the badge shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    /// The setting `indicatorHud`.
    pub on: bool,
    pub corner: String,
    pub linked: bool,
    /// This PC has an edge that leads to the other one.
    pub controller: bool,
    pub trapped: bool,
    pub receiver_entered: bool,
}

/// The HUD window that should exist. A new `seq` replaces the window.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Badge { seq: u64 },
    Notice(String),
}

#[derive(Default)]
pub struct Hud {
    facts: Facts,
    notice: Option<(String, u64)>,
    badge_until: Option<u64>,
    seq: u64,
}

fn active(f: &Facts) -> bool {
    f.on && f.linked && (f.receiver_entered || (f.controller && !f.trapped))
}

impl Hud {
    pub fn facts(&self) -> &Facts {
        &self.facts
    }

    pub fn update(&mut self, facts: Facts, now: u64) {
        let trigger = !active(&self.facts) || self.facts.corner != facts.corner;
        self.facts = facts;
        if !active(&self.facts) {
            self.badge_until = None;
        } else if trigger && self.notice.is_none() {
            self.badge_until = Some(now + BADGE_MS);
            self.seq += 1;
        }
    }

    pub fn cursor_enter(&mut self, now: u64) {
        let mut facts = self.facts.clone();
        if facts.controller {
            facts.trapped = true;
        } else {
            facts.receiver_entered = true;
        }
        self.update(facts, now);
    }

    pub fn cursor_return(&mut self, now: u64) {
        let mut facts = self.facts.clone();
        facts.trapped = false;
        facts.receiver_entered = false;
        self.update(facts, now);
    }

    pub fn blocked(&mut self, linked_name: &str, now: u64) {
        let words = format!("Can't move to {linked_name} while an administrator window is focused");
        self.notice = Some((words, now + NOTICE_MS));
        self.badge_until = None;
    }

    pub fn expire(&mut self, now: u64) {
        if self.notice.as_ref().is_some_and(|n| n.1 <= now) {
            self.notice = None;
        }
        if self.badge_until.is_some_and(|at| at <= now) {
            self.badge_until = None;
        }
    }

    pub fn next_deadline(&self) -> Option<u64> {
        self.notice.as_ref().map(|n| n.1).or(self.badge_until)
    }

    pub fn wanted(&self) -> Option<Kind> {
        match &self.notice {
            Some((words, _)) => Some(Kind::Notice(words.clone())),
            None => self.badge_until.map(|_| Kind::Badge { seq: self.seq }),
        }
    }
}

/// The page of the administrator notice, its words in the address.
pub fn notice_url(words: &str) -> String {
    let mut url = tauri::Url::parse("http://x/index.html").expect("a fixed address");
    url.query_pairs_mut()
        .append_pair("kvm_hud", "1")
        .append_pair("notice", words);
    format!("index.html?{}", url.query().unwrap_or_default())
}

/// An area of the screen in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A work area, given in physical pixels, at `scale`.
pub fn logical(position: (i32, i32), size: (u32, u32), scale: f64) -> Area {
    Area {
        x: f64::from(position.0) / scale,
        y: f64::from(position.1) / scale,
        width: f64::from(size.0) / scale,
        height: f64::from(size.1) / scale,
    }
}

pub fn hud_position(work: Area, corner: &str, size: (f64, f64)) -> (f64, f64) {
    let x = if corner.ends_with("right") {
        (work.width - size.0 - HUD_MARGIN).max(HUD_MARGIN)
    } else {
        HUD_MARGIN
    };
    let y = if corner.starts_with("bottom") {
        (work.height - size.1 - HUD_MARGIN).max(HUD_MARGIN)
    } else {
        HUD_MARGIN
    };
    ((work.x + x).round(), (work.y + y).round())
}

pub fn bar_position(work: Area, size: (f64, f64)) -> (f64, f64) {
    let x = ((work.width - size.0) / 2.0).max(0.0);
    let y = (work.height - size.1 - BAR_MARGIN).max(0.0);
    ((work.x + x).round(), (work.y + y).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A linked controller with the cursor here.
    fn here() -> Facts {
        Facts {
            on: true,
            corner: "top-right".into(),
            linked: true,
            controller: true,
            trapped: false,
            receiver_entered: false,
        }
    }

    fn badge(hud: &Hud) -> bool {
        matches!(hud.wanted(), Some(Kind::Badge { .. }))
    }

    #[test]
    fn truth_table() {
        for bits in 0..32u8 {
            let bit = |n: u8| bits & (1 << n) != 0;
            let facts = Facts {
                on: bit(0),
                corner: "top-right".into(),
                linked: bit(1),
                controller: bit(2),
                trapped: bit(3),
                receiver_entered: bit(4),
            };
            let owns = bit(4) || (bit(2) && !bit(3));
            let mut hud = Hud::default();
            hud.update(facts.clone(), 0);
            assert_eq!(badge(&hud), bit(0) && bit(1) && owns, "{facts:?}");
        }
    }

    #[test]
    fn the_badge_shows_for_1800_ms_and_not_again_without_a_change() {
        let mut hud = Hud::default();
        hud.update(here(), 1000);
        assert_eq!(hud.next_deadline(), Some(2800));
        hud.expire(2799);
        assert!(badge(&hud));
        hud.expire(2800);
        assert_eq!(hud.wanted(), None);
        hud.update(here(), 3000);
        assert_eq!(hud.wanted(), None);
    }

    #[test]
    fn a_new_corner_or_switching_on_shows_it_anew() {
        let mut hud = Hud::default();
        hud.update(here(), 0);
        let first = hud.wanted();
        let mut moved = here();
        moved.corner = "bottom-left".into();
        hud.update(moved.clone(), 100);
        assert!(badge(&hud));
        assert_ne!(hud.wanted(), first);

        let mut off = moved.clone();
        off.on = false;
        hud.update(off, 200);
        assert_eq!(hud.wanted(), None);
        hud.update(moved, 300);
        assert!(badge(&hud));
    }

    #[test]
    fn the_cursor_leaving_closes_it_at_once_and_coming_back_shows_it() {
        let mut hud = Hud::default();
        hud.update(here(), 0);
        hud.cursor_enter(100);
        assert!(hud.facts().trapped);
        assert_eq!(hud.wanted(), None);
        hud.cursor_return(200);
        assert!(badge(&hud));
    }

    #[test]
    fn on_the_linked_pc_entering_shows_it() {
        let mut hud = Hud::default();
        let mut facts = here();
        facts.controller = false;
        hud.update(facts, 0);
        assert_eq!(hud.wanted(), None);
        hud.cursor_enter(100);
        assert!(hud.facts().receiver_entered);
        assert!(badge(&hud));
        hud.cursor_return(200);
        assert_eq!(hud.wanted(), None);
    }

    #[test]
    fn the_notice_wins_over_the_badge_and_its_timer() {
        let words = "Can't move to Laptop while an administrator window is focused";
        let mut hud = Hud::default();
        hud.update(here(), 0);
        hud.blocked("Laptop", 1000);
        assert_eq!(hud.wanted(), Some(Kind::Notice(words.into())));
        // The badge's end does not take the notice with it.
        hud.expire(1800);
        assert_eq!(hud.wanted(), Some(Kind::Notice(words.into())));
        // What would show the badge is ignored meanwhile, and leaving keeps the notice.
        hud.cursor_enter(2000);
        hud.cursor_return(2100);
        assert_eq!(hud.wanted(), Some(Kind::Notice(words.into())));
        // Blocked again: 4 s from now.
        hud.blocked("Laptop", 3000);
        hud.expire(6999);
        assert!(hud.wanted().is_some());
        hud.expire(7000);
        // The cursor is here, and nothing changed: no badge.
        assert_eq!(hud.wanted(), None);
        assert_eq!(hud.next_deadline(), None);
    }

    #[test]
    fn the_notice_shows_also_with_the_badge_switched_off() {
        let mut hud = Hud::default();
        hud.blocked("Linked PC", 0);
        assert!(matches!(hud.wanted(), Some(Kind::Notice(_))));
    }

    #[test]
    fn the_notice_words_come_through_the_address() {
        let url = notice_url("Can't move to A&B #1 = 100%");
        let parsed = tauri::Url::parse("http://x/").unwrap().join(&url).unwrap();
        let pairs: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
        assert_eq!(parsed.path(), "/index.html");
        assert_eq!(pairs[0], ("kvm_hud".into(), "1".into()));
        assert_eq!(
            pairs[1],
            ("notice".into(), "Can't move to A&B #1 = 100%".into())
        );
    }

    #[test]
    fn places_at_100_and_125_percent() {
        // A 1080p screen with a 40 px taskbar.
        let work = logical((0, 0), (1920, 1040), 1.0);
        assert_eq!(hud_position(work, "top-left", BADGE_SIZE), (16.0, 16.0));
        assert_eq!(hud_position(work, "top-right", BADGE_SIZE), (1704.0, 16.0));
        assert_eq!(hud_position(work, "bottom-left", BADGE_SIZE), (16.0, 988.0));
        assert_eq!(
            hud_position(work, "bottom-right", NOTICE_SIZE),
            (1444.0, 980.0)
        );
        assert_eq!(bar_position(work, BAR_SIZE), (790.0, 976.0));

        let work = logical((0, 0), (1920, 1030), 1.25);
        assert_eq!((work.width, work.height), (1536.0, 824.0));
        assert_eq!(
            hud_position(work, "bottom-right", BADGE_SIZE),
            (1320.0, 772.0)
        );
        assert_eq!(bar_position(work, BAR_SIZE), (598.0, 760.0));
    }

    #[test]
    fn places_in_a_work_area_that_does_not_start_at_0_0() {
        // Taskbar on the left and on top.
        let work = logical((60, 50), (1860, 1030), 1.25);
        assert_eq!((work.x, work.y), (48.0, 40.0));
        assert_eq!(hud_position(work, "top-left", BADGE_SIZE), (64.0, 56.0));
        assert_eq!(
            hud_position(work, "bottom-right", BADGE_SIZE),
            (1320.0, 812.0)
        );
        assert_eq!(bar_position(work, BAR_SIZE), (622.0, 800.0));
    }
}
