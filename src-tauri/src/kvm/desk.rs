//! SPEC-40: the monitors of both PCs at their real size.

use super::input_logic::{
    along_edge, compute_seams, is_valid_placement, preset_remote_origin, rects_overlap,
    snap_remote_origin, union_rect, Edge,
};
use super::monitors::{plausible, MonitorDisplay};
use super::protocol::{Point, ScreenRect};

/// What the rectangles of a layout, and an origin between them, are measured in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Px,
    /// Tenths of a millimetre.
    Desk,
}

impl Unit {
    pub fn is_px(&self) -> bool {
        *self == Unit::Px
    }
}

/// An origin of the Linked PC together with what it is measured in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub origin: Point,
    pub unit: Unit,
}

/// The rectangles an origin of `unit` lies between; none for a desk origin without a desk
/// layout.
pub fn rects(
    main: &[MonitorDisplay],
    linked: &[MonitorDisplay],
    unit: Unit,
) -> Option<(Vec<MonitorDisplay>, Vec<MonitorDisplay>)> {
    if unit == Unit::Px {
        return Some((main.to_vec(), linked.to_vec()));
    }
    let desk = layout(main, linked);
    (desk.unit == Unit::Desk).then_some((desk.main, desk.linked))
}

/// Whether `placed` is a valid placement, judged in its own unit.
pub fn fits(main: &[MonitorDisplay], linked: &[MonitorDisplay], placed: Placed) -> bool {
    rects(main, linked, placed.unit)
        .is_some_and(|(main, linked)| is_valid_placement(&main, &linked, placed.origin))
}

/// `from` in the unit of `layout(main, linked)`; unchanged when it is in that unit already,
/// or while a PC has not reported its monitors. `side` is for the preset.
pub fn convert(
    main: &[MonitorDisplay],
    linked: &[MonitorDisplay],
    from: Placed,
    side: Edge,
) -> Placed {
    if main.is_empty() || linked.is_empty() {
        return from;
    }
    let to = layout(main, linked);
    if to.unit == from.unit {
        return from;
    }
    let origin = match to.unit {
        Unit::Desk => carried((main, linked), (&to.main, &to.linked), from.origin, side),
        // The sizes are gone, and with them what the origin was measured between.
        Unit::Px => preset_remote_origin(main, linked, side),
    };
    Placed {
        origin,
        unit: to.unit,
    }
}

/// The pixel origin of a desk origin; `None` without a desk layout.
pub fn to_pixels(
    main: &[MonitorDisplay],
    linked: &[MonitorDisplay],
    origin: Point,
    side: Edge,
) -> Option<Point> {
    let desk = layout(main, linked);
    (desk.unit == Unit::Desk)
        .then(|| carried((&desk.main, &desk.linked), (main, linked), origin, side))
}

type Screens<'a> = (&'a [MonitorDisplay], &'a [MonitorDisplay]);

