//! SPEC-37/38: the screen layout the user chose, per Linked PC and monitor arrangement.

use super::desk::{convert, fits, layout, Placed, Unit};
use super::input_logic::{preset_remote_origin, Edge};
use super::monitors::MonitorDisplay;
use super::prefs::{KvmPrefs, SavedLayout};
use super::protocol::Point;

const MAX_PER_PC: usize = 8;

/// Geometry only: Windows may renumber display device names after a restart. A desk
/// layout depends on the sizes too.
pub fn signature(monitors: &[MonitorDisplay], unit: Unit) -> String {
    let mut parts: Vec<String> = monitors
        .iter()
        .map(|m| {
            let size = match (unit, m.mm) {
                (Unit::Desk, Some([w, h])) => format!("@{w}x{h}"),
                _ => String::new(),
            };
            format!("{},{},{}x{}{size}", m.x, m.y, m.width, m.height)
        })
        .collect();
    parts.sort();
    parts.join("|")
}

/// Most recently used first; the units do not push each other out.
fn store(list: &mut Vec<SavedLayout>, entry: SavedLayout) {
    list.retain(|e| e.main != entry.main || e.peer != entry.peer);
    list.insert(0, entry);
    let mut kept = [0; 2];
    list.retain(|e| {
        let n = &mut kept[e.unit as usize];
        *n += 1;
        *n <= MAX_PER_PC
    });
}

/// Stores the layout the user chose, if it is a valid one. Automatic changes never call this.
pub fn remember(
    prefs: &mut KvmPrefs,
    peer_id: &str,
    main: &[MonitorDisplay],
    peer: &[MonitorDisplay],
    from: Placed,
    side: Edge,
) -> bool {
    // Without monitors on either side there is no seam, so nothing is stored. Judged in the
    // origin's own unit: converting would snap an invalid one into place.
    if !fits(main, peer, from) {
        return false;
    }
    let placed = convert(main, peer, from, side);
    let entry = SavedLayout {
        main: signature(main, placed.unit),
        peer: signature(peer, placed.unit),
        x: placed.origin.x,
        y: placed.origin.y,
        side,
        unit: placed.unit,
    };
    store(prefs.layouts.entry(peer_id.to_string()).or_default(), entry);
    true
}

