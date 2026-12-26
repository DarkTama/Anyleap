//! SPEC-37/38: the screen layout the user chose, per Linked PC and monitor arrangement.

use super::input_logic::{is_valid_placement, preset_remote_origin, Edge};
use super::monitors::MonitorDisplay;
use super::prefs::{KvmPrefs, SavedLayout};
use super::protocol::Point;

const MAX_PER_PC: usize = 8;

/// Geometry only: Windows may renumber display device names after a restart.
pub fn signature(monitors: &[MonitorDisplay]) -> String {
    let mut parts: Vec<String> = monitors
        .iter()
        .map(|m| format!("{},{},{}x{}", m.x, m.y, m.width, m.height))
        .collect();
    parts.sort();
    parts.join("|")
}

/// Stores the layout the user chose, if it is a valid one. Automatic changes never call this.
pub fn remember(
    prefs: &mut KvmPrefs,
    peer_id: &str,
    main: &[MonitorDisplay],
    peer: &[MonitorDisplay],
    origin: Point,
    side: Edge,
) -> bool {
    // Without monitors on either side there is no seam, so nothing is stored.
    if !is_valid_placement(main, peer, origin) {
        return false;
    }
    let entry = SavedLayout {
        main: signature(main),
        peer: signature(peer),
        x: origin.x,
        y: origin.y,
        side,
    };
    // Per PC, most recently used first.
    let list = prefs.layouts.entry(peer_id.to_string()).or_default();
    list.retain(|e| e.main != entry.main || e.peer != entry.peer);
    list.insert(0, entry);
    list.truncate(MAX_PER_PC);
    true
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chosen {
    pub origin: Point,
    pub side: Edge,
    /// The user's own layout, not the preset.
    pub saved: bool,
}

/// The saved layout for exactly these monitors if it is still valid, else the preset.
pub fn choose(
    prefs: &mut KvmPrefs,
    peer_id: &str,
    main: &[MonitorDisplay],
    peer: &[MonitorDisplay],
    preset_side: Edge,
) -> Chosen {
    if let Some(list) = prefs.layouts.get_mut(peer_id) {
        let (main_sig, peer_sig) = (signature(main), signature(peer));
        let hit = list
            .iter()
            .position(|e| e.main == main_sig && e.peer == peer_sig);
        if let Some(i) = hit {
            let origin = Point {
                x: list[i].x,
                y: list[i].y,
            };
            if is_valid_placement(main, peer, origin) {
                list[..=i].rotate_right(1);
                return Chosen {
                    origin,
                    side: list[0].side,
                    saved: true,
                };
            }
        }
    }
    Chosen {
        origin: preset_remote_origin(main, peer, preset_side),
        side: preset_side,
        saved: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kvm::input_logic::{compute_seams, or_full_hd, primary_seam_side, Seam};

    fn rect(id: &str, x: i32, y: i32, width: i32, height: i32) -> MonitorDisplay {
        MonitorDisplay {
            id: id.into(),
            device_name: id.into(),
            x,
            y,
            width,
            height,
            is_primary: x == 0 && y == 0,
        }
    }

    fn mon(id: &str, width: i32) -> Vec<MonitorDisplay> {
        vec![rect(id, 0, 0, width, 1080)]
    }

    const PC: &str = "peer-real";
    const CHOSEN: Point = Point { x: 200, y: 1080 };
    const PRESET: Point = Point { x: 1920, y: 0 };

    /// The user dragged the other PC under this one.
    fn dragged(prefs: &mut KvmPrefs) {
        assert!(remember(
            prefs,
            PC,
            &mon("A", 1920),
            &mon("A", 1920),
            CHOSEN,
            Edge::Bottom
        ));
    }

    fn chosen(origin: Point, side: Edge, saved: bool) -> Chosen {
        Chosen {
            origin,
            side,
            saved,
        }
    }

    fn link(prefs: &mut KvmPrefs, id: &str, main: &[MonitorDisplay]) -> Chosen {
        choose(prefs, id, main, &mon("A", 1920), Edge::Right)
    }

    #[test]
    fn signature_is_the_geometry_only_and_sorted() {
        let two = [
            rect("B", 1920, -500, 1080, 1920),
            rect("A", 0, 0, 1920, 1080),
        ];
        assert_eq!(signature(&two), "0,0,1920x1080|1920,-500,1080x1920");
    }

    #[test]
    fn restores_the_dragged_origin_on_the_next_link() {
        let mut prefs = KvmPrefs::default();
        dragged(&mut prefs);
        assert_eq!(
            link(&mut prefs, PC, &mon("A", 1920)),
            chosen(CHOSEN, Edge::Bottom, true)
        );
    }

    #[test]
    fn does_not_share_a_layout_between_two_pcs() {
        let mut prefs = KvmPrefs::default();
        dragged(&mut prefs);
        assert_eq!(
            link(&mut prefs, "second-pc", &mon("A", 1920)),
            chosen(PRESET, Edge::Right, false)
        );
    }

    #[test]
    fn ignores_monitor_device_names() {
        let mut prefs = KvmPrefs::default();
        dragged(&mut prefs);
        let renamed = choose(
            &mut prefs,
            PC,
            &mon("Z", 1920),
            &mon("Y", 1920),
            Edge::Right,
        );
        assert_eq!(renamed, chosen(CHOSEN, Edge::Bottom, true));
    }

    #[test]
    fn uses_the_preset_and_keeps_the_entry_while_monitors_differ() {
        let mut prefs = KvmPrefs::default();
        dragged(&mut prefs);
        let before = prefs.clone();
        assert_eq!(
            link(&mut prefs, PC, &mon("A", 2560)),
            chosen(Point { x: 2560, y: 0 }, Edge::Right, false)
        );
        assert_eq!(prefs, before);
        // The old monitors come back.
        assert!(link(&mut prefs, PC, &mon("A", 1920)).saved);
    }

    #[test]
    fn falls_back_to_the_preset_for_stored_data_that_no_longer_fits() {
        for origin in [Point { x: 100, y: 0 }, Point { x: 9000, y: 9000 }] {
            let mut prefs = KvmPrefs::default();
            dragged(&mut prefs);
            let entry = &mut prefs.layouts.get_mut(PC).unwrap()[0];
            (entry.x, entry.y) = (origin.x, origin.y);
            assert_eq!(
                link(&mut prefs, PC, &mon("A", 1920)),
                chosen(PRESET, Edge::Right, false)
            );
        }
    }

    #[test]
    fn choosing_alone_stores_nothing() {
        let mut prefs = KvmPrefs::default();
        link(&mut prefs, PC, &mon("A", 1920));
        assert!(prefs.layouts.is_empty());
    }

    #[test]
    fn an_invalid_layout_is_never_stored() {
        let mut prefs = KvmPrefs::default();
        let one = mon("A", 1920);
        for origin in [Point { x: 100, y: 0 }, Point { x: 9000, y: 9000 }] {
            assert!(!remember(&mut prefs, PC, &one, &one, origin, Edge::Right));
        }
        assert!(!remember(&mut prefs, PC, &[], &one, PRESET, Edge::Right));
        assert!(!remember(&mut prefs, PC, &one, &[], PRESET, Edge::Right));
        assert!(prefs.layouts.is_empty());
    }

    #[test]
    fn keeps_at_most_8_per_pc_dropping_the_oldest_used() {
        let mut prefs = KvmPrefs::default();
        let main = |i: i32| mon("A", 1920 + i * 100);
        let peer = mon("A", 1920);
        let store = |prefs: &mut KvmPrefs, i: i32| {
            let origin = Point {
                x: 1920 + i * 100,
                y: 0,
            };
            assert!(remember(prefs, PC, &main(i), &peer, origin, Edge::Right));
        };
        for i in 0..8 {
            store(&mut prefs, i);
        }
        // Using the oldest makes the second oldest the one to go.
        assert!(link(&mut prefs, PC, &main(0)).saved);
        store(&mut prefs, 8);
        assert_eq!(prefs.layouts[PC].len(), 8);
        assert!(link(&mut prefs, PC, &main(0)).saved);
        assert!(!link(&mut prefs, PC, &main(1)).saved);
    }

    #[test]
    fn a_new_choice_for_the_same_monitors_replaces_the_old_one() {
        let mut prefs = KvmPrefs::default();
        dragged(&mut prefs);
        let one = mon("A", 1920);
        assert!(remember(&mut prefs, PC, &one, &one, PRESET, Edge::Right));
        assert_eq!(prefs.layouts[PC].len(), 1);
        assert_eq!(
            link(&mut prefs, PC, &one),
            chosen(PRESET, Edge::Right, true)
        );
    }

    #[test]
    fn keeps_a_negative_origin_beside_a_portrait_monitor() {
        let main = [
            rect("A", 0, 0, 1920, 1080),
            rect("B", 1920, -500, 1080, 1920),
        ];
        let linked = [rect("L", 0, 0, 1920, 1200)];
        let origin = Point { x: -1920, y: -700 };
        let mut prefs = KvmPrefs::default();
        assert!(remember(
            &mut prefs,
            "tall",
            &main,
            &linked,
            origin,
            Edge::Left
        ));
        assert_eq!(
            choose(&mut prefs, "tall", &main, &linked, Edge::Right),
            chosen(origin, Edge::Left, true)
        );
        let seams = |x, y| {
            compute_seams(&main, &linked, Point { x, y })
                .into_iter()
                .map(|s: Seam| (s.main_monitor_id, s.side, s.start, s.end))
                .collect::<Vec<_>>()
        };
        assert_eq!(seams(-1920, -700), [("A".into(), Edge::Left, 0, 500)]);
        assert_eq!(seams(3000, -500), [("B".into(), Edge::Right, -500, 700)]);
        assert_eq!(
            seams(0, -1200),
            [
                ("A".into(), Edge::Top, 0, 1920),
                ("B".into(), Edge::Left, -500, 0)
            ]
        );
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        name: String,
        main: Vec<MonitorDisplay>,
        peer: Vec<MonitorDisplay>,
        side: Edge,
        origin: Point,
        primary_side: Edge,
    }

    #[test]
    fn preset_matches_the_window() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../tests/fixtures/kvm_layout_cases.json"))
                .unwrap();
        assert!(cases.len() >= 14);
        let mut wrong = Vec::new();
        for c in cases {
            let origin = preset_remote_origin(&c.main, &c.peer, c.side);
            let side = primary_seam_side(
                &compute_seams(&or_full_hd(&c.main), &or_full_hd(&c.peer), origin),
                c.side,
            );
            if (origin, side) != (c.origin, c.primary_side) {
                wrong.push(format!(
                    "{}: {origin:?} {side:?}, the window has {:?} {:?}",
                    c.name, c.origin, c.primary_side
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