/// An origin between the rectangles `from`, between the rectangles `to` of the same
/// monitors: the middle of the longest seam is one point on each screen edge, and the two
/// meet again on the same side. Else the nearest valid place, else the preset.
fn carried(from: Screens, to: Screens, origin: Point, side: Edge) -> Point {
    let seams = compute_seams(from.0, from.1, origin);
    // The first of equally long ones, as `primary_seam_side` takes it.
    let Some(seam) = seams.iter().rev().max_by_key(|s| s.end - s.start) else {
        return preset_remote_origin(to.0, to.1, side);
    };
    let find = |monitors: &[MonitorDisplay], id: &str| {
        monitors
            .iter()
            .position(|m| m.effective_id() == id)
            .expect("a seam's monitor")
    };
    let i = find(from.0, &seam.main_monitor_id);
    let j = find(from.1, &seam.linked_monitor_id);
    let along = |m: &MonitorDisplay| {
        let (first, len) = along_edge(m, seam.side);
        (f64::from(first), f64::from(len))
    };
    let sideways = matches!(seam.side, Edge::Left | Edge::Right);
    let shift = f64::from(if sideways { origin.y } else { origin.x });
    let middle = f64::from(seam.start + seam.end) / 2.0;
    let carry = |at: f64, from: &MonitorDisplay, to: &MonitorDisplay| {
        let ((from_first, from_len), (to_first, to_len)) = (along(from), along(to));
        to_first + (at - from_first) / from_len * to_len
    };
    let (main, linked) = (&to.0[i], &to.1[j]);
    let offset = (carry(middle, &from.0[i], main) - carry(middle - shift, &from.1[j], linked))
        .round() as i32;
    let next = match seam.side {
        Edge::Right => Point {
            x: main.x + main.width - linked.x,
            y: offset,
        },
        Edge::Left => Point {
            x: main.x - linked.width - linked.x,
            y: offset,
        },
        Edge::Bottom => Point {
            x: offset,
            y: main.y + main.height - linked.y,
        },
        Edge::Top => Point {
            x: offset,
            y: main.y - linked.height - linked.y,
        },
    };
    if is_valid_placement(to.0, to.1, next) {
        return next;
    }
    let all = union_rect(to.0);
    snap_remote_origin(to.0, to.1, next, all.width.max(all.height))
        .unwrap_or_else(|| preset_remote_origin(to.0, to.1, seam.side))
}

/// Both PCs' monitors, with the same ids and order, their rectangles in `unit`.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub unit: Unit,
    pub main: Vec<MonitorDisplay>,
    pub linked: Vec<MonitorDisplay>,
}

/// The desk layout when every monitor of both PCs has a plausible size and neither PC's
/// monitors overlap at those sizes; else the pixels, untouched.
///
/// Placement: each PC's primary at 0,0, then breadth first over shared edges, in list order.
/// A coordinate across a shared edge is the neighbour's edge, taken from the first placed
/// neighbour that has one. Otherwise the middle of the edge shared in pixels with the monitor
/// that placed it lies at the same place on both. A monitor with only a corner to touch goes
/// to that corner. Rounding, the same as in `deskLayout` in the window: that middle rule
/// is one fraction of integers, rounded once, halves towards plus infinity (`Math.round`).
pub fn layout(main: &[MonitorDisplay], linked: &[MonitorDisplay]) -> Layout {
    match (place(main), place(linked)) {
        (Some(main), Some(linked)) => Layout {
            unit: Unit::Desk,
            main,
            linked,
        },
        _ => Layout {
            unit: Unit::Px,
            main: main.to_vec(),
            linked: linked.to_vec(),
        },
    }
}

/// A rectangle as position and size, `[x, y]` each.
#[derive(Clone, Copy)]
struct Area {
    at: [i64; 2],
    len: [i64; 2],
}

impl Area {
    /// Length of the part both cover on `axis`; zero when they only meet there.
    fn shared(&self, other: &Area, axis: usize) -> i64 {
        (self.at[axis] + self.len[axis]).min(other.at[axis] + other.len[axis])
            - self.at[axis].max(other.at[axis])
    }

    /// Whether one begins on `axis` where the other ends.
    fn meets(&self, other: &Area, axis: usize) -> bool {
        self.at[axis] + self.len[axis] == other.at[axis]
            || other.at[axis] + other.len[axis] == self.at[axis]
    }

    fn shares_edge(&self, other: &Area) -> bool {
        (0..2).any(|axis| self.meets(other, axis) && self.shared(other, 1 - axis) > 0)
    }

    fn shares_corner(&self, other: &Area) -> bool {
        (0..2).all(|axis| self.meets(other, axis))
    }
}

