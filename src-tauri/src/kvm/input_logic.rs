use super::desk::{convert, layout, rects, Placed, Unit};
use super::monitors::MonitorDisplay;
use crate::kvm::protocol::{LinkedSeam, Point, ScreenRect, TopologyConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Edge {
    Right = 0,
    Left = 1,
    Top = 2,
    Bottom = 3,
}

impl Edge {
    #[allow(clippy::should_implement_trait)] // Config parser returns Option<Self> rather than Result.
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "right" => Some(Self::Right),
            "left" => Some(Self::Left),
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Right,
            1 => Self::Left,
            2 => Self::Top,
            3 => Self::Bottom,
            _ => Self::Right,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            Self::Right => Self::Left,
            Self::Left => Self::Right,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

pub fn union_rect(monitors: &[MonitorDisplay]) -> ScreenRect {
    if monitors.is_empty() {
        return ScreenRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for m in monitors {
        min_x = min_x.min(m.x);
        min_y = min_y.min(m.y);
        max_x = max_x.max(m.x + m.width);
        max_y = max_y.max(m.y + m.height);
    }
    ScreenRect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0),
        height: (max_y - min_y).max(0),
    }
}

pub fn normalize_in_union(pos: (i32, i32), union: &ScreenRect) -> (f32, f32) {
    let w = union.width.max(1) as f32;
    let h = union.height.max(1) as f32;
    (
        ((pos.0 - union.x) as f32 / w).clamp(0.0, 1.0),
        ((pos.1 - union.y) as f32 / h).clamp(0.0, 1.0),
    )
}

pub fn monitor_at_point(
    monitors: &[MonitorDisplay],
    x: i32,
    y: i32,
) -> Option<(usize, &MonitorDisplay)> {
    monitors.iter().enumerate().find(|(_, m)| {
        m.width > 0
            && m.height > 0
            && x >= m.x
            && x < m.x + m.width
            && y >= m.y
            && y < m.y + m.height
    })
}

pub fn nearest_monitor(
    monitors: &[MonitorDisplay],
    x: i32,
    y: i32,
) -> Option<(usize, &MonitorDisplay)> {
    let mut best: Option<(i64, usize, &MonitorDisplay)> = None;
    for (idx, m) in monitors.iter().enumerate() {
        if m.width <= 0 || m.height <= 0 {
            continue;
        }
        let cx = x.clamp(m.x, m.x + m.width - 1);
        let cy = y.clamp(m.y, m.y + m.height - 1);
        let dx = x as i64 - cx as i64;
        let dy = y as i64 - cy as i64;
        let dist2 = dx * dx + dy * dy;
        if best.is_none_or(|(bdist, _, _)| dist2 < bdist) {
            best = Some((dist2, idx, m));
        }
    }
    best.map(|(_, idx, m)| (idx, m))
}

pub fn is_edge_monitor(mon: &MonitorDisplay, union: &ScreenRect, edge: Edge) -> bool {
    if mon.width <= 0 || mon.height <= 0 {
        return false;
    }
    match edge {
        Edge::Left => mon.x == union.x,
        Edge::Right => mon.x + mon.width == union.x + union.width,
        Edge::Top => mon.y == union.y,
        Edge::Bottom => mon.y + mon.height == union.y + union.height,
    }
}

fn is_in_edge_deadzone(
    mon: &MonitorDisplay,
    edge: Edge,
    perp_coord: i32,
    deadzone_px: i32,
) -> bool {
    match edge {
        Edge::Left | Edge::Right => {
            let dz = deadzone_px.max(0).min((mon.height - 1).max(0) / 2);
            perp_coord < mon.y + dz || perp_coord >= mon.y + mon.height - dz
        }
        Edge::Top | Edge::Bottom => {
            let dz = deadzone_px.max(0).min((mon.width - 1).max(0) / 2);
            perp_coord < mon.x + dz || perp_coord >= mon.x + mon.width - dz
        }
    }
}

/// Pure controller-side per-monitor edge detection.
/// Triggers only from monitors touching the union's `link_edge` when `pt` is
/// within 2 px of `link_edge`, there is no local monitor immediately beyond
/// that edge at `pt`'s perpendicular coordinate, and `pt` is outside the corner
/// deadzone of that edge monitor.
pub fn detect_controller_edge(
    pt: (i32, i32),
    monitors: &[MonitorDisplay],
    link_edge: Edge,
    deadzone_px: i32,
) -> Option<(usize, f32)> {
    // A low-level hook reports the *proposed* position, which lies past the
    // screen edge when the user pushes against it. Resolve it to the nearest
    // monitor and clamp, otherwise pushes past the edge are never detected.
    let (idx, mon) =
        monitor_at_point(monitors, pt.0, pt.1).or_else(|| nearest_monitor(monitors, pt.0, pt.1))?;
    let union = union_rect(monitors);
    if !is_edge_monitor(mon, &union, link_edge) {
        return None;
    }
    let right = mon.x + mon.width;
    let bottom = mon.y + mon.height;
    let pt = (pt.0.clamp(mon.x, right - 1), pt.1.clamp(mon.y, bottom - 1));

    let (at_edge, neighbor) = match link_edge {
        Edge::Right => (pt.0 >= right - 2, (right, pt.1)),
        Edge::Left => (pt.0 < mon.x + 2, (mon.x - 1, pt.1)),
        Edge::Top => (pt.1 < mon.y + 2, (pt.0, mon.y - 1)),
        Edge::Bottom => (pt.1 >= bottom - 2, (pt.0, bottom)),
    };
    if !at_edge {
        return None;
    }

    if monitor_at_point(monitors, neighbor.0, neighbor.1).is_some() {
        return None;
    }

    let (perp, span_len) = match link_edge {
        Edge::Left | Edge::Right => (pt.1, mon.height),
        Edge::Top | Edge::Bottom => (pt.0, mon.width),
    };
    if is_in_edge_deadzone(mon, link_edge, perp, deadzone_px) {
        return None;
    }
    let origin = match link_edge {
        Edge::Left | Edge::Right => mon.y,
        Edge::Top | Edge::Bottom => mon.x,
    };
    let rel = ((perp - origin) as f32 / span_len.max(1) as f32).clamp(0.0, 1.0);

    Some((idx, rel))
}

/// Picks the edge monitor touching the union's `edge` whose perpendicular span
/// contains `perp_coord` (or the nearest edge monitor if `perp_coord` lies
/// outside every edge monitor's span). Never returns a non-edge monitor.
pub fn pick_edge_monitor(
    monitors: &[MonitorDisplay],
    edge: Edge,
    perp_coord: i32,
) -> Option<&MonitorDisplay> {
    let union = union_rect(monitors);
    let edge_mons: Vec<&MonitorDisplay> = monitors
        .iter()
        .filter(|m| is_edge_monitor(m, &union, edge))
        .collect();
    if edge_mons.is_empty() {
        return None;
    }

    match edge {
        Edge::Left | Edge::Right => edge_mons
            .iter()
            .copied()
            .find(|m| perp_coord >= m.y && perp_coord < m.y + m.height)
            .or_else(|| {
                edge_mons.into_iter().min_by_key(|m| {
                    let cy = perp_coord.clamp(m.y, m.y + m.height - 1);
                    (perp_coord - cy).abs()
                })
            }),
        Edge::Top | Edge::Bottom => edge_mons
            .iter()
            .copied()
            .find(|m| perp_coord >= m.x && perp_coord < m.x + m.width)
            .or_else(|| {
                edge_mons.into_iter().min_by_key(|m| {
                    let cx = perp_coord.clamp(m.x, m.x + m.width - 1);
                    (perp_coord - cx).abs()
                })
            }),
    }
}

/// Computes `CursorEnter.relative_y` normalised over the receiver union (0..1)
/// after applying the link's pixel offset along the shared edge.
pub fn map_leap_relative_y(
    pt: (i32, i32),
    local_union: &ScreenRect,
    peer_union: &ScreenRect,
    link_edge: Edge,
    offset_x: i32,
    offset_y: i32,
) -> f32 {
    match link_edge {
        Edge::Left | Edge::Right => {
            let denom = if peer_union.height > 0 {
                peer_union.height
            } else {
                local_union.height.max(1)
            };
            ((pt.1 - local_union.y - offset_y) as f32 / denom as f32).clamp(0.0, 1.0)
        }
        Edge::Top | Edge::Bottom => {
            let denom = if peer_union.width > 0 {
                peer_union.width
            } else {
                local_union.width.max(1)
            };
            ((pt.0 - local_union.x - offset_x) as f32 / denom as f32).clamp(0.0, 1.0)
        }
    }
}

/// Maps `CursorEnter { entry_edge, relative_y }` (normalised over the receiver
/// union) onto a receiver coordinate 2 px inside the chosen monitor's `entry_edge`.
pub fn map_cursor_enter(
    monitors: &[MonitorDisplay],
    entry_edge: Edge,
    relative_y: f32,
) -> (i32, i32) {
    let rel = relative_y.clamp(0.0, 1.0);
    let union = union_rect(monitors);
    if union.width <= 0 || union.height <= 0 {
        return (2, 2);
    }

    match entry_edge {
        Edge::Left | Edge::Right => {
            let mapped_y = (union.y + (rel * union.height as f32).round() as i32)
                .clamp(union.y, union.y + union.height - 1);
            let Some(chosen) = pick_edge_monitor(monitors, entry_edge, mapped_y) else {
                return (2, 2);
            };
            let x = if entry_edge == Edge::Left {
                (chosen.x + 2).min(chosen.x + chosen.width - 1)
            } else {
                (chosen.x + chosen.width - 3).max(chosen.x)
            };
            let y = mapped_y.clamp(chosen.y, chosen.y + chosen.height - 1);
            (x, y)
        }
        Edge::Top | Edge::Bottom => {
            let mapped_x = (union.x + (rel * union.width as f32).round() as i32)
                .clamp(union.x, union.x + union.width - 1);
            let Some(chosen) = pick_edge_monitor(monitors, entry_edge, mapped_x) else {
                return (2, 2);
            };
            let x = mapped_x.clamp(chosen.x, chosen.x + chosen.width - 1);
            let y = if entry_edge == Edge::Top {
                (chosen.y + 2).min(chosen.y + chosen.height - 1)
            } else {
                (chosen.y + chosen.height - 3).max(chosen.y)
            };
            (x, y)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReceiverStep {
    Move((i32, i32)),
    Return { edge: Edge, relative_y: f32 },
}

/// Pure receiver-side authoritative cursor step with push-resistance dwell and
/// corner deadzone.
///
/// Only monitors touching the union's `entry_edge` can initiate a return. When
/// pushing past `entry_edge` outside the corner deadzone, `dwell_ms == 0`
/// returns immediately; otherwise the cursor is held at the edge until it has
/// pushed continuously for `dwell_ms`. Moving away or entering the deadzone
/// resets `dwell_start_ms`.
#[allow(clippy::too_many_arguments)]
pub fn receiver_step_with_dwell(
    cursor: (i32, i32),
    delta: (i32, i32),
    monitors: &[MonitorDisplay],
    entry_edge: Edge,
    dwell_ms: u32,
    deadzone_px: i32,
    dwell_start_ms: &mut Option<u64>,
    now_ms: u64,
) -> ReceiverStep {
    let next = (
        cursor.0.saturating_add(delta.0),
        cursor.1.saturating_add(delta.1),
    );
    let Some((_, cur_mon)) = monitor_at_point(monitors, cursor.0, cursor.1)
        .or_else(|| nearest_monitor(monitors, cursor.0, cursor.1))
    else {
        *dwell_start_ms = None;
        return ReceiverStep::Move(next);
    };

    let union = union_rect(monitors);
    let cur_right = cur_mon.x + cur_mon.width;
    let cur_bottom = cur_mon.y + cur_mon.height;

    let pushing_and_rel = if is_edge_monitor(cur_mon, &union, entry_edge) {
        match entry_edge {
            Edge::Left if next.0 < cur_mon.x => {
                let check_y = next.1.clamp(cur_mon.y, cur_bottom - 1);
                let has_beyond = monitors.iter().any(|m| {
                    m.width > 0
                        && m.height > 0
                        && m.x < cur_mon.x
                        && check_y >= m.y
                        && check_y < m.y + m.height
                });
                (!has_beyond).then(|| {
                    let rel =
                        ((check_y - union.y) as f32 / union.height.max(1) as f32).clamp(0.0, 1.0);
                    (check_y, rel)
                })
            }
            Edge::Right if next.0 >= cur_right => {
                let check_y = next.1.clamp(cur_mon.y, cur_bottom - 1);
                let has_beyond = monitors.iter().any(|m| {
                    m.width > 0
                        && m.height > 0
                        && (m.x + m.width) > cur_right
                        && m.x > cur_mon.x
                        && check_y >= m.y
                        && check_y < m.y + m.height
                });
                (!has_beyond).then(|| {
                    let rel =
                        ((check_y - union.y) as f32 / union.height.max(1) as f32).clamp(0.0, 1.0);
                    (check_y, rel)
                })
            }
            Edge::Top if next.1 < cur_mon.y => {
                let check_x = next.0.clamp(cur_mon.x, cur_right - 1);
                let has_beyond = monitors.iter().any(|m| {
                    m.width > 0
                        && m.height > 0
                        && m.y < cur_mon.y
                        && check_x >= m.x
                        && check_x < m.x + m.width
                });
                (!has_beyond).then(|| {
                    let rel =
                        ((check_x - union.x) as f32 / union.width.max(1) as f32).clamp(0.0, 1.0);
                    (check_x, rel)
                })
            }
            Edge::Bottom if next.1 >= cur_bottom => {
                let check_x = next.0.clamp(cur_mon.x, cur_right - 1);
                let has_beyond = monitors.iter().any(|m| {
                    m.width > 0
                        && m.height > 0
                        && (m.y + m.height) > cur_bottom
                        && m.y > cur_mon.y
                        && check_x >= m.x
                        && check_x < m.x + m.width
                });
                (!has_beyond).then(|| {
                    let rel =
                        ((check_x - union.x) as f32 / union.width.max(1) as f32).clamp(0.0, 1.0);
                    (check_x, rel)
                })
            }
            _ => None,
        }
    } else {
        None
    };

    if let Some((perp, rel)) = pushing_and_rel {
        if !is_in_edge_deadzone(cur_mon, entry_edge, perp, deadzone_px) {
            if dwell_ms == 0 {
                *dwell_start_ms = None;
                return ReceiverStep::Return {
                    edge: entry_edge,
                    relative_y: rel,
                };
            }
            let start = *dwell_start_ms.get_or_insert(now_ms);
            if now_ms.saturating_sub(start) >= dwell_ms as u64 {
                *dwell_start_ms = None;
                return ReceiverStep::Return {
                    edge: entry_edge,
                    relative_y: rel,
                };
            }
        } else {
            *dwell_start_ms = None;
        }
    } else {
        *dwell_start_ms = None;
    }

    let Some((_, target_mon)) = nearest_monitor(monitors, next.0, next.1) else {
        return ReceiverStep::Move(next);
    };
    let clamped_x = next
        .0
        .clamp(target_mon.x, target_mon.x + target_mon.width - 1);
    let clamped_y = next
        .1
        .clamp(target_mon.y, target_mon.y + target_mon.height - 1);
    ReceiverStep::Move((clamped_x, clamped_y))
}

/// Immediate (0 ms dwell, 0 px deadzone) receiver step helper.
pub fn receiver_step(
    cursor: (i32, i32),
    delta: (i32, i32),
    monitors: &[MonitorDisplay],
    entry_edge: Edge,
) -> ReceiverStep {
    receiver_step_with_dwell(cursor, delta, monitors, entry_edge, 0, 0, &mut None, 0)
}

/// Computes the controller cursor position 2 px inside `link_edge` of `mon` on return.
pub fn controller_return_pos(mon: &MonitorDisplay, link_edge: Edge, relative_y: f32) -> (i32, i32) {
    let rel = relative_y.clamp(0.0, 1.0);
    let w = mon.width.max(1);
    let h = mon.height.max(1);
    match link_edge {
        Edge::Right => {
            let x = (mon.x + w - 3).max(mon.x);
            let y = (mon.y + (rel * h as f32).round() as i32).clamp(mon.y, mon.y + h - 1);
            (x, y)
        }
        Edge::Left => {
            let x = (mon.x + 2).min(mon.x + w - 1);
            let y = (mon.y + (rel * h as f32).round() as i32).clamp(mon.y, mon.y + h - 1);
            (x, y)
        }
        Edge::Top => {
            let x = (mon.x + (rel * w as f32).round() as i32).clamp(mon.x, mon.x + w - 1);
            let y = (mon.y + 2).min(mon.y + h - 1);
            (x, y)
        }
        Edge::Bottom => {
            let x = (mon.x + (rel * w as f32).round() as i32).clamp(mon.x, mon.x + w - 1);
            let y = (mon.y + h - 3).max(mon.y);
            (x, y)
        }
    }
}

/// Converts a receiver-union `CursorReturn.relative_y` using the link's pixel
/// offset into controller coordinates and clamps to the appropriate edge monitor.
pub fn map_return_position(
    local_monitors: &[MonitorDisplay],
    fallback_mon: &MonitorDisplay,
    peer_union: &ScreenRect,
    link_edge: Edge,
    offset_x: i32,
    offset_y: i32,
    relative_y: f32,
) -> (i32, i32) {
    let rel = relative_y.clamp(0.0, 1.0);
    let local_union = if local_monitors.is_empty() {
        ScreenRect {
            x: fallback_mon.x,
            y: fallback_mon.y,
            width: fallback_mon.width,
            height: fallback_mon.height,
        }
    } else {
        union_rect(local_monitors)
    };

    match link_edge {
        Edge::Right | Edge::Left => {
            let peer_h = if peer_union.height > 0 {
                peer_union.height
            } else {
                local_union.height.max(1)
            };
            let target_y = local_union.y + offset_y + (rel * peer_h as f32).round() as i32;
            let mon =
                pick_edge_monitor(local_monitors, link_edge, target_y).unwrap_or(fallback_mon);
            let w = mon.width.max(1);
            let h = mon.height.max(1);
            let x = if link_edge == Edge::Right {
                (mon.x + w - 3).max(mon.x)
            } else {
                (mon.x + 2).min(mon.x + w - 1)
            };
            let y = target_y.clamp(mon.y, mon.y + h - 1);
            (x, y)
        }
        Edge::Top | Edge::Bottom => {
            let peer_w = if peer_union.width > 0 {
                peer_union.width
            } else {
                local_union.width.max(1)
            };
            let target_x = local_union.x + offset_x + (rel * peer_w as f32).round() as i32;
            let mon =
                pick_edge_monitor(local_monitors, link_edge, target_x).unwrap_or(fallback_mon);
            let w = mon.width.max(1);
            let h = mon.height.max(1);
            let x = target_x.clamp(mon.x, mon.x + w - 1);
            let y = if link_edge == Edge::Top {
                (mon.y + 2).min(mon.y + h - 1)
            } else {
                (mon.y + h - 3).max(mon.y)
            };
            (x, y)
        }
    }
}

// ---------------------------------------------------------------------------
// SPEC-24: Per-monitor seams & remote_origin mapping
// ---------------------------------------------------------------------------

/// A touching boundary between one Main PC monitor and one Linked PC monitor
/// with positive overlap along the shared edge (`start < end` in Main PC coords).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Seam {
    pub main_monitor_id: String,
    pub linked_monitor_id: String,
    /// Side of the MAIN monitor that touches the Linked monitor.
    pub side: Edge,
    /// Overlap span start in Main PC coordinates (`y` for Left/Right, `x` for Top/Bottom).
    pub start: i32,
    /// Overlap span end (exclusive) in Main PC coordinates.
    pub end: i32,
    /// The same span in Linked PC coordinates. In pixels it has the same length; from a desk
    /// layout it does not.
    pub linked_start: i32,
    pub linked_end: i32,
    /// Main pixels let through, when more than `start..end` (desk layout only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<[i32; 2]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControllerSeamHit {
    pub main_monitor_index: usize,
    pub seam_index: usize,
    pub seam: Seam,
    pub target_monitor: String,
    /// Position along the seam in the TARGET (Linked) monitor's coordinates.
    pub along_px: i32,
    /// Union-normalized fallback for legacy receivers.
    pub relative_y: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReceiverSeamStep {
    Move((i32, i32)),
    Return {
        edge: Edge,
        relative_y: f32,
        target_monitor: Option<String>,
        along_px: Option<i32>,
    },
}

/// Returns true iff two positive-area rectangles strictly overlap (touching edges return false).
pub fn rects_overlap(a: &ScreenRect, b: &ScreenRect) -> bool {
    if a.width <= 0 || a.height <= 0 || b.width <= 0 || b.height <= 0 {
        return false;
    }
    a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y
}

fn shifted_monitor_rect(mon: &MonitorDisplay, origin: Point) -> ScreenRect {
    ScreenRect {
        x: origin.x + mon.x,
        y: origin.y + mon.y,
        width: mon.width,
        height: mon.height,
    }
}

/// Returns true if any Linked monitor (shifted by `remote_origin`) overlaps any Main monitor.
pub fn has_any_overlap(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    remote_origin: Point,
) -> bool {
    for m in main_monitors {
        let mr = ScreenRect {
            x: m.x,
            y: m.y,
            width: m.width,
            height: m.height,
        };
        for l in linked_monitors {
            let lr = shifted_monitor_rect(l, remote_origin);
            if rects_overlap(&mr, &lr) {
                return true;
            }
        }
    }
    false
}

/// Computes all per-monitor seams where a Main monitor edge touches a Linked monitor edge
/// with positive overlap (`end > start`), given Linked PC's virtual-desktop origin `remote_origin`.
pub fn compute_seams(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    remote_origin: Point,
) -> Vec<Seam> {
    let mut seams = Vec::new();
    for m in main_monitors {
        if m.width <= 0 || m.height <= 0 {
            continue;
        }
        let mr = m.x + m.width;
        let mb = m.y + m.height;
        let m_id = m.effective_id().to_string();

        for l in linked_monitors {
            if l.width <= 0 || l.height <= 0 {
                continue;
            }
            let lx = remote_origin.x + l.x;
            let ly = remote_origin.y + l.y;
            let lr = lx + l.width;
            let lb = ly + l.height;
            let l_id = l.effective_id().to_string();

            if mr == lx {
                let start = m.y.max(ly);
                let end = mb.min(lb);
                if end > start {
                    seams.push(Seam {
                        main_monitor_id: m_id.clone(),
                        linked_monitor_id: l_id.clone(),
                        side: Edge::Right,
                        start,
                        end,
                        linked_start: start - remote_origin.y,
                        linked_end: end - remote_origin.y,
                        open: None,
                    });
                }
            }
            if m.x == lr {
                let start = m.y.max(ly);
                let end = mb.min(lb);
                if end > start {
                    seams.push(Seam {
                        main_monitor_id: m_id.clone(),
                        linked_monitor_id: l_id.clone(),
                        side: Edge::Left,
                        start,
                        end,
                        linked_start: start - remote_origin.y,
                        linked_end: end - remote_origin.y,
                        open: None,
                    });
                }
            }
            if mb == ly {
                let start = m.x.max(lx);
                let end = mr.min(lr);
                if end > start {
                    seams.push(Seam {
                        main_monitor_id: m_id.clone(),
                        linked_monitor_id: l_id.clone(),
                        side: Edge::Bottom,
                        start,
                        end,
                        linked_start: start - remote_origin.x,
                        linked_end: end - remote_origin.x,
                        open: None,
                    });
                }
            }
            if m.y == lb {
                let start = m.x.max(lx);
                let end = mr.min(lr);
                if end > start {
                    seams.push(Seam {
                        main_monitor_id: m_id.clone(),
                        linked_monitor_id: l_id.clone(),
                        side: Edge::Top,
                        start,
                        end,
                        linked_start: start - remote_origin.x,
                        linked_end: end - remote_origin.x,
                        open: None,
                    });
                }
            }
        }
    }
    seams
}

/// The pixel of `to` that lies as far along it as the pixel `pos` lies along `from`: the
/// middle of one is carried to the other. Ends are exclusive and the result stays inside
/// `to`; with equal lengths it is a plain shift.
pub fn carry(pos: i32, from: (i32, i32), to: (i32, i32)) -> i32 {
    let from_len = i128::from(from.1) - i128::from(from.0);
    let to_len = i128::from(to.1) - i128::from(to.0);
    if from_len <= 0 || to_len <= 0 {
        return to.0;
    }
    let k = (i128::from(pos) - i128::from(from.0)).clamp(0, from_len - 1);
    to.0.saturating_add(((2 * k + 1) * to_len / (2 * from_len)) as i32)
}

/// A monitor's position and length along the edge on `side`.
pub(crate) fn along_edge(mon: &MonitorDisplay, side: Edge) -> (i32, i32) {
    match side {
        Edge::Left | Edge::Right => (mon.y, mon.height),
        Edge::Top | Edge::Bottom => (mon.x, mon.width),
    }
}

/// The seams of an arrangement whose origin is measured in `unit`, with their ranges in the
/// pixels of each monitor. A pixel origin lies between the pixel rectangles, whatever sizes
/// are known. A desk origin has no seams without a desk layout.
pub fn desk_seams(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    remote_origin: Point,
    unit: Unit,
) -> Vec<Seam> {
    if unit == Unit::Px {
        return compute_seams(main_monitors, linked_monitors, remote_origin);
    }
    let desk = layout(main_monitors, linked_monitors);
    if desk.unit != Unit::Desk {
        return Vec::new();
    }
    // A position of the layout in the pixels of the monitor it lies on. One rounding for
    // both ends, so two seams that meet on the desk still meet.
    let pixels =
        |px: &[MonitorDisplay], at: &[MonitorDisplay], id: &str, side: Edge, pos: i32| -> i32 {
            let i = at
                .iter()
                .position(|m| m.effective_id() == id)
                .expect("a seam's monitor");
            let (first, len) = along_edge(&px[i], side);
            let (desk_first, desk_len) = along_edge(&at[i], side);
            let part = f64::from(pos - desk_first) / f64::from(desk_len);
            first + (part * f64::from(len)).round() as i32
        };
    let mut seams = compute_seams(&desk.main, &desk.linked, remote_origin);
    for s in &mut seams {
        let main = |pos| pixels(main_monitors, &desk.main, &s.main_monitor_id, s.side, pos);
        let linked = |pos| {
            pixels(
                linked_monitors,
                &desk.linked,
                &s.linked_monitor_id,
                s.side,
                pos,
            )
        };
        (s.start, s.end) = (main(s.start), main(s.end));
        (s.linked_start, s.linked_end) = (linked(s.linked_start), linked(s.linked_end));
    }
    // Less than a pixel on one of the screens: nothing to cross.
    seams.retain(|s| s.end > s.start && s.linked_end > s.linked_start);
    let edges: Vec<_> = seams
        .iter()
        .map(|s| (s.main_monitor_id.as_str(), s.side, [s.start, s.end]))
        .collect();
    let open = open_edges(main_monitors, &edges);
    for (seam, open) in seams.iter_mut().zip(open) {
        seam.open = open;
    }
    seams
}

/// What each seam `(monitor, side, [start, end])` of one PC lets through: its share of that
/// monitor's edge, which ends halfway to the next seam on it, without the parts where another
/// monitor of the PC continues.
fn open_edges(
    monitors: &[MonitorDisplay],
    seams: &[(&str, Edge, [i32; 2])],
) -> Vec<Option<[i32; 2]>> {
    seams
        .iter()
        .map(|&(id, side, [start, end])| {
            let mon = monitors.iter().find(|m| m.effective_id() == id)?;
            let (first, len) = along_edge(mon, side);
            let same_edge = || {
                seams
                    .iter()
                    .filter(move |o| o.0 == id && o.1 == side)
                    .map(|o| o.2)
            };
            let low = same_edge()
                .filter(|o| o[0] < start)
                .map(|o| o[1])
                .max()
                .map_or(first, |before| (before + start).div_euclid(2));
            let high = same_edge()
                .filter(|o| o[0] > start)
                .map(|o| o[0])
                .min()
                .map_or(first + len, |after| (end + after).div_euclid(2));

            let mut closed: Vec<(i32, i32)> = monitors
                .iter()
                .filter(|o| match side {
                    Edge::Left => o.x + o.width == mon.x,
                    Edge::Right => o.x == mon.x + mon.width,
                    Edge::Top => o.y + o.height == mon.y,
                    Edge::Bottom => o.y == mon.y + mon.height,
                })
                .map(|o| {
                    let (at, len) = along_edge(o, side);
                    (at, at + len)
                })
                .collect();
            closed.sort_unstable();
            closed.push((high, high));
            // The free part that holds most of the seam.
            let mut from = low;
            let mut best: Option<(i32, [i32; 2])> = None;
            for (a, b) in closed {
                let to = a.min(high);
                let held = to.min(end) - from.max(start);
                if held > 0 && best.is_none_or(|(most, _)| held > most) {
                    best = Some((held, [from, to]));
                }
                from = from.max(b);
            }
            best.map(|(_, open)| open)
        })
        .collect()
}

/// Converts Main-PC-coordinate seams into `LinkedSeam` packets for the Linked PC receiver.
pub fn compute_linked_seams(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    remote_origin: Point,
    unit: Unit,
) -> Vec<LinkedSeam> {
    let seams = desk_seams(main_monitors, linked_monitors, remote_origin, unit);
    let edges: Vec<_> = seams
        .iter()
        .map(|s| {
            let range = [s.linked_start, s.linked_end];
            (s.linked_monitor_id.as_str(), s.side.opposite(), range)
        })
        .collect();
    let open = match unit {
        Unit::Desk => open_edges(linked_monitors, &edges),
        Unit::Px => vec![None; seams.len()],
    };
    seams
        .iter()
        .zip(open)
        .filter_map(|(s, open)| {
            let main_mon = main_monitors
                .iter()
                .find(|m| m.effective_id() == s.main_monitor_id)?;
            let (main_first, _) = along_edge(main_mon, s.side);
            let desk = unit == Unit::Desk;
            Some(LinkedSeam {
                linked_monitor_id: s.linked_monitor_id.clone(),
                side: s.side.opposite().as_str().to_string(),
                start: s.linked_start,
                end: s.linked_end,
                main_monitor_id: s.main_monitor_id.clone(),
                main_offset: s.start - s.linked_start - main_first,
                main_start: desk.then(|| s.start - main_first),
                main_end: desk.then(|| s.end - main_first),
                open,
            })
        })
        .collect()
}

/// A placement is valid iff there are no monitor overlaps and at least one positive-overlap seam.
pub fn is_valid_placement(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    remote_origin: Point,
) -> bool {
    !has_any_overlap(main_monitors, linked_monitors, remote_origin)
        && !compute_seams(main_monitors, linked_monitors, remote_origin).is_empty()
}

/// Snaps `candidate` within `threshold_px` so at least one Linked monitor edge touches
/// a Main monitor edge with positive overlap and zero rectangle overlaps.
pub fn snap_remote_origin(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    candidate: Point,
    threshold_px: i32,
) -> Option<Point> {
    let thresh = threshold_px.max(0) as i64;
    let max_dist2 = thresh * thresh;
    let mut best: Option<(i64, Point)> = None;

    let mut consider = |p: Point| {
        let dx = (p.x - candidate.x) as i64;
        let dy = (p.y - candidate.y) as i64;
        let dist2 = dx * dx + dy * dy;
        if dist2 > max_dist2 {
            return;
        }
        if !is_valid_placement(main_monitors, linked_monitors, p) {
            return;
        }
        if best.is_none_or(|(bdist, _)| dist2 < bdist) {
            best = Some((dist2, p));
        }
    };

    for m in main_monitors {
        if m.width <= 0 || m.height <= 0 {
            continue;
        }
        for l in linked_monitors {
            if l.width <= 0 || l.height <= 0 {
                continue;
            }
            let min_y_for_overlap = m.y + 1 - (l.y + l.height);
            let max_y_for_overlap = m.y + m.height - 1 - l.y;
            let min_x_for_overlap = m.x + 1 - (l.x + l.width);
            let max_x_for_overlap = m.x + m.width - 1 - l.x;

            // Touch M's right or left edge
            for snap_x in [(m.x + m.width) - l.x, m.x - l.width - l.x] {
                if (snap_x - candidate.x).abs() as i64 <= thresh {
                    consider(Point {
                        x: snap_x,
                        y: candidate.y,
                    });
                    if candidate.y < min_y_for_overlap {
                        consider(Point {
                            x: snap_x,
                            y: min_y_for_overlap,
                        });
                    } else if candidate.y > max_y_for_overlap {
                        consider(Point {
                            x: snap_x,
                            y: max_y_for_overlap,
                        });
                    }
                }
            }

            // Touch M's bottom or top edge
            for snap_y in [(m.y + m.height) - l.y, m.y - l.height - l.y] {
                if (snap_y - candidate.y).abs() as i64 <= thresh {
                    consider(Point {
                        x: candidate.x,
                        y: snap_y,
                    });
                    if candidate.x < min_x_for_overlap {
                        consider(Point {
                            x: min_x_for_overlap,
                            y: snap_y,
                        });
                    } else if candidate.x > max_x_for_overlap {
                        consider(Point {
                            x: max_x_for_overlap,
                            y: snap_y,
                        });
                    }
                }
            }
        }
    }

    best.map(|(_, p)| p)
}

/// Migrates a SPEC-23 `(link_edge, offset_x, offset_y)` into a SPEC-24 `remote_origin`.
pub fn derive_remote_origin_from_link(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    link_edge: Edge,
    offset_x: i32,
    offset_y: i32,
) -> Point {
    let local_u = union_rect(main_monitors);
    let linked_u = union_rect(linked_monitors);
    let (placed_union_x, placed_union_y) = match link_edge {
        Edge::Right => (local_u.x + local_u.width, local_u.y + offset_y),
        Edge::Left => (local_u.x - linked_u.width, local_u.y + offset_y),
        Edge::Bottom => (local_u.x + offset_x, local_u.y + local_u.height),
        Edge::Top => (local_u.x + offset_x, local_u.y - linked_u.height),
    };
    Point {
        x: placed_union_x - linked_u.x,
        y: placed_union_y - linked_u.y,
    }
}

/// Resolves the effective `remote_origin` from `TopologyConfig`, in the unit of the layout
/// of these monitors: `topology.remote_origin` when present, otherwise migrated from the
/// SPEC-23 link, whose offsets are pixels.
pub fn resolve_remote_origin(
    topology: &TopologyConfig,
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    local_id: Option<&str>,
) -> Option<Placed> {
    let link = match local_id {
        Some(id) => topology.links.iter().find(|l| l.from_id == id),
        None => topology.links.first(),
    };
    let edge = link
        .and_then(|l| Edge::from_str(&l.from_edge))
        .unwrap_or(Edge::Right);
    let placed = match topology.remote_origin {
        Some(origin) => Placed {
            origin,
            unit: topology.origin_unit,
        },
        None => Placed {
            origin: derive_remote_origin_from_link(
                main_monitors,
                linked_monitors,
                edge,
                link?.offset_x.unwrap_or(0),
                link?.offset_y.unwrap_or(0),
            ),
            unit: Unit::Px,
        },
    };
    Some(convert(main_monitors, linked_monitors, placed, edge))
}

/// What an applied topology crosses with: the hooks' seams and the Linked PC's packet.
#[derive(Debug, Default)]
pub struct Crossing {
    pub origin: Option<Placed>,
    pub seams: Vec<Seam>,
    pub linked: Vec<LinkedSeam>,
}

pub fn crossing(
    topology: &TopologyConfig,
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    local_id: Option<&str>,
) -> Crossing {
    let Some(placed) = resolve_remote_origin(topology, main_monitors, linked_monitors, local_id)
    else {
        return Crossing::default();
    };
    let o = placed.origin;
    Crossing {
        origin: Some(placed),
        seams: desk_seams(main_monitors, linked_monitors, o, placed.unit),
        linked: compute_linked_seams(main_monitors, linked_monitors, o, placed.unit),
    }
}

/// The window's stand-in for a PC that has not reported its monitors.
pub fn or_full_hd(monitors: &[MonitorDisplay]) -> Vec<MonitorDisplay> {
    if !monitors.is_empty() {
        return monitors.to_vec();
    }
    vec![MonitorDisplay {
        id: "fallback".into(),
        device_name: "fallback".into(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        is_primary: true,
        mm: None,
    }]
}

/// The preset `remote_origin` on `side` of the Main PC, the same as `computePresetOrigin` in
/// the window: the edge of the whole desktop, else against one Main monitor, aligned at its
/// start, centre or end. The shared fixture holds both to the same results.
pub fn preset_remote_origin(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    side: Edge,
) -> Point {
    let main = or_full_hd(main_monitors);
    let linked = or_full_hd(linked_monitors);
    let main_u = union_rect(&main);
    let linked_u = union_rect(&linked);
    // `x`, `y`: where the Linked PC's union goes.
    let origin = |x: i32, y: i32| Point {
        x: x - linked_u.x,
        y: y - linked_u.y,
    };
    let beside = |r: &ScreenRect| match side {
        Edge::Right => origin(r.x + r.width, r.y),
        Edge::Left => origin(r.x - linked_u.width, r.y),
        Edge::Bottom => origin(r.x, r.y + r.height),
        Edge::Top => origin(r.x, r.y - linked_u.height),
    };
    let whole = beside(&main_u);
    if is_valid_placement(&main, &linked, whole) {
        return whole;
    }

    // Outermost first; the sort is stable, as in the window.
    let mut sorted: Vec<&MonitorDisplay> = main.iter().collect();
    sorted.sort_by_key(|m| match side {
        Edge::Left => m.x,
        Edge::Right => -(m.x + m.width),
        Edge::Top => m.y,
        Edge::Bottom => -(m.y + m.height),
    });
    // Halves round towards +infinity, as JavaScript's `Math.round` does.
    let half = |d: i32| (d + 1).div_euclid(2);
    for m in sorted {
        let start = beside(&ScreenRect {
            x: m.x,
            y: m.y,
            width: m.width,
            height: m.height,
        });
        let (room_x, room_y) = match side {
            Edge::Left | Edge::Right => (0, m.height - linked_u.height),
            Edge::Top | Edge::Bottom => (m.width - linked_u.width, 0),
        };
        for (dx, dy) in [(0, 0), (half(room_x), half(room_y)), (room_x, room_y)] {
            let candidate = Point {
                x: start.x + dx,
                y: start.y + dy,
            };
            if is_valid_placement(&main, &linked, candidate) {
                return candidate;
            }
        }
    }
    whole
}

/// The side of the longest seam; of two equally long ones, the first, as in the window.
pub fn primary_seam_side(seams: &[Seam], fallback: Edge) -> Edge {
    // `max_by_key` keeps the last of equals, hence the reverse.
    seams
        .iter()
        .rev()
        .max_by_key(|s| s.end - s.start)
        .map_or(fallback, |s| s.side)
}

/// Infers the dominant side (`Left | Right | Top | Bottom`) of Main PC where Linked PC sits.
pub fn infer_placement_side(
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    remote_origin: Point,
) -> Edge {
    let seams = compute_seams(main_monitors, linked_monitors, remote_origin);
    if let Some(first) = seams.first() {
        return primary_seam_side(&seams, first.side);
    }
    let main_u = union_rect(main_monitors);
    let linked_u = union_rect(linked_monitors);
    let main_cx = main_u.x as f64 + main_u.width as f64 / 2.0;
    let main_cy = main_u.y as f64 + main_u.height as f64 / 2.0;
    let linked_cx = (remote_origin.x + linked_u.x) as f64 + linked_u.width as f64 / 2.0;
    let linked_cy = (remote_origin.y + linked_u.y) as f64 + linked_u.height as f64 / 2.0;
    let dx = (linked_cx - main_cx) / main_u.width.max(1) as f64;
    let dy = (linked_cy - main_cy) / main_u.height.max(1) as f64;
    if dx.abs() >= dy.abs() {
        if dx >= 0.0 {
            Edge::Right
        } else {
            Edge::Left
        }
    } else if dy >= 0.0 {
        Edge::Bottom
    } else {
        Edge::Top
    }
}

/// Returns true if monitor count, device IDs, or any monitor's position, resolution or size changed.
pub fn monitors_changed(prev: &[MonitorDisplay], next: &[MonitorDisplay]) -> bool {
    if prev.len() != next.len() {
        return true;
    }
    prev.iter().any(|p| {
        let pid = p.effective_id();
        !next.iter().any(|n| {
            n.effective_id() == pid
                && n.x == p.x
                && n.y == p.y
                && n.width == p.width
                && n.height == p.height
                && n.mm == p.mm
        })
    })
}

/// If monitors changed on either PC, falls back to a preset placement on the previously used side.
pub fn handle_monitor_change_fallback(
    prev_main: &[MonitorDisplay],
    next_main: &[MonitorDisplay],
    prev_linked: &[MonitorDisplay],
    next_linked: &[MonitorDisplay],
    prev: Placed,
    prev_side: Option<Edge>,
) -> Option<(Placed, Edge)> {
    let main_changed = !prev_main.is_empty() && monitors_changed(prev_main, next_main);
    let linked_changed = !prev_linked.is_empty() && monitors_changed(prev_linked, next_linked);
    if !main_changed && !linked_changed {
        return None;
    }
    let side = prev_side.unwrap_or_else(|| {
        let ref_main = if prev_main.is_empty() {
            next_main
        } else {
            prev_main
        };
        let ref_linked = if prev_linked.is_empty() {
            next_linked
        } else {
            prev_linked
        };
        rects(ref_main, ref_linked, prev.unit).map_or(Edge::Right, |(main, linked)| {
            infer_placement_side(&main, &linked, prev.origin)
        })
    });
    let next = layout(next_main, next_linked);
    let placed = Placed {
        origin: preset_remote_origin(&next.main, &next.linked, side),
        unit: next.unit,
    };
    Some((placed, side))
}

pub fn is_in_seam_deadzone(start: i32, end: i32, perp: i32, deadzone_px: i32) -> bool {
    let len = (end - start).max(0);
    let dz = deadzone_px.max(0).min((len - 1).max(0) / 2);
    perp < start + dz || perp >= end - dz
}

/// The corner dead zone of a seam: at its ends, or, when the edge is open beyond it, at the
/// ends of the open part that are corners of the monitor.
fn is_in_crossing_deadzone(
    mon: &MonitorDisplay,
    side: Edge,
    (start, end): (i32, i32),
    open: Option<[i32; 2]>,
    perp: i32,
    deadzone_px: i32,
) -> bool {
    let Some([low, high]) = open else {
        return is_in_seam_deadzone(start, end, perp, deadzone_px);
    };
    let (first, len) = along_edge(mon, side);
    // Capped by the open part, so that a short one keeps a middle.
    let dz = deadzone_px.max(0).min((high - low - 1).max(0) / 2);
    (low == first && perp < low + dz) || (high == first + len && perp >= high - dz)
}

/// Pure controller-side per-seam edge detection.
/// Triggers only from Main-monitor edge segments covered by a seam (and outside per-seam deadzone).
pub fn detect_controller_edge_seams(
    pt: (i32, i32),
    main_monitors: &[MonitorDisplay],
    linked_monitors: &[MonitorDisplay],
    seams: &[Seam],
    deadzone_px: i32,
) -> Option<ControllerSeamHit> {
    if seams.is_empty() {
        return None;
    }
    let (idx, main_mon) = monitor_at_point(main_monitors, pt.0, pt.1)
        .or_else(|| nearest_monitor(main_monitors, pt.0, pt.1))?;
    let right = main_mon.x + main_mon.width;
    let bottom = main_mon.y + main_mon.height;
    let clamped = (
        pt.0.clamp(main_mon.x, right - 1),
        pt.1.clamp(main_mon.y, bottom - 1),
    );
    let main_id = main_mon.effective_id();

    let linked_union = union_rect(linked_monitors);

    let overshoot = |side: Edge| -> i32 {
        match side {
            Edge::Right => (pt.0 - (right - 1)).max(0),
            Edge::Left => (main_mon.x - pt.0).max(0),
            Edge::Top => (main_mon.y - pt.1).max(0),
            Edge::Bottom => (pt.1 - (bottom - 1)).max(0),
        }
    };

    let mut best: Option<(i32, ControllerSeamHit)> = None;
    for (seam_index, seam) in seams.iter().enumerate() {
        if seam.main_monitor_id != main_id {
            continue;
        }
        let (at_edge, perp, neighbor) = match seam.side {
            Edge::Right => (clamped.0 >= right - 2, clamped.1, (right, clamped.1)),
            Edge::Left => (
                clamped.0 < main_mon.x + 2,
                clamped.1,
                (main_mon.x - 1, clamped.1),
            ),
            Edge::Top => (
                clamped.1 < main_mon.y + 2,
                clamped.0,
                (clamped.0, main_mon.y - 1),
            ),
            Edge::Bottom => (clamped.1 >= bottom - 2, clamped.0, (clamped.0, bottom)),
        };
        if !at_edge {
            continue;
        }
        if monitor_at_point(main_monitors, neighbor.0, neighbor.1).is_some() {
            continue;
        }
        let range = (seam.start, seam.end);
        let [low, high] = seam.open.unwrap_or([seam.start, seam.end]);
        if perp < low || perp >= high {
            continue;
        }
        if is_in_crossing_deadzone(main_mon, seam.side, range, seam.open, perp, deadzone_px) {
            continue;
        }
        let Some(linked_mon) = linked_monitors
            .iter()
            .find(|l| l.effective_id() == seam.linked_monitor_id)
        else {
            continue;
        };

        // Outside the seam but on the open edge: the seam's nearest end.
        let there = carry(perp, range, (seam.linked_start, seam.linked_end));
        let (mon_first, mon_len) = along_edge(linked_mon, seam.side);
        let (union_first, union_len) = match seam.side {
            Edge::Left | Edge::Right => (linked_union.y, linked_union.height),
            Edge::Top | Edge::Bottom => (linked_union.x, linked_union.width),
        };
        let along_px = (there - mon_first).clamp(0, (mon_len - 1).max(0));
        let relative_y = ((there - union_first) as f32 / union_len.max(1) as f32).clamp(0.0, 1.0);

        let score = overshoot(seam.side);
        let hit = ControllerSeamHit {
            main_monitor_index: idx,
            seam_index,
            seam: seam.clone(),
            target_monitor: seam.linked_monitor_id.clone(),
            along_px,
            relative_y,
        };
        if best.as_ref().is_none_or(|(bscore, _)| score > *bscore) {
            best = Some((score, hit));
        }
    }

    best.map(|(_, h)| h)
}

/// Maps `CursorEnter` onto the receiver's coordinates: uses `(target_monitor, along_px)`
/// when present and the target monitor exists, otherwise falls back to SPEC-23 `map_cursor_enter`.
pub fn map_cursor_enter_spec24(
    monitors: &[MonitorDisplay],
    entry_edge: Edge,
    relative_y: f32,
    target_monitor: Option<&str>,
    along_px: Option<i32>,
) -> (i32, i32) {
    if let (Some(mon_id), Some(along)) = (target_monitor, along_px) {
        if let Some(chosen) = monitors.iter().find(|m| m.effective_id() == mon_id) {
            let w = chosen.width.max(1);
            let h = chosen.height.max(1);
            return match entry_edge {
                Edge::Left => (
                    (chosen.x + 2).min(chosen.x + w - 1),
                    (chosen.y + along).clamp(chosen.y, chosen.y + h - 1),
                ),
                Edge::Right => (
                    (chosen.x + w - 3).max(chosen.x),
                    (chosen.y + along).clamp(chosen.y, chosen.y + h - 1),
                ),
                Edge::Top => (
                    (chosen.x + along).clamp(chosen.x, chosen.x + w - 1),
                    (chosen.y + 2).min(chosen.y + h - 1),
                ),
                Edge::Bottom => (
                    (chosen.x + along).clamp(chosen.x, chosen.x + w - 1),
                    (chosen.y + h - 3).max(chosen.y),
                ),
            };
        }
    }
    map_cursor_enter(monitors, entry_edge, relative_y)
}

/// Pure receiver-side authoritative cursor step using SPEC-24 `LinkedSeam`s.
/// Returns only when crossing a Linked-monitor edge segment covered by a seam (after dwell/deadzone);
/// crossing any non-seam edge clamps inside the monitor layout.
#[allow(clippy::too_many_arguments)]
pub fn receiver_step_with_seams(
    cursor: (i32, i32),
    delta: (i32, i32),
    monitors: &[MonitorDisplay],
    seams: &[LinkedSeam],
    dwell_ms: u32,
    deadzone_px: i32,
    dwell_seam: &mut Option<usize>,
    dwell_start_ms: &mut Option<u64>,
    now_ms: u64,
) -> ReceiverSeamStep {
    let next = (
        cursor.0.saturating_add(delta.0),
        cursor.1.saturating_add(delta.1),
    );
    let Some((_, cur_mon)) = monitor_at_point(monitors, cursor.0, cursor.1)
        .or_else(|| nearest_monitor(monitors, cursor.0, cursor.1))
    else {
        *dwell_seam = None;
        *dwell_start_ms = None;
        return ReceiverSeamStep::Move(next);
    };

    let cur_right = cur_mon.x + cur_mon.width;
    let cur_bottom = cur_mon.y + cur_mon.height;
    let cur_id = cur_mon.effective_id();

    let mut crossings: [(Edge, i32, i32, bool); 4] = [
        (
            Edge::Left,
            next.1.clamp(cur_mon.y, cur_bottom - 1),
            cur_mon.x - next.0,
            next.0 < cur_mon.x,
        ),
        (
            Edge::Right,
            next.1.clamp(cur_mon.y, cur_bottom - 1),
            next.0 - (cur_right - 1),
            next.0 >= cur_right,
        ),
        (
            Edge::Top,
            next.0.clamp(cur_mon.x, cur_right - 1),
            cur_mon.y - next.1,
            next.1 < cur_mon.y,
        ),
        (
            Edge::Bottom,
            next.0.clamp(cur_mon.x, cur_right - 1),
            next.1 - (cur_bottom - 1),
            next.1 >= cur_bottom,
        ),
    ];
    // Prefer the axis with larger overshoot when crossing near a corner.
    crossings.sort_by_key(|b| std::cmp::Reverse(b.2));

    let mut matched_seam: Option<(usize, Edge, i32, &LinkedSeam)> = None;
    for (edge, perp, _, is_crossed) in crossings {
        if !is_crossed {
            continue;
        }
        let has_beyond = match edge {
            Edge::Left => monitors.iter().any(|m| {
                m.width > 0
                    && m.height > 0
                    && m.x < cur_mon.x
                    && perp >= m.y
                    && perp < m.y + m.height
            }),
            Edge::Right => monitors.iter().any(|m| {
                m.width > 0
                    && m.height > 0
                    && (m.x + m.width) > cur_right
                    && m.x > cur_mon.x
                    && perp >= m.y
                    && perp < m.y + m.height
            }),
            Edge::Top => monitors.iter().any(|m| {
                m.width > 0
                    && m.height > 0
                    && m.y < cur_mon.y
                    && perp >= m.x
                    && perp < m.x + m.width
            }),
            Edge::Bottom => monitors.iter().any(|m| {
                m.width > 0
                    && m.height > 0
                    && (m.y + m.height) > cur_bottom
                    && m.y > cur_mon.y
                    && perp >= m.x
                    && perp < m.x + m.width
            }),
        };
        if has_beyond {
            continue;
        }

        if let Some((idx, seam)) = seams.iter().enumerate().find(|(_, s)| {
            s.linked_monitor_id == cur_id
                && Edge::from_str(&s.side) == Some(edge)
                && perp >= s.open.map_or(s.start, |open| open[0])
                && perp < s.open.map_or(s.end, |open| open[1])
        }) {
            matched_seam = Some((idx, edge, perp, seam));
            break;
        }
    }

    if let Some((seam_idx, edge, perp, seam)) = matched_seam {
        let range = (seam.start, seam.end);
        if !is_in_crossing_deadzone(cur_mon, edge, range, seam.open, perp, deadzone_px) {
            let ready = if dwell_ms == 0 {
                true
            } else {
                if *dwell_seam != Some(seam_idx) {
                    *dwell_seam = Some(seam_idx);
                    *dwell_start_ms = Some(now_ms);
                }
                let start = *dwell_start_ms.get_or_insert(now_ms);
                now_ms.saturating_sub(start) >= dwell_ms as u64
            };
            if ready {
                *dwell_seam = None;
                *dwell_start_ms = None;
                let union = union_rect(monitors);
                let relative_y = match edge {
                    Edge::Left | Edge::Right => {
                        ((perp - union.y) as f32 / union.height.max(1) as f32).clamp(0.0, 1.0)
                    }
                    Edge::Top | Edge::Bottom => {
                        ((perp - union.x) as f32 / union.width.max(1) as f32).clamp(0.0, 1.0)
                    }
                };
                return ReceiverSeamStep::Return {
                    edge,
                    relative_y,
                    target_monitor: Some(seam.main_monitor_id.clone()),
                    along_px: Some(seam.along_px(perp)),
                };
            }
        } else {
            *dwell_seam = None;
            *dwell_start_ms = None;
        }
    } else {
        *dwell_seam = None;
        *dwell_start_ms = None;
    }

    let Some((_, target_mon)) = nearest_monitor(monitors, next.0, next.1) else {
        return ReceiverSeamStep::Move(next);
    };
    let clamped_x = next
        .0
        .clamp(target_mon.x, target_mon.x + target_mon.width - 1);
    let clamped_y = next
        .1
        .clamp(target_mon.y, target_mon.y + target_mon.height - 1);
    ReceiverSeamStep::Move((clamped_x, clamped_y))
}

/// Maps `CursorReturn` back onto the Main PC controller cursor position.
/// Uses `(target_monitor, along_px, return_edge.opposite())` when present,
/// otherwise falls back to SPEC-23 `map_return_position`.
#[allow(clippy::too_many_arguments)]
pub fn map_controller_return_pos(
    main_monitors: &[MonitorDisplay],
    target_monitor: Option<&str>,
    return_edge: Edge,
    along_px: Option<i32>,
    fallback_mon: &MonitorDisplay,
    peer_union: &ScreenRect,
    link_edge: Edge,
    offset_x: i32,
    offset_y: i32,
    relative_y: f32,
) -> (i32, i32) {
    if let (Some(mon_id), Some(along)) = (target_monitor, along_px) {
        if let Some(mon) = main_monitors.iter().find(|m| m.effective_id() == mon_id) {
            let main_side = return_edge.opposite();
            let w = mon.width.max(1);
            let h = mon.height.max(1);
            return match main_side {
                Edge::Right => (
                    (mon.x + w - 3).max(mon.x),
                    (mon.y + along).clamp(mon.y, mon.y + h - 1),
                ),
                Edge::Left => (
                    (mon.x + 2).min(mon.x + w - 1),
                    (mon.y + along).clamp(mon.y, mon.y + h - 1),
                ),
                Edge::Top => (
                    (mon.x + along).clamp(mon.x, mon.x + w - 1),
                    (mon.y + 2).min(mon.y + h - 1),
                ),
                Edge::Bottom => (
                    (mon.x + along).clamp(mon.x, mon.x + w - 1),
                    (mon.y + h - 3).max(mon.y),
                ),
            };
        }
    }
    map_return_position(
        main_monitors,
        fallback_mon,
        peer_union,
        link_edge,
        offset_x,
        offset_y,
        relative_y,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackedKey {
    pub key_code: u16,
    pub scan_code: u16,
    pub extended: bool,
}

#[derive(Debug, Default)]
pub struct PressedInputTracker {
    keys: Vec<TrackedKey>,
    buttons_mask: u8,
}

impl PressedInputTracker {
    pub fn new() -> Self {
        Self {
            keys: Vec::with_capacity(32),
            buttons_mask: 0,
        }
    }

    pub fn record_key(
        &mut self,
        key_code: u16,
        scan_code: u16,
        is_down: bool,
        extended: bool,
        is_injected: bool,
    ) {
        if is_injected {
            return;
        }
        if is_down {
            if !self
                .keys
                .iter()
                .any(|k| k.key_code == key_code && k.extended == extended)
            {
                self.keys.push(TrackedKey {
                    key_code,
                    scan_code,
                    extended,
                });
            }
        } else {
            self.keys
                .retain(|k| !(k.key_code == key_code && k.extended == extended));
        }
    }

    pub fn record_button(&mut self, button: u8, is_down: bool) {
        if !(1..=5).contains(&button) {
            return;
        }
        let bit = 1u8 << (button - 1);
        if is_down {
            self.buttons_mask |= bit;
        } else {
            self.buttons_mask &= !bit;
        }
    }

    pub fn any_button_down(&self) -> bool {
        self.buttons_mask != 0
    }

    pub fn held_keys(&self) -> &[TrackedKey] {
        &self.keys
    }

    pub fn release_keys(&mut self) -> Vec<TrackedKey> {
        std::mem::take(&mut self.keys)
    }

    pub fn release_all(&mut self) -> (Vec<TrackedKey>, Vec<u8>) {
        let keys = std::mem::take(&mut self.keys);
        let mut buttons = Vec::new();
        for b in 1..=5u8 {
            if (self.buttons_mask & (1u8 << (b - 1))) != 0 {
                buttons.push(b);
            }
        }
        self.buttons_mask = 0;
        (keys, buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, x: i32, y: i32, w: i32, h: i32, primary: bool) -> MonitorDisplay {
        MonitorDisplay {
            id: id.to_string(),
            device_name: id.to_string(),
            x,
            y,
            width: w,
            height: h,
            is_primary: primary,
            mm: None,
        }
    }

    // Verification 4.1: Receiver step
    #[test]
    fn receiver_step_inside_move() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        assert_eq!(
            receiver_step((500, 500), (25, -40), &mons, Edge::Left),
            ReceiverStep::Move((525, 460))
        );
    }

    #[test]
    fn receiver_step_clamps_at_non_entry_edges() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        // Entry is Left, moving past Right/Top/Bottom clamps inside monitor
        assert_eq!(
            receiver_step((1910, 500), (50, 0), &mons, Edge::Left),
            ReceiverStep::Move((1919, 500))
        );
        assert_eq!(
            receiver_step((500, 10), (0, -30), &mons, Edge::Left),
            ReceiverStep::Move((500, 0))
        );
        assert_eq!(
            receiver_step((500, 1070), (0, 30), &mons, Edge::Left),
            ReceiverStep::Move((500, 1079))
        );
    }

    #[test]
    fn receiver_step_returns_through_entry_edge() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        assert_eq!(
            receiver_step((5, 540), (-10, 0), &mons, Edge::Left),
            ReceiverStep::Return {
                edge: Edge::Left,
                relative_y: 0.5,
            }
        );
        assert_eq!(
            receiver_step((1915, 270), (10, 0), &mons, Edge::Right),
            ReceiverStep::Return {
                edge: Edge::Right,
                relative_y: 0.25,
            }
        );
    }

    #[test]
    fn receiver_step_multi_monitor_different_heights() {
        // Mon1: [0..1920, 0..1080], Mon2: [1920..3840, 200..1280]
        let mons = vec![
            mon("1", 0, 0, 1920, 1080, true),
            mon("2", 1920, 200, 1920, 1080, false),
        ];

        // Crossing from Mon2 into Mon1 where both overlap in Y (y=500) -> moves onto Mon1, no return
        assert_eq!(
            receiver_step((1925, 500), (-15, 0), &mons, Edge::Left),
            ReceiverStep::Move((1910, 500))
        );

        // Moving left from Mon2 below Mon1's bottom (y=1150): Mon2 does NOT touch
        // the left union edge (x=1920 != 0), so it clamps and must NOT return.
        assert_eq!(
            receiver_step((1925, 1150), (-15, 0), &mons, Edge::Left),
            ReceiverStep::Move((1920, 1150))
        );

        // Moving left from Mon1 (which touches x=0) returns normally.
        match receiver_step((5, 500), (-15, 0), &mons, Edge::Left) {
            ReceiverStep::Return { edge, relative_y } => {
                assert_eq!(edge, Edge::Left);
                let expected = 500.0 / 1280.0;
                assert!((relative_y - expected).abs() < 1e-4);
            }
            other => panic!("expected Return, got {other:?}"),
        }

        // Moving right from Mon1 above Mon2's top (y=100) -> non-entry edge -> clamps to Mon1
        assert_eq!(
            receiver_step((1910, 100), (20, 0), &mons, Edge::Left),
            ReceiverStep::Move((1919, 100))
        );
    }

    #[test]
    fn receiver_step_gap_between_monitors() {
        // 80px horizontal gap between Mon1 [0..1920] and Mon2 [2000..3920]
        let mons = vec![
            mon("1", 0, 0, 1920, 1080, true),
            mon("2", 2000, 0, 1920, 1080, false),
        ];

        // Moving left from Mon2 across the gap does NOT return (Mon1 is beyond at y=500);
        // clamps to nearest monitor rect (Mon1 when closer to Mon1, Mon2 when closer to Mon2).
        assert_eq!(
            receiver_step((2005, 500), (-50, 0), &mons, Edge::Left),
            ReceiverStep::Move((1919, 500))
        );
        assert_eq!(
            receiver_step((2005, 500), (-10, 0), &mons, Edge::Left),
            ReceiverStep::Move((2000, 500))
        );
    }

    // Verification 4.2: Controller edge detection
    #[test]
    fn controller_edge_detect_non_rectangular_and_shorter_side() {
        // Primary [0..1920, 0..1080], shorter side monitor [1920..3200, 300..1020]
        let mons = vec![
            mon("1", 0, 0, 1920, 1080, true),
            mon("2", 1920, 300, 1280, 720, false),
        ];

        // At right edge of Mon1 where Mon2 IS adjacent (y=500): must NOT leap
        assert_eq!(
            detect_controller_edge((1919, 500), &mons, Edge::Right, 48),
            None
        );

        // At right edge of Mon1 ABOVE Mon2 (y=150): Mon1 is NOT a right-edge monitor (1920 != 3200) -> must NOT leap!
        assert_eq!(
            detect_controller_edge((1919, 150), &mons, Edge::Right, 48),
            None
        );

        // At right edge of Mon2 (x=3199, y=660): leaps with relative_y of Mon2!
        let hit2 = detect_controller_edge((3199, 660), &mons, Edge::Right, 48).unwrap();
        assert_eq!(hit2.0, 1);
        assert!((hit2.1 - (360.0 / 720.0)).abs() < 1e-4);

        // Away from edge (> 2 px inside): no leap
        assert_eq!(
            detect_controller_edge((3197, 660), &mons, Edge::Right, 48),
            None
        );
    }

    #[test]
    fn controller_edge_detects_proposed_point_past_the_screen_edge() {
        // Low-level hooks report the unclamped proposed position when pushing past the edge.
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        let hit = detect_controller_edge((1935, 540), &mons, Edge::Right, 48).unwrap();
        assert_eq!(hit.0, 0);
        assert!((hit.1 - 0.5).abs() < 1e-3);
        assert!(detect_controller_edge((-12, 540), &mons, Edge::Left, 48).is_some());
        // Past the edge but inside the corner deadzone: still no leap.
        assert_eq!(
            detect_controller_edge((1935, 5), &mons, Edge::Right, 48),
            None
        );
        // Past the bottom while linked on the right: not an edge hit.
        assert_eq!(
            detect_controller_edge((900, 1100), &mons, Edge::Right, 48),
            None
        );
    }

    #[test]
    fn controller_edge_detect_deadzone() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        // Top and bottom 48px deadzones block leap
        assert_eq!(
            detect_controller_edge((1919, 10), &mons, Edge::Right, 48),
            None
        );
        assert_eq!(
            detect_controller_edge((1919, 47), &mons, Edge::Right, 48),
            None
        );
        assert_eq!(
            detect_controller_edge((1919, 1032), &mons, Edge::Right, 48),
            None
        );
        assert_eq!(
            detect_controller_edge((1919, 1079), &mons, Edge::Right, 48),
            None
        );
        // Just inside active region
        assert!(detect_controller_edge((1919, 48), &mons, Edge::Right, 48).is_some());
        assert!(detect_controller_edge((1919, 1031), &mons, Edge::Right, 48).is_some());
    }

    // Verification 4.3: Receiver mapping of CursorEnter
    #[test]
    fn map_cursor_enter_picks_correct_monitor_and_offsets_two_px() {
        let mons = vec![
            mon("left", 0, 0, 1920, 1080, true),
            mon("right", 1920, 300, 1920, 1080, false),
        ];

        // Entering Left at relative_y=0.25 -> mapped_y = 345, only "left" touches left edge
        let p1 = map_cursor_enter(&mons, Edge::Left, 0.25);
        assert_eq!(p1, (2, 345));

        // Entering Left at relative_y=0.9 -> mapped_y = 1242, clamps to "left" bottom (1079), never "right"
        let p2 = map_cursor_enter(&mons, Edge::Left, 0.9);
        assert_eq!(p2, (2, 1079));

        // Entering Right at relative_y=0.5 -> mapped_y = 690, rightmost monitor ("right")
        let p3 = map_cursor_enter(&mons, Edge::Right, 0.5);
        assert_eq!(p3, (3837, 690));
    }

    // Verification 4.4: Pressed-key tracker
    #[test]
    fn pressed_input_tracker_lifecycle_and_injected_ignored() {
        let mut tracker = PressedInputTracker::new();
        tracker.record_key(0xA2, 0x1D, true, false, false); // LCtrl down
        tracker.record_key(0x41, 0x1E, true, false, false); // 'A' down
                                                            // Injected events must be ignored
        tracker.record_key(0x42, 0x30, true, false, true);
        tracker.record_key(0x41, 0x1E, false, false, true);
        assert_eq!(tracker.held_keys().len(), 2);

        // Real 'A' up removes only 'A'
        tracker.record_key(0x41, 0x1E, false, false, false);
        assert_eq!(
            tracker.held_keys(),
            &[TrackedKey {
                key_code: 0xA2,
                scan_code: 0x1D,
                extended: false
            }]
        );

        tracker.record_button(1, true);
        tracker.record_button(3, true);
        assert!(tracker.any_button_down());

        let (keys, buttons) = tracker.release_all();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].key_code, 0xA2);
        assert_eq!(buttons, vec![1, 3]);
        assert!(tracker.held_keys().is_empty());
        assert!(!tracker.any_button_down());
    }

    #[test]
    fn controller_return_pos_places_two_px_inside_edge() {
        let m = mon("1", 0, 0, 1920, 1080, true);
        assert_eq!(controller_return_pos(&m, Edge::Right, 0.5), (1917, 540));
        assert_eq!(controller_return_pos(&m, Edge::Left, 0.5), (2, 540));
        assert_eq!(
            detect_controller_edge((1917, 540), std::slice::from_ref(&m), Edge::Right, 48),
            None
        );
        assert_eq!(detect_controller_edge((2, 540), &[m], Edge::Left, 48), None);
    }

    #[test]
    fn offset_mapping_leap_and_return_left_right_top_bottom() {
        let ctrl_mons = vec![mon("c1", 0, 0, 1920, 1080, true)];
        let ctrl_union = union_rect(&ctrl_mons);
        let peer_mons = vec![mon("p1", 0, 0, 1920, 1080, true)];
        let peer_union = union_rect(&peer_mons);

        // 1) Right edge with offset_y = +300: controller y=540 aligns with peer y=240.
        let rel_r = map_leap_relative_y((1919, 540), &ctrl_union, &peer_union, Edge::Right, 0, 300);
        let enter_r = map_cursor_enter(&peer_mons, Edge::Left, rel_r);
        assert_eq!(enter_r, (2, 240));
        let ReceiverStep::Return {
            relative_y: ret_rel_r,
            ..
        } = receiver_step((2, 240), (-10, 0), &peer_mons, Edge::Left)
        else {
            panic!("expected Return");
        };
        let back_r = map_return_position(
            &ctrl_mons,
            &ctrl_mons[0],
            &peer_union,
            Edge::Right,
            0,
            300,
            ret_rel_r,
        );
        assert_eq!(back_r, (1917, 540));

        // 2) Left edge with offset_y = -200: controller y=400 aligns with peer y=600.
        let rel_l = map_leap_relative_y((0, 400), &ctrl_union, &peer_union, Edge::Left, 0, -200);
        let enter_l = map_cursor_enter(&peer_mons, Edge::Right, rel_l);
        assert_eq!(enter_l, (1917, 600));
        let ReceiverStep::Return {
            relative_y: ret_rel_l,
            ..
        } = receiver_step((1917, 600), (10, 0), &peer_mons, Edge::Right)
        else {
            panic!("expected Return");
        };
        let back_l = map_return_position(
            &ctrl_mons,
            &ctrl_mons[0],
            &peer_union,
            Edge::Left,
            0,
            -200,
            ret_rel_l,
        );
        assert_eq!(back_l, (2, 400));

        // 3) Top edge with offset_x = +400: controller x=1000 aligns with peer x=600.
        let rel_t = map_leap_relative_y((1000, 0), &ctrl_union, &peer_union, Edge::Top, 400, 0);
        let enter_t = map_cursor_enter(&peer_mons, Edge::Bottom, rel_t);
        assert_eq!(enter_t, (600, 1077));
        let ReceiverStep::Return {
            relative_y: ret_rel_t,
            ..
        } = receiver_step((600, 1077), (0, 10), &peer_mons, Edge::Bottom)
        else {
            panic!("expected Return");
        };
        let back_t = map_return_position(
            &ctrl_mons,
            &ctrl_mons[0],
            &peer_union,
            Edge::Top,
            400,
            0,
            ret_rel_t,
        );
        assert_eq!(back_t, (1000, 2));

        // 4) Bottom edge with offset_x = -300: controller x=500 aligns with peer x=800.
        let rel_b =
            map_leap_relative_y((500, 1079), &ctrl_union, &peer_union, Edge::Bottom, -300, 0);
        let enter_b = map_cursor_enter(&peer_mons, Edge::Top, rel_b);
        assert_eq!(enter_b, (800, 2));
        let ReceiverStep::Return {
            relative_y: ret_rel_b,
            ..
        } = receiver_step((800, 2), (0, -10), &peer_mons, Edge::Top)
        else {
            panic!("expected Return");
        };
        let back_b = map_return_position(
            &ctrl_mons,
            &ctrl_mons[0],
            &peer_union,
            Edge::Bottom,
            -300,
            0,
            ret_rel_b,
        );
        assert_eq!(back_b, (500, 1077));

        // 5) Out-of-span return clamps to controller edge monitor.
        // With offset_y = +500, peer bottom (rel=1.0 -> 1580) clamps to 1079 on ctrl_mons[0].
        assert_eq!(
            map_return_position(
                &ctrl_mons,
                &ctrl_mons[0],
                &peer_union,
                Edge::Right,
                0,
                500,
                1.0
            ),
            (1917, 1079)
        );
        // With offset_x = -500, peer left (rel=0.0 -> -500) clamps to 0 on ctrl_mons[0].
        assert_eq!(
            map_return_position(
                &ctrl_mons,
                &ctrl_mons[0],
                &peer_union,
                Edge::Bottom,
                -500,
                0,
                0.0
            ),
            (0, 1077)
        );
    }

    #[test]
    fn offset_mapping_multi_monitor_controller_picks_outer_edge_monitor() {
        // Controller has [0..1920, 0..1080] and shorter [1920..3200, 300..1020]
        let ctrl_mons = vec![
            mon("c1", 0, 0, 1920, 1080, true),
            mon("c2", 1920, 300, 1280, 720, false),
        ];
        let peer_union = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // Returning at y=600 (offset_y=0) hits c2 (right-edge monitor) -> x = 3197.
        assert_eq!(
            map_return_position(
                &ctrl_mons,
                &ctrl_mons[0],
                &peer_union,
                Edge::Right,
                0,
                0,
                600.0 / 1080.0
            ),
            (3197, 600)
        );
        // Returning at y=150 (above c2) clamps to c2's top (300) and never lands on non-edge c1.
        assert_eq!(
            map_return_position(
                &ctrl_mons,
                &ctrl_mons[0],
                &peer_union,
                Edge::Right,
                0,
                0,
                150.0 / 1080.0
            ),
            (3197, 300)
        );
    }

    // Fix 1 tests: return dwell and corner deadzone
    #[test]
    fn receiver_step_dwell_zero_returns_immediately() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        let mut dwell_start = None;
        assert_eq!(
            receiver_step_with_dwell(
                (5, 540),
                (-10, 0),
                &mons,
                Edge::Left,
                0,
                48,
                &mut dwell_start,
                1000
            ),
            ReceiverStep::Return {
                edge: Edge::Left,
                relative_y: 0.5,
            }
        );
        assert_eq!(dwell_start, None);
    }

    #[test]
    fn receiver_step_dwell_holds_at_edge_until_elapsed_then_returns() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        let mut dwell_start = None;

        // First push against Left edge starts timer and holds cursor at x=0.
        assert_eq!(
            receiver_step_with_dwell(
                (5, 540),
                (-10, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1000
            ),
            ReceiverStep::Move((0, 540))
        );
        assert_eq!(dwell_start, Some(1000));

        // Still pushing before 120 ms elapsed: held at edge.
        assert_eq!(
            receiver_step_with_dwell(
                (0, 540),
                (-8, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1080
            ),
            ReceiverStep::Move((0, 540))
        );
        assert_eq!(dwell_start, Some(1000));

        // At 120 ms elapsed: returns and clears timer.
        assert_eq!(
            receiver_step_with_dwell(
                (0, 540),
                (-4, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1120
            ),
            ReceiverStep::Return {
                edge: Edge::Left,
                relative_y: 0.5,
            }
        );
        assert_eq!(dwell_start, None);
    }

    #[test]
    fn receiver_step_dwell_moving_away_resets_timer() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        let mut dwell_start = None;

        assert_eq!(
            receiver_step_with_dwell(
                (2, 540),
                (-10, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1000
            ),
            ReceiverStep::Move((0, 540))
        );
        assert_eq!(dwell_start, Some(1000));

        // Moving away from the edge resets timer.
        assert_eq!(
            receiver_step_with_dwell(
                (0, 540),
                (6, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1050
            ),
            ReceiverStep::Move((6, 540))
        );
        assert_eq!(dwell_start, None);

        // Pushing again at t=1150 starts a fresh timer instead of returning immediately.
        assert_eq!(
            receiver_step_with_dwell(
                (6, 540),
                (-12, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1150
            ),
            ReceiverStep::Move((0, 540))
        );
        assert_eq!(dwell_start, Some(1150));

        // Returns 120 ms after the new push started (t=1270).
        assert_eq!(
            receiver_step_with_dwell(
                (0, 540),
                (-5, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1270
            ),
            ReceiverStep::Return {
                edge: Edge::Left,
                relative_y: 0.5,
            }
        );
    }

    #[test]
    fn receiver_step_deadzone_blocks_return_and_resets_dwell() {
        let mons = vec![mon("1", 0, 0, 1920, 1080, true)];
        let mut dwell_start = Some(500);

        // Top 48px deadzone on Left edge blocks even with dwell=0 or elapsed dwell.
        assert_eq!(
            receiver_step_with_dwell(
                (2, 20),
                (-10, 0),
                &mons,
                Edge::Left,
                120,
                48,
                &mut dwell_start,
                1000
            ),
            ReceiverStep::Move((0, 20))
        );
        assert_eq!(dwell_start, None);

        // Bottom 48px deadzone on Right edge blocks even with dwell=0.
        assert_eq!(
            receiver_step_with_dwell(
                (1918, 1050),
                (10, 0),
                &mons,
                Edge::Right,
                0,
                48,
                &mut dwell_start,
                1000
            ),
            ReceiverStep::Move((1919, 1050))
        );

        // Left/Right 48px deadzones on Top and Bottom edges block return.
        assert_eq!(
            receiver_step_with_dwell(
                (30, 2),
                (0, -10),
                &mons,
                Edge::Top,
                0,
                48,
                &mut dwell_start,
                1000
            ),
            ReceiverStep::Move((30, 0))
        );
        assert_eq!(
            receiver_step_with_dwell(
                (1900, 1078),
                (0, 10),
                &mons,
                Edge::Bottom,
                0,
                48,
                &mut dwell_start,
                1000
            ),
            ReceiverStep::Move((1900, 1079))
        );

        // Just outside deadzone on Top edge works after dwell.
        assert_eq!(
            receiver_step_with_dwell(
                (48, 2),
                (0, -10),
                &mons,
                Edge::Top,
                80,
                48,
                &mut dwell_start,
                2000
            ),
            ReceiverStep::Move((48, 0))
        );
        assert_eq!(dwell_start, Some(2000));
        assert!(matches!(
            receiver_step_with_dwell(
                (48, 0),
                (0, -5),
                &mons,
                Edge::Top,
                80,
                48,
                &mut dwell_start,
                2080
            ),
            ReceiverStep::Return {
                edge: Edge::Top,
                ..
            }
        ));
    }

    // Fix 3 tests: edge monitors only
    #[test]
    fn shared_edge_landscape_plus_taller_portrait_left_link() {
        // Main PC: landscape 1920x1080 at (0,0) touching left edge + taller portrait 1080x1920 at (1920,-420)
        let main_mons = vec![
            mon("landscape", 0, 0, 1920, 1080, true),
            mon("portrait", 1920, -420, 1080, 1920, false),
        ];
        // Linked PC on the left: single 1920x1920 tall monitor or 1920x1080 at offset_y=0
        let peer_union = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1920,
        };

        // Return to Main PC at heights outside landscape (y = -200 above, y = 1300 below)
        // must clamp to landscape (x = 2), NEVER land on portrait (x = 1922).
        // With offset_y = -420, rel=0.0 -> target_y = -420 + (-420) = -840; with offset_y = 0, rel=0.1 -> -228.
        let ret_above = map_return_position(
            &main_mons,
            &main_mons[0],
            &peer_union,
            Edge::Left,
            0,
            0,
            0.0, // target_y = -420 + 0 = -420 (portrait spans -420..1500, landscape spans 0..1080)
        );
        assert_eq!(ret_above, (2, 0));

        let ret_below = map_return_position(
            &main_mons,
            &main_mons[0],
            &peer_union,
            Edge::Left,
            0,
            0,
            1720.0 / 1920.0, // target_y = -420 + 1720 = 1300
        );
        assert_eq!(ret_below, (2, 1079));

        // Return inside landscape span (target_y = 540 -> rel = 960/1920 = 0.5) lands directly at (2, 540).
        let ret_mid = map_return_position(
            &main_mons,
            &main_mons[0],
            &peer_union,
            Edge::Left,
            0,
            0,
            0.5,
        );
        assert_eq!(ret_mid, (2, 540));

        // Leap from Main PC: portrait's left edge (x=1920) above/below landscape must NOT leap.
        assert_eq!(
            detect_controller_edge((1920, -200), &main_mons, Edge::Left, 48),
            None
        );
        assert_eq!(
            detect_controller_edge((1920, 1300), &main_mons, Edge::Left, 48),
            None
        );
        // Landscape's left edge (x=0) leaps normally.
        assert!(detect_controller_edge((-5, 540), &main_mons, Edge::Left, 48).is_some());

        // Receiver with the same multi-monitor layout entering on Left: clamps to landscape, never portrait.
        assert_eq!(map_cursor_enter(&main_mons, Edge::Left, 0.0), (2, 0));
        assert_eq!(map_cursor_enter(&main_mons, Edge::Left, 1.0), (2, 1079));

        // Receiver step on portrait's left edge (x=1925, y=1300) must clamp, never return.
        assert_eq!(
            receiver_step((1925, 1300), (-15, 0), &main_mons, Edge::Left),
            ReceiverStep::Move((1920, 1300))
        );
    }

    #[test]
    fn shared_edge_top_and_bottom_variants() {
        // Top-edge layout: MonA [0..1920, 0..1080] touches Top (y=0),
        // wider MonB [-400..2400, 1080..2160] is below and does NOT touch Top.
        let top_mons = vec![
            mon("top", 0, 0, 1920, 1080, true),
            mon("bottom", -400, 1080, 2800, 1080, false),
        ];
        let peer_union = ScreenRect {
            x: 0,
            y: 0,
            width: 2800,
            height: 1080,
        };

        // Return outside MonA's X span (target_x = -400 + 100 = -300, target_x = 2200) clamps to MonA [0..1919], y=2.
        assert_eq!(
            map_return_position(
                &top_mons,
                &top_mons[0],
                &peer_union,
                Edge::Top,
                0,
                0,
                100.0 / 2800.0
            ),
            (0, 2)
        );
        assert_eq!(
            map_return_position(
                &top_mons,
                &top_mons[0],
                &peer_union,
                Edge::Top,
                0,
                0,
                2600.0 / 2800.0
            ),
            (1919, 2)
        );
        // Entry on receiver clamps to MonA.
        assert_eq!(map_cursor_enter(&top_mons, Edge::Top, 0.0), (0, 2));
        assert_eq!(map_cursor_enter(&top_mons, Edge::Top, 1.0), (1919, 2));
        // Non-edge MonB top edge at x=-200 or x=2100 must NOT leap on Edge::Top.
        assert_eq!(
            detect_controller_edge((-200, 1080), &top_mons, Edge::Top, 48),
            None
        );
        assert_eq!(
            detect_controller_edge((2100, 1080), &top_mons, Edge::Top, 48),
            None
        );
        // MonA top edge leaps.
        assert!(detect_controller_edge((960, -5), &top_mons, Edge::Top, 48).is_some());

        // Bottom-edge layout: MonC [0..1920, 1080..2160] touches Bottom (y+h=2160),
        // wider MonD [-400..2400, 0..1080] is above and does NOT touch Bottom.
        let bottom_mons = vec![
            mon("upper", -400, 0, 2800, 1080, false),
            mon("lower", 0, 1080, 1920, 1080, true),
        ];
        // Return outside MonC's X span clamps to MonC [0..1919], y=2157.
        assert_eq!(
            map_return_position(
                &bottom_mons,
                &bottom_mons[1],
                &peer_union,
                Edge::Bottom,
                0,
                0,
                0.0
            ),
            (0, 2157)
        );
        assert_eq!(
            map_return_position(
                &bottom_mons,
                &bottom_mons[1],
                &peer_union,
                Edge::Bottom,
                0,
                0,
                1.0
            ),
            (1919, 2157)
        );
        // Entry on receiver clamps to MonC.
        assert_eq!(map_cursor_enter(&bottom_mons, Edge::Bottom, 0.0), (0, 2157));
        assert_eq!(
            map_cursor_enter(&bottom_mons, Edge::Bottom, 1.0),
            (1919, 2157)
        );
        // Non-edge MonD bottom edge at x=-200 or x=2100 must NOT leap on Edge::Bottom.
        assert_eq!(
            detect_controller_edge((-200, 1079), &bottom_mons, Edge::Bottom, 48),
            None
        );
        assert_eq!(
            detect_controller_edge((2100, 1079), &bottom_mons, Edge::Bottom, 48),
            None
        );
        // MonC bottom edge leaps.
        assert!(detect_controller_edge((960, 2165), &bottom_mons, Edge::Bottom, 48).is_some());
    }

    // -----------------------------------------------------------------------
    // SPEC-24 tests
    // -----------------------------------------------------------------------

    #[test]
    fn spec24_seams_tamas_layout_left_bottom_and_under_both() {
        // Main: landscape 1920x1080 at (0,0) + portrait D1 1080x1920 at (1920,-420)
        let main_portrait = vec![
            mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true),
            mon(r"\\.\DISPLAY1", 1920, -420, 1080, 1920, false),
        ];
        let linked = vec![mon(r"\\.\DISPLAY1", 0, 0, 1920, 1200, true)];

        // 1) Linked placed left of Main landscape (-1920, 0)
        let seams_left = compute_seams(&main_portrait, &linked, Point { x: -1920, y: 0 });
        assert_eq!(
            seams_left,
            vec![Seam {
                main_monitor_id: r"\\.\DISPLAY2".into(),
                linked_monitor_id: r"\\.\DISPLAY1".into(),
                side: Edge::Left,
                start: 0,
                end: 1080,
                linked_start: 0,
                linked_end: 1080,
                open: None,
            }]
        );

        // 2) Linked placed bottom of Main landscape (0, 1080):
        // touches BOTH DISPLAY2 Bottom [0..1920] AND portrait DISPLAY1 Left [1080..1500]!
        let seams_bottom = compute_seams(&main_portrait, &linked, Point { x: 0, y: 1080 });
        assert_eq!(
            seams_bottom,
            vec![
                Seam {
                    main_monitor_id: r"\\.\DISPLAY2".into(),
                    linked_monitor_id: r"\\.\DISPLAY1".into(),
                    side: Edge::Bottom,
                    start: 0,
                    end: 1920,
                    linked_start: 0,
                    linked_end: 1920,
                    open: None,
                },
                Seam {
                    main_monitor_id: r"\\.\DISPLAY1".into(),
                    linked_monitor_id: r"\\.\DISPLAY1".into(),
                    side: Edge::Left,
                    start: 1080,
                    end: 1500,
                    linked_start: 0,
                    linked_end: 420,
                    open: None,
                },
            ]
        );

        // 3) Under-both: Main landscape (0,0,1920,1080) + landscape/aligned D1 (1920,-420,1920,1500)
        // with Linked 1920x1200 spanning across x=960..2880 at y=1080 -> two Bottom seams!
        let main_aligned_bottom = vec![
            mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true),
            mon(r"\\.\DISPLAY1", 1920, -420, 1920, 1500, false),
        ];
        let seams_under_both =
            compute_seams(&main_aligned_bottom, &linked, Point { x: 960, y: 1080 });
        assert_eq!(
            seams_under_both,
            vec![
                Seam {
                    main_monitor_id: r"\\.\DISPLAY2".into(),
                    linked_monitor_id: r"\\.\DISPLAY1".into(),
                    side: Edge::Bottom,
                    start: 960,
                    end: 1920,
                    linked_start: 0,
                    linked_end: 960,
                    open: None,
                },
                Seam {
                    main_monitor_id: r"\\.\DISPLAY1".into(),
                    linked_monitor_id: r"\\.\DISPLAY1".into(),
                    side: Edge::Bottom,
                    start: 1920,
                    end: 2880,
                    linked_start: 960,
                    linked_end: 1920,
                    open: None,
                },
            ]
        );

        // Also verify landscape D1 at (1920, -420, 1920, 1080) where bottom=660:
        // Linked at (0, 1080) only touches DISPLAY2 Bottom (no gap seam to D1 at y=660).
        let main_landscape_d1 = vec![
            mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true),
            mon(r"\\.\DISPLAY1", 1920, -420, 1920, 1080, false),
        ];
        let seams_landscape_d1 =
            compute_seams(&main_landscape_d1, &linked, Point { x: 0, y: 1080 });
        assert_eq!(seams_landscape_d1.len(), 1);
        assert_eq!(seams_landscape_d1[0].main_monitor_id, r"\\.\DISPLAY2");

        // Corner touch only (0 overlap) and 1px gap produce zero seams.
        assert!(compute_seams(&main_portrait, &linked, Point { x: -1920, y: 1080 }).is_empty());
        assert!(compute_seams(&main_portrait, &linked, Point { x: -1921, y: 0 }).is_empty());
    }

    #[test]
    fn spec24_snapping_within_24px_and_rejecting_gaps_and_overlaps() {
        let main_mons = vec![
            mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true),
            mon(r"\\.\DISPLAY1", 1920, -420, 1080, 1920, false),
        ];
        let linked = vec![mon(r"\\.\DISPLAY1", 0, 0, 1920, 1200, true)];

        // Within 24px of DISPLAY2's left edge -> snaps flush to x = -1920.
        assert_eq!(
            snap_remote_origin(&main_mons, &linked, Point { x: -1905, y: 50 }, 24),
            Some(Point { x: -1920, y: 50 })
        );
        assert_eq!(
            snap_remote_origin(&main_mons, &linked, Point { x: -1940, y: 50 }, 24),
            Some(Point { x: -1920, y: 50 })
        );

        // Beyond 24px gap -> None.
        assert_eq!(
            snap_remote_origin(&main_mons, &linked, Point { x: -1950, y: 50 }, 24),
            None
        );

        // Deep overlap inside Main -> None and has_any_overlap is true.
        assert!(has_any_overlap(
            &main_mons,
            &linked,
            Point { x: 200, y: 200 }
        ));
        assert_eq!(
            snap_remote_origin(&main_mons, &linked, Point { x: 200, y: 200 }, 24),
            None
        );

        // Snapping to non-primary DISPLAY1 right edge (x = 3000) within 24px.
        assert_eq!(
            snap_remote_origin(&main_mons, &linked, Point { x: 3018, y: -200 }, 24),
            Some(Point { x: 3000, y: -200 })
        );
    }

    #[test]
    fn spec24_controller_leap_and_enter_mapping_per_seam() {
        let main_mons = vec![
            mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true),
            mon(r"\\.\DISPLAY1", 1920, -420, 1080, 1920, false),
        ];
        // Linked has two monitors: L1 (0,0,1920,1080) and L2 (1920,0,1280,1024)
        let linked_mons = vec![
            mon("L1", 0, 0, 1920, 1080, true),
            mon("L2", 1920, 0, 1280, 1024, false),
        ];
        // Place Linked below Main: origin = (0, 1080).
        // Seams:
        // - DISPLAY2 Bottom [0..1920] <-> L1 Top
        // - DISPLAY1 Left [1080..1500] <-> L1 Right
        // Wait: if we place Linked at (1000, 1500), L1 covers [1000..2920] and L2 covers [2920..4200]
        // under DISPLAY1 (bottom=1500, x=[1920..3000]):
        // - DISPLAY1 Bottom [1920..2920] <-> L1 Top
        // - DISPLAY1 Bottom [2920..3000] <-> L2 Top (80px seam!)
        let origin = Point { x: 1000, y: 1500 };
        let seams = compute_seams(&main_mons, &linked_mons, origin);
        assert_eq!(seams.len(), 2);

        // 1) Non-seam edge on DISPLAY2 Bottom (y=1085) must NOT leap.
        assert_eq!(
            detect_controller_edge_seams((500, 1085), &main_mons, &linked_mons, &seams, 48),
            None
        );

        // 2) Seam 1 deadzone at both ends [1920..1968) and [2872..2920).
        assert_eq!(
            detect_controller_edge_seams((1950, 1505), &main_mons, &linked_mons, &seams, 48),
            None
        );
        assert_eq!(
            detect_controller_edge_seams((2890, 1505), &main_mons, &linked_mons, &seams, 48),
            None
        );

        // 3) Crossing Seam 2 ([2920..3000], length=80 -> dz=39 -> active [2959..2961)) targets L2!
        let hit = detect_controller_edge_seams((2960, 1505), &main_mons, &linked_mons, &seams, 48)
            .expect("should hit L2 seam");
        assert_eq!(hit.target_monitor, "L2");
        // In L2 coords (L2 starts at main x = 1000 + 1920 = 2920): along_px = 2960 - 2920 = 40.
        assert_eq!(hit.along_px, 40);
        assert_eq!(hit.seam.side, Edge::Bottom);

        // Receiver enter mapping places cursor 2px inside L2's Top edge at x = 1920 + 40 = 1960.
        let entered = map_cursor_enter_spec24(
            &linked_mons,
            hit.seam.side.opposite(),
            hit.relative_y,
            Some(&hit.target_monitor),
            Some(hit.along_px),
        );
        assert_eq!(entered, (1960, 2));
    }

    #[test]
    fn spec24_receiver_return_per_seam_and_controller_return_mapping() {
        let main_mons = vec![
            mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true),
            mon(r"\\.\DISPLAY1", 1920, -420, 1080, 1920, false),
        ];
        let linked_mons = vec![mon("L1", 0, 0, 1920, 1200, true)];
        let origin = Point { x: 0, y: 1080 };
        // Seams:
        // - DISPLAY2 Bottom [0..1920] <-> L1 Top [0..1920]
        // - DISPLAY1 Left [1080..1500] <-> L1 Right [0..420] (in Linked coords)
        let linked_seams = compute_linked_seams(&main_mons, &linked_mons, origin, Unit::Px);
        assert_eq!(linked_seams.len(), 2);

        let mut dwell_seam = None;
        let mut dwell_start = None;

        // Crossing L1 Left (no seam) clamps!
        assert_eq!(
            receiver_step_with_seams(
                (5, 300),
                (-20, 0),
                &linked_mons,
                &linked_seams,
                0,
                48,
                &mut dwell_seam,
                &mut dwell_start,
                1000,
            ),
            ReceiverSeamStep::Move((0, 300))
        );

        // Crossing L1 Right below seam [0..420) (at y=600) clamps!
        assert_eq!(
            receiver_step_with_seams(
                (1915, 600),
                (20, 0),
                &linked_mons,
                &linked_seams,
                0,
                48,
                &mut dwell_seam,
                &mut dwell_start,
                1000,
            ),
            ReceiverSeamStep::Move((1919, 600))
        );

        // Crossing L1 Right inside deadzone [0..48) or [372..420) clamps!
        assert_eq!(
            receiver_step_with_seams(
                (1915, 400),
                (20, 0),
                &linked_mons,
                &linked_seams,
                0,
                48,
                &mut dwell_seam,
                &mut dwell_start,
                1000,
            ),
            ReceiverSeamStep::Move((1919, 400))
        );

        // Crossing L1 Right inside active seam [48..372) with dwell=100ms holds then returns to DISPLAY1!
        assert_eq!(
            receiver_step_with_seams(
                (1915, 200),
                (20, 0),
                &linked_mons,
                &linked_seams,
                100,
                48,
                &mut dwell_seam,
                &mut dwell_start,
                1000,
            ),
            ReceiverSeamStep::Move((1919, 200))
        );
        let ret = receiver_step_with_seams(
            (1919, 200),
            (10, 0),
            &linked_mons,
            &linked_seams,
            100,
            48,
            &mut dwell_seam,
            &mut dwell_start,
            1100,
        );
        let ReceiverSeamStep::Return {
            edge,
            target_monitor,
            along_px,
            relative_y,
        } = ret
        else {
            panic!("expected Return, got {ret:?}");
        };
        assert_eq!(edge, Edge::Right);
        assert_eq!(target_monitor.as_deref(), Some(r"\\.\DISPLAY1"));
        // Linked y=200 -> Main y = 1080 + 200 = 1280 -> DISPLAY1 local y = 1280 - (-420) = 1700.
        assert_eq!(along_px, Some(1700));

        // Controller maps return onto DISPLAY1's Left edge at y = -420 + 1700 = 1280.
        let pos = map_controller_return_pos(
            &main_mons,
            target_monitor.as_deref(),
            edge,
            along_px,
            &main_mons[0],
            &union_rect(&linked_mons),
            Edge::Bottom,
            0,
            0,
            relative_y,
        );
        assert_eq!(pos, (1922, 1280));
    }

    #[test]
    fn spec24_migration_from_spec23_link_preserves_behavior() {
        let main_mons = vec![mon("m1", 0, 0, 1920, 1080, true)];
        let linked_mons = vec![
            mon("l_left", -1280, 0, 1280, 720, false),
            mon("l_primary", 0, 0, 1920, 1080, true),
        ];

        // SPEC-23 Right link with offset_y = 200: linked union starts at x=1920, y=200.
        // Because linked_union.x == -1280, remote_origin.x must be 1920 - (-1280) = 3200.
        let origin_r =
            derive_remote_origin_from_link(&main_mons, &linked_mons, Edge::Right, 0, 200);
        assert_eq!(origin_r, Point { x: 3200, y: 200 });
        let seams_r = compute_seams(&main_mons, &linked_mons, origin_r);
        assert_eq!(
            seams_r,
            vec![Seam {
                main_monitor_id: "m1".into(),
                linked_monitor_id: "l_left".into(),
                side: Edge::Right,
                start: 200,
                end: 920,
                linked_start: 0,
                linked_end: 720,
                open: None,
            }]
        );

        // Explicit remote_origin supersedes link in TopologyConfig.
        let topo = TopologyConfig {
            computers: vec![],
            links: vec![crate::kvm::protocol::TopologyLink {
                from_id: "main".into(),
                from_edge: "right".into(),
                to_id: "linked".into(),
                to_edge: "left".into(),
                offset_x: Some(0),
                offset_y: Some(200),
                deadzone_px: None,
                resistance_ms: None,
            }],
            remote_origin: Some(Point { x: 0, y: 1080 }),
            origin_unit: Default::default(),
        };
        assert_eq!(
            resolve_remote_origin(&topo, &main_mons, &linked_mons, Some("main")),
            Some(px(Point { x: 0, y: 1080 }))
        );

        let legacy_topo = TopologyConfig {
            remote_origin: None,
            origin_unit: Default::default(),
            ..topo
        };
        assert_eq!(
            resolve_remote_origin(&legacy_topo, &main_mons, &linked_mons, Some("main")),
            Some(px(Point { x: 3200, y: 200 }))
        );
    }

    fn px(origin: Point) -> Placed {
        Placed {
            origin,
            unit: Unit::Px,
        }
    }

    #[test]
    fn of_two_equally_long_seams_the_first_names_the_side() {
        // A on top of the Linked PC and B left of it, 500 px each.
        let main = vec![
            mon("A", 0, 0, 500, 500, true),
            mon("B", 500, 500, 500, 500, false),
        ];
        let linked = vec![mon("L", 0, 0, 500, 500, true)];
        let origin = Point { x: 0, y: 500 };
        let seams = compute_seams(&main, &linked, origin);
        assert_eq!(
            seams
                .iter()
                .map(|s| (s.side, s.end - s.start))
                .collect::<Vec<_>>(),
            [(Edge::Bottom, 500), (Edge::Left, 500)]
        );
        assert_eq!(infer_placement_side(&main, &linked, origin), Edge::Bottom);
    }

    #[test]
    fn spec24_monitor_change_fallback_resets_to_preset_on_previous_side() {
        let prev_main = vec![
            mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true),
            mon(r"\\.\DISPLAY1", 1920, -420, 1080, 1920, false),
        ];
        let prev_linked = vec![mon("L1", 0, 0, 1920, 1200, true)];
        let prev_origin = Point { x: 3000, y: -200 }; // placed on Right of DISPLAY1

        // Unchanged -> None
        assert_eq!(
            handle_monitor_change_fallback(
                &prev_main,
                &prev_main,
                &prev_linked,
                &prev_linked,
                px(prev_origin),
                None,
            ),
            None
        );

        // Main disconnects DISPLAY1 -> falls back to preset on Right of remaining DISPLAY2!
        let next_main = vec![mon(r"\\.\DISPLAY2", 0, 0, 1920, 1080, true)];
        let (placed, side) = handle_monitor_change_fallback(
            &prev_main,
            &next_main,
            &prev_linked,
            &prev_linked,
            px(prev_origin),
            None,
        )
        .expect("fallback on main monitor removal");
        let new_origin = placed.origin;
        assert_eq!(side, Edge::Right);
        assert_eq!(placed, px(Point { x: 1920, y: 0 }));
        assert!(is_valid_placement(&next_main, &prev_linked, new_origin));

        // Linked resolution changes from 1920x1200 to 2560x1440 while placed on Top
        let next_linked = vec![mon("L1", 0, 0, 2560, 1440, true)];
        let top_origin = Point { x: 1920, y: -1620 }; // touching DISPLAY1 Top
        let (top_fallback, top_side) = handle_monitor_change_fallback(
            &prev_main,
            &prev_main,
            &prev_linked,
            &next_linked,
            px(top_origin),
            None,
        )
        .expect("fallback on linked resolution change");
        assert_eq!(top_side, Edge::Top);
        assert_eq!(top_fallback, px(Point { x: 0, y: -1860 }));
        assert!(is_valid_placement(
            &prev_main,
            &next_linked,
            top_fallback.origin
        ));
    }
}