impl Chosen {
    pub fn placed(&self) -> Placed {
        Placed {
            origin: self.origin,
            unit: self.unit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chosen {
    pub origin: Point,
    pub unit: Unit,
    pub side: Edge,
    /// The user's own layout, not the preset.
    pub saved: bool,
}

/// The saved layout for exactly these monitors if it is still valid, else the preset. While
/// the sizes are known and only a pixel entry fits, that one is converted and stored.
pub fn choose(
    prefs: &mut KvmPrefs,
    peer_id: &str,
    main: &[MonitorDisplay],
    peer: &[MonitorDisplay],
    preset_side: Edge,
) -> Chosen {
    let desk = layout(main, peer);
    let saved = |placed: Placed, side| Chosen {
        origin: placed.origin,
        unit: placed.unit,
        side,
        saved: true,
    };
    if let Some(list) = prefs.layouts.get_mut(peer_id) {
        // The entry of `unit` for these monitors, if it still fits them. A key with sizes
        // is a desk key even if an older build wrote the entry back without its unit.
        let find = |list: &[SavedLayout], unit: Unit| {
            let (main_sig, peer_sig) = (signature(main, unit), signature(peer, unit));
            let i = list.iter().position(|e| {
                e.main == main_sig && e.peer == peer_sig && (unit == Unit::Desk || e.unit == unit)
            })?;
            let origin = Point {
                x: list[i].x,
                y: list[i].y,
            };
            let placed = Placed { origin, unit };
            fits(main, peer, placed).then_some((i, placed))
        };
        if let Some((i, placed)) = find(list, desk.unit) {
            list[..=i].rotate_right(1);
            list[0].unit = placed.unit;
            return saved(placed, list[0].side);
        }
        if desk.unit == Unit::Desk {
            if let Some((i, pixels)) = find(list, Unit::Px) {
                let side = list[i].side;
                let placed = convert(main, peer, pixels, side);
                let entry = SavedLayout {
                    main: signature(main, placed.unit),
                    peer: signature(peer, placed.unit),
                    x: placed.origin.x,
                    y: placed.origin.y,
                    side,
                    unit: placed.unit,
                };
                store(list, entry);
                return saved(placed, side);
            }
        }
    }
    Chosen {
        origin: preset_remote_origin(&desk.main, &desk.linked, preset_side),
        unit: desk.unit,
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
            mm: None,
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
            px(CHOSEN),
            Edge::Bottom
        ));
    }

    fn px(origin: Point) -> Placed {
        Placed {
            origin,
            unit: Unit::Px,
        }
    }

    fn chosen(origin: Point, side: Edge, saved: bool) -> Chosen {
        Chosen {
            origin,
            unit: Unit::Px,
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
        assert_eq!(
            signature(&two, Unit::Px),
            "0,0,1920x1080|1920,-500,1080x1920"
        );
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
            assert!(!remember(
                &mut prefs,
                PC,
                &one,
                &one,
                px(origin),
                Edge::Right
            ));
        }
        assert!(!remember(
            &mut prefs,
            PC,
            &[],
            &one,
            px(PRESET),
            Edge::Right
        ));
        assert!(!remember(
            &mut prefs,
            PC,
            &one,
            &[],
            px(PRESET),
            Edge::Right
        ));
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
            assert!(remember(
                prefs,
                PC,
                &main(i),
                &peer,
                px(origin),
                Edge::Right
            ));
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
        assert!(remember(
            &mut prefs,
            PC,
            &one,
            &one,
            px(PRESET),
            Edge::Right
        ));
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
            px(origin),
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

#[cfg(test)]
mod desk_layout_tests {
    use super::*;

    const PC: &str = "peer";

    fn screen(height: i32, mm: Option<[i32; 2]>) -> Vec<MonitorDisplay> {
        vec![MonitorDisplay {
            id: "A".into(),
            device_name: "A".into(),
            x: 0,
            y: 0,
            width: 1920,
            height,
            is_primary: true,
            mm,
        }]
    }

    fn monitor() -> Vec<MonitorDisplay> {
        screen(1080, Some([530, 290]))
    }

    fn laptop() -> Vec<MonitorDisplay> {
        screen(1200, Some([302, 188]))
    }

    fn entry(main: &str, peer: &str, x: i32, y: i32, unit: Unit) -> SavedLayout {
        SavedLayout {
            main: main.into(),
            peer: peer.into(),
            x,
            y,
            side: Edge::Left,
            unit,
        }
    }

    /// As 1.4.0 stored it, and the same place on the desk.
    fn pixels() -> SavedLayout {
        entry("0,0,1920x1080", "0,0,1920x1200", -1920, 540, Unit::Px)
    }

    fn desk() -> SavedLayout {
        entry(
            "0,0,1920x1080@530x290",
            "0,0,1920x1200@302x188",
            -3020,
            1752,
            Unit::Desk,
        )
    }

    fn prefs(list: &[SavedLayout]) -> KvmPrefs {
        let mut prefs = KvmPrefs::default();
        prefs.layouts.insert(PC.into(), list.to_vec());
        prefs
    }

    fn chosen(x: i32, y: i32, unit: Unit, side: Edge, saved: bool) -> Chosen {
        Chosen {
            origin: Point { x, y },
            unit,
            side,
            saved,
        }
    }

    fn pick(prefs: &mut KvmPrefs, main: &[MonitorDisplay], peer: &[MonitorDisplay]) -> Chosen {
        choose(prefs, PC, main, peer, Edge::Right)
    }

    #[test]
    fn a_pixel_entry_is_converted_once_and_stays() {
        let mut p = prefs(&[pixels()]);
        let want = chosen(-3020, 1752, Unit::Desk, Edge::Left, true);
        assert_eq!(pick(&mut p, &monitor(), &laptop()), want);
        assert_eq!(p.layouts[PC], [desk(), pixels()]);
        assert_eq!(pick(&mut p, &monitor(), &laptop()), want);
        assert_eq!(p.layouts[PC], [desk(), pixels()]);
    }

    #[test]
    fn the_desk_entry_wins_over_the_pixel_entry_while_sizes_are_known() {
        let mut moved = desk();
        moved.y = 1000;
        let mut p = prefs(&[pixels(), moved]);
        assert_eq!(
            pick(&mut p, &monitor(), &laptop()),
            chosen(-3020, 1000, Unit::Desk, Edge::Left, true)
        );
    }

    #[test]
    fn a_size_that_goes_away_brings_the_pixel_entry_back() {
        let unsized_laptop = screen(1200, None);
        let mut p = prefs(&[desk(), pixels()]);
        assert_eq!(
            pick(&mut p, &monitor(), &unsized_laptop),
            chosen(-1920, 540, Unit::Px, Edge::Left, true)
        );
        let mut only_desk = prefs(&[desk()]);
        assert_eq!(
            pick(&mut only_desk, &monitor(), &unsized_laptop),
            chosen(1920, 0, Unit::Px, Edge::Right, false)
        );
    }

    #[test]
    fn without_an_entry_the_preset_lies_on_the_desk() {
        let mut p = KvmPrefs::default();
        assert_eq!(
            pick(&mut p, &monitor(), &laptop()),
            chosen(5300, 0, Unit::Desk, Edge::Right, false)
        );
        assert!(p.layouts.is_empty());
    }

    #[test]
    fn the_key_says_the_unit_even_after_an_older_build_dropped_the_field() {
        let mut stripped = desk();
        stripped.unit = Unit::Px;
        assert_eq!(
            pick(&mut prefs(&[stripped]), &monitor(), &laptop()),
            chosen(-3020, 1752, Unit::Desk, Edge::Left, true)
        );
        // A desk value under a pixel key is damaged.
        let mut wrong = pixels();
        wrong.unit = Unit::Desk;
        assert!(
            !pick(
                &mut prefs(&[wrong]),
                &screen(1080, None),
                &screen(1200, None)
            )
            .saved
        );
    }

    #[test]
    fn a_pixel_origin_is_stored_as_a_desk_entry_while_sizes_are_known() {
        let mut p = KvmPrefs::default();
        let px = Placed {
            origin: Point { x: -1920, y: 540 },
            unit: Unit::Px,
        };
        assert!(remember(&mut p, PC, &monitor(), &laptop(), px, Edge::Left));
        assert_eq!(p.layouts[PC], [desk()]);
        // What does not fit in its own unit is not stored, though it could be snapped.
        let gap = Placed {
            origin: Point { x: -1930, y: 540 },
            unit: Unit::Px,
        };
        assert!(!remember(
            &mut p,
            PC,
            &monitor(),
            &laptop(),
            gap,
            Edge::Left
        ));
    }

    #[test]
    fn desk_entries_do_not_push_the_pixel_entries_out() {
        let mut p = prefs(&[pixels()]);
        for height in 0..10 {
            let main = screen(1080 + height * 40, Some([530, 290 + height * 10]));
            let origin = Point { x: 5300, y: 0 };
            let placed = Placed {
                origin,
                unit: Unit::Desk,
            };
            assert!(remember(&mut p, PC, &main, &laptop(), placed, Edge::Right));
        }
        assert_eq!(p.layouts[PC].len(), 9);
        assert!(p.layouts[PC].contains(&pixels()));
    }
}