/// One PC's monitors in tenths of a millimetre; none when that cannot be done.
fn place(monitors: &[MonitorDisplay]) -> Option<Vec<MonitorDisplay>> {
    let px: Vec<Area> = monitors
        .iter()
        .map(|m| Area {
            at: [m.x.into(), m.y.into()],
            len: [m.width.into(), m.height.into()],
        })
        .collect();
    // Checked again here: the other PC's sizes come over the network.
    let sizes: Vec<[i64; 2]> = monitors
        .iter()
        .map(|m| {
            let mm = plausible(m.mm?, [m.width, m.height])?;
            Some([i64::from(mm[0]) * 10, i64::from(mm[1]) * 10])
        })
        .collect::<Option<_>>()?;
    if monitors.is_empty() {
        return None;
    }

    let mut desk: Vec<Option<Area>> = vec![None; px.len()];
    let primary = monitors.iter().position(|m| m.is_primary).unwrap_or(0);
    desk[primary] = Some(Area {
        at: [0, 0],
        len: sizes[primary],
    });
    let mut order = vec![primary];
    let mut head = 0;
    while order.len() < px.len() {
        let unplaced = |i: &usize| desk[*i].is_none();
        // The next monitor and the one that places it.
        let (next, from) = if head < order.len() {
            let from = order[head];
            let found = (0..px.len())
                .filter(unplaced)
                .find(|&i| px[from].shares_edge(&px[i]));
            let Some(next) = found else {
                head += 1;
                continue;
            };
            (next, from)
        } else {
            order.iter().find_map(|&from| {
                (0..px.len())
                    .filter(unplaced)
                    .find(|&i| px[from].shares_corner(&px[i]))
                    .map(|next| (next, from))
            })?
        };

        let len = sizes[next];
        let corner = !px[from].shares_edge(&px[next]);
        let at = [0, 1].map(|axis| {
            // Against the edge of `other`, when the two meet on this axis.
            let against = |other: usize| {
                let placed = desk[other]?;
                let (o, n) = (&px[other], &px[next]);
                if o.at[axis] + o.len[axis] == n.at[axis] {
                    Some(placed.at[axis] + placed.len[axis])
                } else if n.at[axis] + n.len[axis] == o.at[axis] {
                    Some(placed.at[axis] - len[axis])
                } else {
                    None
                }
            };
            let edge = if corner {
                against(from)
            } else {
                order
                    .iter()
                    .filter(|&&other| px[other].shared(&px[next], 1 - axis) > 0)
                    .find_map(|&other| against(other))
            };
            edge.unwrap_or_else(|| {
                let (f, n) = (&px[from], &px[next]);
                let placed = desk[from].expect("placed");
                // Twice the middle of the shared edge, in pixels.
                let mid2 = 2 * f.at[axis].max(n.at[axis]) + f.shared(n, axis);
                let num = i128::from(mid2 - 2 * f.at[axis])
                    * i128::from(placed.len[axis] * n.len[axis])
                    - i128::from(mid2 - 2 * n.at[axis]) * i128::from(len[axis] * f.len[axis]);
                let den = 2 * i128::from(f.len[axis]) * i128::from(n.len[axis]);
                placed.at[axis] + (2 * num + den).div_euclid(2 * den) as i64
            })
        });
        desk[next] = Some(Area { at, len });
        order.push(next);
    }

    let placed: Vec<MonitorDisplay> = monitors
        .iter()
        .zip(desk)
        .map(|(m, area)| {
            let area = area.expect("all placed");
            MonitorDisplay {
                x: area.at[0] as i32,
                y: area.at[1] as i32,
                width: area.len[0] as i32,
                height: area.len[1] as i32,
                ..m.clone()
            }
        })
        .collect();
    let rect = |m: &MonitorDisplay| ScreenRect {
        x: m.x,
        y: m.y,
        width: m.width,
        height: m.height,
    };
    let overlap = placed.iter().enumerate().any(|(i, a)| {
        placed[i + 1..]
            .iter()
            .any(|b| rects_overlap(&rect(a), &rect(b)))
    });
    (!overlap).then_some(placed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        main: Vec<MonitorDisplay>,
        linked: Vec<MonitorDisplay>,
        unit: Unit,
        expected: Expected,
        drag: Option<Drag>,
    }

    /// Where a drag of the window ended.
    #[derive(serde::Deserialize)]
    struct Drag {
        origin: [i32; 2],
    }

    #[derive(serde::Deserialize)]
    struct Expected {
        main: Vec<[i32; 4]>,
        linked: Vec<[i32; 4]>,
    }

    fn cases() -> Vec<Case> {
        serde_json::from_str(include_str!("../../tests/fixtures/kvm_desk_cases.json"))
            .expect("fixture")
    }

    #[test]
    fn places_every_shared_case_as_the_window_does() {
        let rects = |list: &[MonitorDisplay]| {
            list.iter()
                .map(|m| [m.x, m.y, m.width, m.height])
                .collect::<Vec<_>>()
        };
        for c in cases() {
            let got = layout(&c.main, &c.linked);
            assert_eq!(got.unit, c.unit, "{}", c.name);
            assert_eq!(rects(&got.main), c.expected.main, "{}", c.name);
            assert_eq!(rects(&got.linked), c.expected.linked, "{}", c.name);
            let ids =
                |list: &[MonitorDisplay]| list.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
            assert_eq!(ids(&got.main), ids(&c.main), "{}", c.name);
            // Where the window's drag ends: valid as it is, with no snap and no conversion.
            if let Some(drag) = c.drag {
                let origin = Point {
                    x: drag.origin[0],
                    y: drag.origin[1],
                };
                let placed = Placed {
                    origin,
                    unit: c.unit,
                };
                assert!(fits(&c.main, &c.linked, placed), "{}", c.name);
                let kept = convert(&c.main, &c.linked, placed, Edge::Right);
                assert_eq!(kept, placed, "{}", c.name);
            }
        }
    }

    /// Positive: a shared edge. Zero: a corner. None: apart or overlapping.
    fn touch(a: &MonitorDisplay, b: &MonitorDisplay) -> Option<i32> {
        let rect = |m: &MonitorDisplay| ScreenRect {
            x: m.x,
            y: m.y,
            width: m.width,
            height: m.height,
        };
        let along_x = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
        let along_y = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
        let meets = (along_x == 0 && along_y >= 0) || (along_y == 0 && along_x >= 0);
        (meets && !rects_overlap(&rect(a), &rect(b))).then_some(along_x.max(along_y))
    }

    #[test]
    fn monitors_that_share_an_edge_still_do_on_the_desk() {
        for c in cases().into_iter().filter(|c| c.unit == Unit::Desk) {
            let got = layout(&c.main, &c.linked);
            assert_eq!(got.unit, Unit::Desk, "{}", c.name);
            for (px, desk) in [(&c.main, &got.main), (&c.linked, &got.linked)] {
                for i in 0..px.len() {
                    for j in i + 1..px.len() {
                        if touch(&px[i], &px[j]).is_some_and(|len| len > 0) {
                            let on_desk = touch(&desk[i], &desk[j]);
                            assert!(on_desk.is_some_and(|len| len > 0), "{}", c.name);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    use crate::kvm::input_logic::{infer_placement_side, is_valid_placement};

    fn mon(id: &str, x: i32, y: i32, height: i32, mm: [i32; 2]) -> MonitorDisplay {
        MonitorDisplay {
            id: id.into(),
            device_name: id.into(),
            x,
            y,
            width: 1920,
            height,
            is_primary: x == 0 && y == 0,
            mm: Some(mm),
        }
    }

    /// The screens of the spec's §5.
    fn monitor() -> MonitorDisplay {
        mon("M", 0, 0, 1080, [530, 290])
    }

    fn laptop() -> MonitorDisplay {
        mon("L", 0, 0, 1200, [302, 188])
    }

    fn at(x: i32, y: i32, unit: Unit) -> Placed {
        Placed {
            origin: Point { x, y },
            unit,
        }
    }

    /// For each side a pixel origin, and where the middle of its seam stays on the desk.
    const SIDES: [(Edge, [i32; 2], [i32; 2]); 4] = [
        (Edge::Left, [-1920, 540], [-3020, 1752]),
        (Edge::Right, [1920, 0], [5300, 604]),
        (Edge::Bottom, [0, 1080], [1140, 2900]),
        (Edge::Top, [960, -1200], [3220, -1880]),
    ];

    #[test]
    fn the_middle_of_the_seam_stays_the_crossing_point_on_every_side() {
        for (side, px, desk) in SIDES {
            let from = at(px[0], px[1], Unit::Px);
            let got = convert(&[monitor()], &[laptop()], from, side);
            assert_eq!(got, at(desk[0], desk[1], Unit::Desk), "{side:?}");
            assert_eq!(
                convert(&[monitor()], &[laptop()], got, side),
                got,
                "converting twice changes nothing"
            );
        }
    }

    #[test]
    fn there_and_back_keeps_the_side_and_is_exact_at_equal_density() {
        let (main, linked) = ([monitor()], [laptop()]);
        let desk = layout(&main, &linked);
        for (side, px, _) in SIDES {
            let there = convert(&main, &linked, at(px[0], px[1], Unit::Px), side);
            assert_eq!(there.unit, Unit::Desk);
            assert_eq!(
                infer_placement_side(&desk.main, &desk.linked, there.origin),
                side
            );
            let back = to_pixels(&main, &linked, there.origin, side).expect("sizes known");
            assert!(is_valid_placement(&main, &linked, back), "{side:?}");
            assert_eq!(infer_placement_side(&main, &linked, back), side);
        }
        let twin = [mon("T", 0, 0, 1080, [530, 290])];
        for px in [[1920, 270], [-1920, -300], [640, 1080], [-640, -1080]] {
            let there = convert(&main, &twin, at(px[0], px[1], Unit::Px), Edge::Right);
            assert_eq!(there.unit, Unit::Desk);
            let back = to_pixels(&main, &twin, there.origin, Edge::Right).unwrap();
            assert!(
                (back.x - px[0]).abs() <= 1 && (back.y - px[1]).abs() <= 1,
                "{px:?} came back as {back:?}"
            );
        }
    }

    #[test]
    fn a_seam_on_a_second_monitor_stays_on_it() {
        let main = [monitor(), mon("N", 1920, 0, 1080, [530, 290])];
        let got = convert(&main, &[laptop()], at(3840, 0, Unit::Px), Edge::Right);
        assert_eq!(got, at(10_600, 604, Unit::Desk));
    }

    #[test]
    fn a_result_that_overlaps_is_snapped_to_the_nearest_valid_place() {
        // A much larger monitor on the right reaches far below the primary on the desk.
        let main = [monitor(), mon("N", 1920, 0, 1080, [1000, 560])];
        let got = convert(&main, &[laptop()], at(600, 1080, Unit::Px), Edge::Bottom);
        assert_eq!(got, at(2280, 2900, Unit::Desk));
    }

    #[test]
    fn a_desk_origin_without_sizes_gives_the_preset_and_nothing_else_changes() {
        let unsized_laptop = MonitorDisplay {
            mm: None,
            ..laptop()
        };
        let main = [monitor()];
        let desk = at(-3020, 1752, Unit::Desk);
        assert_eq!(
            convert(
                &main,
                std::slice::from_ref(&unsized_laptop),
                desk,
                Edge::Left
            ),
            at(-1920, 0, Unit::Px)
        );
        let px = at(-1920, 540, Unit::Px);
        assert_eq!(convert(&main, &[unsized_laptop], px, Edge::Left), px);
        // A PC that has not reported its monitors says nothing about the unit.
        assert_eq!(convert(&main, &[], desk, Edge::Left), desk);
        assert_eq!(to_pixels(&main, &[], desk.origin, Edge::Left), None);
    }
}