/// A portrait monitor beside the primary that starts above it, so the Main PC's union does
/// not begin where its primary does.
#[cfg(test)]
mod tall_neighbour_layout_tests {
    use super::*;

    fn mon(id: &str, x: i32, y: i32, width: i32, height: i32) -> MonitorDisplay {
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

    /// Both ways across one seam. `left_of_main` puts the Linked PC on that side of the Main
    /// monitor `onto`; `height` is a global y on the seam.
    fn crosses_at_the_same_height(
        main: &[MonitorDisplay],
        onto: &str,
        origin: Point,
        left_of_main: bool,
        height: i32,
    ) {
        let linked = [mon("L", 0, 0, 1920, 1200)];
        let target = main.iter().find(|m| m.id == onto).unwrap();
        let (main_x, out_x, out_dx, back_side) = if left_of_main {
            (target.x, 1919, 10, Edge::Right)
        } else {
            (target.x + target.width - 1, 0, -10, Edge::Left)
        };

        // Main -> Linked.
        let seams = compute_seams(main, &linked, origin);
        let hit = detect_controller_edge_seams((main_x, height), main, &linked, &seams, 0)
            .unwrap_or_else(|| panic!("no seam at height {height}"));
        let entry = if left_of_main {
            Edge::Right
        } else {
            Edge::Left
        };
        let landed = map_cursor_enter_spec24(
            &linked,
            entry,
            hit.relative_y,
            Some(&hit.target_monitor),
            Some(hit.along_px),
        );
        assert_eq!(
            landed.1,
            height - origin.y,
            "onto the Linked PC at {height}"
        );

        // Linked -> Main.
        let linked_seams = compute_linked_seams(main, &linked, origin, Unit::Px);
        let step = receiver_step_with_seams(
            (out_x, height - origin.y),
            (out_dx, 0),
            &linked,
            &linked_seams,
            0,
            0,
            &mut None,
            &mut None,
            0,
        );
        let ReceiverSeamStep::Return {
            edge,
            relative_y,
            target_monitor,
            along_px,
        } = step
        else {
            panic!("no return at height {height}: {step:?}");
        };
        assert_eq!(edge, back_side);
        let back = map_controller_return_pos(
            main,
            target_monitor.as_deref(),
            edge,
            along_px,
            &main[0],
            &union_rect(&linked),
            edge.opposite(),
            0,
            0,
            relative_y,
        );
        let x = if left_of_main {
            target.x + 2
        } else {
            target.x + target.width - 3
        };
        assert_eq!(back, (x, height), "back onto the Main PC at {height}");
    }

    #[test]
    fn linked_left_of_the_primary() {
        let main = [mon("A", 0, 0, 1920, 1080), mon("B", 1920, -500, 1080, 1920)];
        for (origin_y, heights) in [
            (-60, [0, 540, 1079]),
            (-700, [0, 250, 499]),
            (900, [900, 1000, 1079]),
        ] {
            for height in heights {
                let origin = Point {
                    x: -1920,
                    y: origin_y,
                };
                crosses_at_the_same_height(&main, "A", origin, true, height);
            }
        }
    }

    #[test]
    fn linked_right_of_the_tall_monitor() {
        let main = [mon("A", 0, 0, 1920, 1080), mon("B", 1920, -500, 1080, 1920)];
        for height in [-500, -1, 0, 699] {
            let origin = Point { x: 3000, y: -500 };
            crosses_at_the_same_height(&main, "B", origin, false, height);
        }
    }

    #[test]
    fn tall_monitor_on_the_left_at_negative_coordinates() {
        let main = [
            mon("A", 0, 0, 1920, 1080),
            mon("B", -1080, -500, 1080, 1920),
        ];
        for height in [-500, -1, 0, 699] {
            let origin = Point { x: -3000, y: -500 };
            crosses_at_the_same_height(&main, "B", origin, true, height);
        }
    }

    /// The Linked PC above the primary and left of the tall monitor: two seams at once.
    #[test]
    fn two_seams_at_once() {
        let main = [mon("A", 0, 0, 1920, 1080), mon("B", 1920, -500, 1080, 1920)];
        let linked = [mon("L", 0, 0, 1920, 1200)];
        let origin = Point { x: 0, y: -1200 };
        let seams = compute_seams(&main, &linked, origin);
        let found: Vec<_> = seams
            .iter()
            .map(|s| (s.main_monitor_id.as_str(), s.side, s.start, s.end))
            .collect();
        assert_eq!(
            found,
            [("A", Edge::Top, 0, 1920), ("B", Edge::Left, -500, 0)]
        );

        for height in [-500, -1] {
            crosses_at_the_same_height(&main, "B", origin, true, height);
        }

        // The other seam, along x, up to the corner the two share.
        for x in [0, 960, 1919] {
            let hit = detect_controller_edge_seams((x, 0), &main, &linked, &seams, 0)
                .unwrap_or_else(|| panic!("no seam at x {x}"));
            let landed = map_cursor_enter_spec24(
                &linked,
                Edge::Bottom,
                hit.relative_y,
                Some(&hit.target_monitor),
                Some(hit.along_px),
            );
            assert_eq!(landed.0, x);

            let step = receiver_step_with_seams(
                (x, 1199),
                (0, 10),
                &linked,
                &compute_linked_seams(&main, &linked, origin, Unit::Px),
                0,
                0,
                &mut None,
                &mut None,
                0,
            );
            let ReceiverSeamStep::Return {
                edge,
                relative_y,
                target_monitor,
                along_px,
            } = step
            else {
                panic!("no return at x {x}: {step:?}");
            };
            let back = map_controller_return_pos(
                &main,
                target_monitor.as_deref(),
                edge,
                along_px,
                &main[0],
                &union_rect(&linked),
                edge.opposite(),
                0,
                0,
                relative_y,
            );
            assert_eq!(back, (x, 2));
        }
    }
}

/// SPEC-40: seams with a range on each PC.
#[cfg(test)]
mod desk_seam_tests {
    use super::*;

    fn mon(id: &str, x: i32, y: i32, width: i32, height: i32) -> MonitorDisplay {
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

    fn sized(monitor: MonitorDisplay, mm: [i32; 2]) -> MonitorDisplay {
        MonitorDisplay {
            mm: Some(mm),
            ..monitor
        }
    }

    /// The screens of the spec's §5, in tenths of a millimetre: a 530x290 monitor.
    fn monitor() -> MonitorDisplay {
        sized(mon("M", 0, 0, 1920, 1080), [530, 290])
    }

    /// And a 302x188 laptop screen.
    fn laptop() -> MonitorDisplay {
        sized(mon("L", 0, 0, 1920, 1200), [302, 188])
    }

    /// The laptop left of the monitor, its top 102 mm below the monitor's.
    const LOWER_LEFT: Point = Point { x: -3020, y: 1020 };

    struct Pair {
        main: Vec<MonitorDisplay>,
        linked: Vec<MonitorDisplay>,
        seams: Vec<Seam>,
        back: Vec<LinkedSeam>,
    }

    fn pair(main: Vec<MonitorDisplay>, linked: Vec<MonitorDisplay>, origin: Point) -> Pair {
        assert_eq!(layout(&main, &linked).unit, Unit::Desk, "desk fixture");
        let seams = desk_seams(&main, &linked, origin, Unit::Desk);
        let back = compute_linked_seams(&main, &linked, origin, Unit::Desk);
        assert_eq!(back.len(), seams.len());
        Pair {
            main,
            linked,
            seams,
            back,
        }
    }

    impl Pair {
        fn out(&self, pt: (i32, i32), deadzone: i32) -> Option<ControllerSeamHit> {
            detect_controller_edge_seams(pt, &self.main, &self.linked, &self.seams, deadzone)
        }

        fn step(&self, cursor: (i32, i32), delta: (i32, i32), deadzone: i32) -> ReceiverSeamStep {
            receiver_step_with_seams(
                cursor,
                delta,
                &self.linked,
                &self.back,
                0,
                deadzone,
                &mut None,
                &mut None,
                0,
            )
        }

        /// The Main pixel a return through the Linked monitor's right edge arrives at.
        fn home_from_right(&self, y: i32) -> (String, i32) {
            match self.step((1919, y), (10, 0), 0) {
                ReceiverSeamStep::Return {
                    target_monitor: Some(target),
                    along_px: Some(along),
                    ..
                } => (target, along),
                other => panic!("no return at {y}: {other:?}"),
            }
        }
    }

    #[test]
    fn carry_is_proportional_and_stays_in_the_range() {
        // Same length: a plain shift, first and last pixel.
        for pos in [100, 101, 578, 1179] {
            assert_eq!(carry(pos, (100, 1180), (0, 1080)), pos - 100);
        }
        // First and last pixel into a longer range and into a shorter one.
        assert_eq!(carry(380, (380, 1080), (0, 1200)), 0);
        assert_eq!(carry(1079, (380, 1080), (0, 1200)), 1199);
        assert_eq!(carry(0, (0, 1200), (380, 1080)), 380);
        assert_eq!(carry(1199, (0, 1200), (380, 1080)), 1079);
        // Outside the range: its nearest end.
        assert_eq!(carry(-50, (380, 1080), (0, 1200)), 0);
        assert_eq!(carry(5000, (380, 1080), (0, 1200)), 1199);
        // One pixel on either side, and nothing at all.
        assert_eq!(carry(7, (7, 8), (0, 1200)), 600);
        assert_eq!(carry(0, (0, 1200), (7, 8)), 7);
        assert_eq!(carry(1199, (0, 1200), (7, 8)), 7);
        assert_eq!(carry(3, (3, 3), (7, 7)), 7);
    }

    #[test]
    fn the_cursor_crosses_at_the_height_on_the_desk() {
        let p = pair(vec![monitor()], vec![laptop()], LOWER_LEFT);
        assert_eq!(
            p.seams,
            vec![Seam {
                main_monitor_id: "M".into(),
                linked_monitor_id: "L".into(),
                side: Edge::Left,
                start: 380,
                end: 1080,
                linked_start: 0,
                linked_end: 1200,
                open: Some([0, 1080]),
            }]
        );
        // 216 mm down the monitor is 804 px; 114 mm down the laptop is 728 px.
        let hit = p.out((0, 804), 0).expect("out");
        assert!((hit.along_px - 728).abs() <= 1, "{}", hit.along_px);
        assert_eq!(hit.relative_y, hit.along_px as f32 / 1200.0);
        // Back at 216 mm again, within one pixel.
        let (target, along) = p.home_from_right(hit.along_px);
        assert_eq!(target, "M");
        assert!((along - 804).abs() <= 1, "{along}");
    }

    #[test]
    fn there_and_back_drifts_at_most_one_pixel_of_the_coarser_screen() {
        let p = pair(vec![monitor()], vec![laptop()], LOWER_LEFT);
        // The laptop has 1200 px over 188 mm, the monitor 1080 px over 290 mm.
        for y in 380..1080 {
            let along = p.out((0, y), 0).expect("out").along_px;
            let (_, home) = p.home_from_right(along);
            assert!((home - y).abs() <= 1, "main {y} -> {along} -> {home}");
        }
        for y in 0..1200 {
            let (_, home) = p.home_from_right(y);
            let along = p.out((0, home), 0).expect("out").along_px;
            assert!((along - y).abs() <= 2, "linked {y} -> {home} -> {along}");
        }
    }

    #[test]
    fn pixel_seams_are_those_of_the_rectangles_whatever_the_sizes() {
        let (main, linked) = (vec![monitor()], vec![laptop()]);
        let origin = Point { x: -1920, y: 300 };
        let seams = compute_seams(&main, &linked, origin);
        assert!(!seams.is_empty());
        assert_eq!(desk_seams(&main, &linked, origin, Unit::Px), seams);
        let packet = compute_linked_seams(&main, &linked, origin, Unit::Px);
        assert_eq!(
            serde_json::to_string(&packet).unwrap(),
            r#"[{"linked_monitor_id":"L","side":"right","start":0,"end":780,"main_monitor_id":"M","main_offset":300}]"#
        );
        // A desk origin cannot be used without a desk layout.
        let unsized_linked = [mon("L", 0, 0, 1920, 1200)];
        assert!(desk_seams(&main, &unsized_linked, LOWER_LEFT, Unit::Desk).is_empty());
        assert!(compute_linked_seams(&main, &unsized_linked, LOWER_LEFT, Unit::Desk).is_empty());
    }

    #[test]
    fn the_whole_edge_lets_the_cursor_through() {
        let p = pair(vec![monitor()], vec![laptop()], LOWER_LEFT);
        // Above the laptop: in at its upper end.
        let hit = p.out((0, 100), 48).expect("above");
        assert_eq!(hit.along_px, 0);
        // The dead zone is at the corners of the monitor, not at the seam's ends.
        assert!(p.out((0, 380), 48).is_some());
        assert!(p.out((0, 47), 48).is_none());
        assert!(p.out((0, 48), 48).is_some());
        assert!(p.out((0, 1031), 48).is_some());
        assert!(p.out((0, 1032), 48).is_none());

        // Below a screen that stands higher: in at its lower end.
        let higher = pair(vec![monitor()], vec![laptop()], Point { x: -3020, y: 0 });
        assert_eq!(higher.seams[0].open, Some([0, 1080]));
        assert_eq!(higher.out((0, 1000), 48).expect("below").along_px, 1199);
    }

    #[test]
    fn a_return_after_entry_at_an_end_does_not_bounce() {
        let p = pair(vec![monitor()], vec![laptop()], LOWER_LEFT);
        let hit = p.out((0, 100), 48).expect("above");
        let entry = map_cursor_enter_spec24(
            &p.linked,
            Edge::Right,
            hit.relative_y,
            Some(&hit.target_monitor),
            Some(hit.along_px),
        );
        assert_eq!(entry, (1917, 0));
        // Staying, or a small move that does not pass the edge, returns nothing.
        for delta in [(0, 0), (-3, 0), (2, 0)] {
            assert!(matches!(
                p.step(entry, delta, 48),
                ReceiverSeamStep::Move(_)
            ));
        }
        // Straight back at the corner: the dead zone holds.
        assert!(matches!(
            p.step(entry, (10, 0), 48),
            ReceiverSeamStep::Move((1919, 0))
        ));
        // Below the corner the return goes to the seam's upper end, not to where the cursor left.
        let ReceiverSeamStep::Return { along_px, .. } = p.step((1919, 48), (10, 0), 48) else {
            panic!("no return");
        };
        assert!((380..=420).contains(&along_px.unwrap()), "{along_px:?}");
    }

    #[test]
    fn two_linked_monitors_share_an_edge_between_them() {
        // Two 300x100 screens at the left of the monitor, 40 mm apart, joined by a third
        // farther left.
        let linked = vec![
            sized(mon("T", 0, 0, 1500, 500), [300, 100]),
            sized(mon("J", -1500, 0, 1500, 1200), [300, 240]),
            sized(mon("B", 0, 700, 1500, 500), [300, 100]),
        ];
        let desk = layout(&[monitor()], &linked);
        assert_eq!(desk.unit, Unit::Desk);
        let (t, b) = (&desk.linked[0], &desk.linked[2]);
        assert!(b.y > t.y + t.height, "a gap on the desk");
        // T 200..1200 and B (b.y - t.y + 200).. on the monitor, in tenths of a millimetre.
        let p = pair(
            vec![monitor()],
            linked.clone(),
            Point {
                x: -t.x - t.width,
                y: 200 - t.y,
            },
        );
        assert_eq!(p.seams.len(), 2);
        let (up, down) = (&p.seams[0], &p.seams[1]);
        assert!(up.end < down.start);
        let mid = (up.end + down.start) / 2;
        assert_eq!(up.open, Some([0, mid]));
        assert_eq!(down.open, Some([mid, 1080]));
        assert_eq!(p.out((0, mid - 1), 0).unwrap().target_monitor, "T");
        assert_eq!(p.out((0, mid - 1), 0).unwrap().along_px, 499);
        assert_eq!(p.out((0, mid), 0).unwrap().target_monitor, "B");
        assert_eq!(p.out((0, mid), 0).unwrap().along_px, 0);
        // The middle between them is no corner of the monitor.
        assert!(p.out((0, mid - 1), 48).is_some());
        assert!(p.out((0, mid), 48).is_some());
    }

    #[test]
    fn an_edge_stays_closed_where_another_monitor_of_the_same_pc_continues() {
        // A second Main monitor left of the first one's lower part, the laptop left above it.
        let main = vec![
            monitor(),
            sized(mon("S", -1920, 700, 1920, 1080), [530, 290]),
        ];
        let p = pair(main, vec![laptop()], Point { x: -3020, y: 0 });
        assert_eq!(p.seams[0].main_monitor_id, "M");
        assert_eq!(p.seams[0].open, Some([0, 700]));
        assert!(p.out((0, 699), 0).is_some());
        assert!(p.out((0, 700), 0).is_none());
        // The end at the other monitor is no corner: no dead zone there.
        assert!(p.out((0, 699), 48).is_some());

        // The same on the Linked PC: monitor S at the right of the laptop's lower part, and
        // the laptop above it at the left of the Main monitor.
        let linked = vec![laptop(), sized(mon("S", 1920, 700, 1920, 1200), [302, 188])];
        let p = pair(vec![monitor()], linked, Point { x: -3020, y: 1803 });
        let seam = p.back.iter().find(|s| s.linked_monitor_id == "L").unwrap();
        assert_eq!((seam.side.as_str(), seam.open), ("right", Some([0, 700])));
    }

    #[test]
    fn a_short_open_part_at_a_corner_keeps_a_way_through() {
        let dead = |perp| {
            is_in_crossing_deadzone(&monitor(), Edge::Left, (0, 40), Some([0, 40]), perp, 48)
        };
        assert!(dead(0));
        assert!(!dead(20));
    }

    #[test]
    fn a_closed_part_in_the_middle_of_an_edge_leaves_the_part_that_holds_the_seam() {
        let monitors = [mon("M", 0, 0, 1920, 1080), mon("S", -1920, 400, 1920, 200)];
        let open = |range| open_edges(&monitors, &[("M", Edge::Left, range)])[0];
        assert_eq!(open([100, 300]), Some([0, 400]));
        assert_eq!(open([700, 900]), Some([600, 1080]));
        // Over the closed part, more of it below: that part.
        assert_eq!(open([350, 900]), Some([600, 1080]));
        assert_eq!(open([450, 550]), None);
    }

    #[test]
    fn a_seam_under_a_second_monitor_at_negative_coordinates() {
        let second = sized(mon("N", -1920, 0, 1920, 1080), [530, 290]);
        let p = pair(
            vec![monitor(), second],
            vec![laptop()],
            Point { x: -4000, y: 2900 },
        );
        let seam = &p.seams[0];
        assert_eq!(
            (
                seam.main_monitor_id.as_str(),
                seam.side,
                seam.start,
                seam.end
            ),
            ("N", Edge::Bottom, -1449, -355)
        );
        assert_eq!((seam.linked_start, seam.linked_end), (0, 1920));
        assert_eq!(seam.open, Some([-1920, 0]));
        assert_eq!(
            (p.back[0].main_start, p.back[0].main_end),
            (Some(471), Some(1565))
        );
        assert_eq!(p.out((-100, 1079), 48).expect("beside").along_px, 1919);
        for x in seam.start..seam.end {
            let along = p.out((x, 1079), 0).expect("out").along_px;
            let ReceiverSeamStep::Return {
                along_px: Some(home),
                ..
            } = p.step((along, 0), (0, -10), 0)
            else {
                panic!("no return at {along}");
            };
            assert!((home - 1920 - x).abs() <= 1, "{x} -> {along} -> {home}");
        }
    }

    #[test]
    fn a_packet_without_the_new_fields_behaves_as_before() {
        let seams: Vec<LinkedSeam> = serde_json::from_str(
            r#"[{"linked_monitor_id":"L","side":"right","start":0,"end":780,"main_monitor_id":"M","main_offset":300}]"#,
        )
        .unwrap();
        assert_eq!(
            (seams[0].main_start, seams[0].main_end, seams[0].open),
            (None, None, None)
        );
        assert_eq!(seams[0].along_px(100), 400);
    }
}

#[cfg(test)]
mod origin_unit_tests {
    use super::*;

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

    #[test]
    fn a_monitor_change_keeps_the_side_and_gives_the_preset_of_the_new_unit() {
        let main = screen(1080, Some([530, 290]));
        let linked = screen(1200, Some([302, 188]));
        let below = Placed {
            origin: Point { x: 1140, y: 2900 },
            unit: Unit::Desk,
        };
        // The Linked PC changes its resolution; both still report their size.
        let next = screen(1080, Some([302, 170]));
        let (placed, side) =
            handle_monitor_change_fallback(&main, &main, &linked, &next, below, None).unwrap();
        assert_eq!(side, Edge::Bottom);
        assert_eq!(placed.unit, Unit::Desk);
        assert_eq!(placed.origin, Point { x: 0, y: 2900 });
        // It stops reporting it.
        let next = screen(1200, None);
        let (placed, side) =
            handle_monitor_change_fallback(&main, &main, &linked, &next, below, None).unwrap();
        assert_eq!(side, Edge::Bottom);
        assert_eq!(placed.unit, Unit::Px);
        assert_eq!(placed.origin, Point { x: 0, y: 1080 });
    }
}
