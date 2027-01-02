//! SPEC-38: the PC link, run by this process: automatic link, the Link button, the screen
//! layout of a live link. The window shows [`Snapshot`] and sends intentions.
//!
//! Three locks, never nested and never held across an `.await`: [`Engine`]'s own, the
//! settings store (inside [`Host::prefs`]) and `state.kvm` (inside the other `Host` calls).

use super::desk::{convert, rects, to_pixels, Placed, Unit};
use super::discovery::DiscoveredNode;
use super::input_logic::{
    compute_seams, monitors_changed, or_full_hd, primary_seam_side, union_rect, Edge,
};
use super::layouts::{choose, remember};
use super::monitors::layout_changed;
use super::monitors::MonitorDisplay;
use super::prefs::{KvmPrefs, KvmSettings, Store};
use super::protocol::{ComputerNode, TopologyConfig, TopologyLink};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const FIRST_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(60);
/// Both PCs may have it on: the one with the greater id lets the other dial first.
const TIE_BREAK: Duration = Duration::from_secs(5);

struct Retry {
    delay: Duration,
    at: Instant,
}

/// The automatic try under way.
struct Trying {
    id: String,
    ip: String,
    /// `Some(linked)` once it has ended.
    done: watch::Receiver<Option<bool>>,
}

/// What automatic link remembers until AnyLeap restarts.
#[derive(Default)]
pub struct Rules {
    /// Unlinked by either user: no tries until Link is clicked.
    unlinked: HashSet<String>,
    retry: HashMap<String, Retry>,
    due_at: HashMap<String, Instant>,
    /// PCs automatic tries gave up on, with the reason shown on their card.
    blocked: BTreeMap<String, String>,
    trying: Option<Trying>,
    /// Links by hand under way.
    by_hand: u32,
    /// Bumped by a link by hand, which wins over a try under way.
    by_hand_seq: u64,
    pairing_open: bool,
    layout_notice: Option<String>,
    save_error: Option<String>,
}

impl Rules {
    /// Which PC to dial now. `candidates` are enabled, paired and discovered, most recently
    /// linked first.
    pub fn next_dial(
        &mut self,
        candidates: &[String],
        my_id: &str,
        now: Instant,
    ) -> Option<String> {
        self.due_at.retain(|id, _| candidates.contains(id));
        let id = candidates
            .iter()
            .find(|c| self.retry.get(*c).is_none_or(|r| now >= r.at))?;
        if my_id > id.as_str() {
            let due = *self.due_at.entry(id.clone()).or_insert(now + TIE_BREAK);
            if now < due {
                return None;
            }
        }
        self.due_at.remove(id);
        Some(id.clone())
    }

    pub fn note_failure(&mut self, id: &str, now: Instant) {
        let delay = self
            .retry
            .get(id)
            .map_or(FIRST_RETRY, |r| (r.delay * 2).min(MAX_RETRY));
        self.retry.insert(
            id.into(),
            Retry {
                delay,
                at: now + delay,
            },
        );
    }
}

#[derive(Default)]
pub struct Engine {
    rules: Mutex<Rules>,
    ticking: AtomicBool,
    /// Rung after every change: one task then sends the newest snapshot.
    pub changed: tokio::sync::Notify,
}

impl Engine {
    fn rules(&self) -> MutexGuard<'_, Rules> {
        self.rules.lock().unwrap()
    }

    /// The other PC's user ended the link.
    pub fn mark_unlinked(&self, id: &str) {
        self.rules().unlinked.insert(id.into());
    }

    pub fn set_pairing_open(&self, open: bool) {
        self.rules().pairing_open = open;
    }

    pub fn dismiss_layout_notice(&self) {
        self.rules().layout_notice = None;
    }
}

/// The PC to link to.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub port: u16,
    #[serde(default)]
    pub screen_w: i32,
    #[serde(default)]
    pub screen_h: i32,
}

/// The PC that answered.
#[derive(Debug, Clone)]
pub struct LinkedPeer {
    pub id: String,
    pub name: String,
    pub address: String,
    pub monitors: Vec<MonitorDisplay>,
}

pub struct Local {
    pub id: String,
    pub name: String,
    pub monitors: Vec<MonitorDisplay>,
}

/// What the engine needs from the app; a fake in the tests.
pub trait Host: Send + Sync {
    fn now(&self) -> Instant;
    /// Milliseconds since the epoch.
    fn now_ms(&self) -> i64;
    fn local(&self) -> Result<Local, String>;
    fn ensure_discovery(&self);
    fn discovered(&self) -> Vec<DiscoveredNode>;
    fn trusted_ids(&self) -> Vec<String>;
    /// A link in either direction.
    fn is_linked(&self) -> bool;
    /// The PC this one controls, with its monitors.
    fn main_link(&self) -> Option<(String, Vec<MonitorDisplay>)>;
    fn topology(&self) -> TopologyConfig;
    fn dial(
        &self,
        ip: &str,
        port: u16,
        expected_id: Option<&str>,
    ) -> impl Future<Output = Result<LinkedPeer, String>> + Send;
    /// The normal topology path. `false`: `peer` is given and is no longer the linked PC.
    fn apply(&self, peer: Option<&str>, topology: TopologyConfig) -> Result<bool, String>;
    /// Unlink, as the button does it.
    fn disconnect(&self);
    /// Close the link to `peer_id`, if that is still the linked PC.
    fn drop_link(&self, peer_id: &str);
    fn prefs<R>(&self, f: impl FnOnce(&mut Store) -> R) -> Result<R, String>;
    /// A link was made: the activity log.
    fn linked(&self, name: &str, address: &str);
    fn changed(&self);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    ByHand,
    /// Only from [`tick`], which has claimed the try; the count of links by hand then.
    Automatic(u64),
}

struct ByHand<'a>(&'a Engine);

impl Drop for ByHand<'_> {
    fn drop(&mut self) {
        self.0.rules().by_hand -= 1;
    }
}

struct Ticking<'a>(&'a Engine);

impl Drop for Ticking<'_> {
    fn drop(&mut self) {
        self.0.ticking.store(false, Ordering::SeqCst);
    }
}

fn loaded_prefs<H: Host>(host: &H) -> Option<KvmPrefs> {
    host.prefs(|s| s.prefs().cloned()).ok().flatten()
}

fn save<H: Host>(engine: &Engine, host: &H, f: impl FnOnce(&mut KvmPrefs)) -> Result<(), String> {
    let result = host.prefs(|s| s.change(f)).and_then(|r| r);
    engine.rules().save_error = result.clone().err();
    result
}

/// A monitor of that size for a PC that reports none; full HD when there is no size.
fn stand_in(width: i32, height: i32) -> Vec<MonitorDisplay> {
    let mut monitors = or_full_hd(&[]);
    if width > 0 && height > 0 {
        monitors[0].width = width;
        monitors[0].height = height;
    }
    monitors
}

/// A node's monitors, or a stand-in of the size of its bounds.
fn node_monitors(node: &ComputerNode) -> Vec<MonitorDisplay> {
    if node.monitors.is_empty() {
        stand_in(node.bounds.width, node.bounds.height)
    } else {
        node.monitors.clone()
    }
}

fn this_pc(local: &Local) -> ComputerNode {
    ComputerNode {
        id: local.id.clone(),
        name: format!("{} (This PC)", local.name),
        is_local: true,
        address: None,
        bounds: union_rect(&local.monitors),
        monitors: local.monitors.clone(),
    }
}

/// The topology of a link: the other PC on `side`, at `origin`.
/// `layout_monitors` stand for `peer` when it reports none.
fn linked_topology(
    local: &Local,
    mut peer: ComputerNode,
    layout_monitors: &[MonitorDisplay],
    placed: Placed,
    side: Edge,
    settings: &KvmSettings,
) -> TopologyConfig {
    let mut bounds = union_rect(layout_monitors);
    let origin = placed.origin;
    // `bounds` is in pixels whatever the origin is measured in.
    let pixels = match placed.unit {
        Unit::Px => Some(origin),
        Unit::Desk => to_pixels(&local.monitors, layout_monitors, origin, side),
    };
    if let Some(pixels) = pixels {
        bounds.x += pixels.x;
        bounds.y += pixels.y;
    }
    peer.bounds = bounds;
    let link = TopologyLink {
        from_id: local.id.clone(),
        from_edge: side.as_str().into(),
        to_id: peer.id.clone(),
        to_edge: side.opposite().as_str().into(),
        offset_x: Some(0),
        offset_y: Some(0),
        deadzone_px: Some(settings.corner_deadzone_px as i32),
        resistance_ms: Some(settings.edge_resistance_ms),
    };
    TopologyConfig {
        computers: vec![this_pc(local), peer],
        links: vec![link],
        remote_origin: Some(origin),
        origin_unit: placed.unit,
    }
}

/// The one link path. `Ok(false)`: an automatic try was overtaken.
pub async fn link<H: Host>(
    engine: &Engine,
    host: &H,
    target: Target,
    how: How,
) -> Result<bool, String> {
    let _by_hand;
    if how == How::ByHand {
        let under_way = {
            let mut rules = engine.rules();
            rules.unlinked.remove(&target.id);
            let under_way = rules
                .trying
                .as_ref()
                .filter(|t| t.id == target.id || t.ip == target.ip)
                .map(|t| t.done.clone());
            if under_way.is_none() {
                rules.by_hand_seq += 1;
            }
            rules.by_hand += 1;
            under_way
        };
        _by_hand = ByHand(engine);
        // Dialling the same PC twice would end the first session as an Unlink.
        if let Some(mut done) = under_way {
            if let Ok(linked) = done.wait_for(Option::is_some).await {
                if *linked == Some(true) {
                    return Ok(true);
                }
            }
        }
    }

    let expected = matches!(how, How::Automatic(_)).then_some(target.id.as_str());
    let peer = host.dial(&target.ip, target.port, expected).await?;
    if let How::Automatic(seq) = how {
        let (unlinked, overtaken) = {
            let rules = engine.rules();
            (rules.unlinked.contains(&peer.id), rules.by_hand_seq != seq)
        };
        if unlinked {
            host.drop_link(&peer.id);
        }
        if unlinked || overtaken {
            return Ok(false);
        }
    }

    let local = host.local()?;
    let layout_monitors = if peer.monitors.is_empty() {
        let mut size = (target.screen_w, target.screen_h);
        if size.0 <= 0 || size.1 <= 0 {
            if let Some(d) = host.discovered().iter().find(|d| d.id == peer.id) {
                size = (d.screen_w, d.screen_h);
            }
        }
        stand_in(size.0, size.1)
    } else {
        peer.monitors.clone()
    };
    let mut prefs = loaded_prefs(host).unwrap_or_default();
    let preset = prefs.placement;
    let chosen = choose(
        &mut prefs,
        &peer.id,
        &local.monitors,
        &layout_monitors,
        preset,
    );
    let node = ComputerNode {
        id: peer.id.clone(),
        name: peer.name.clone(),
        is_local: false,
        address: Some(peer.address.clone()),
        bounds: union_rect(&peer.monitors),
        monitors: peer.monitors.clone(),
    };
    let topology = linked_topology(
        &local,
        node,
        &layout_monitors,
        chosen.placed(),
        chosen.side,
        &prefs.settings,
    );
    if !host.apply(Some(&peer.id), topology)? {
        return Ok(false);
    }

    {
        let mut rules = engine.rules();
        rules.retry.remove(&peer.id);
        // Only Link lifts an Unlink or a block: a try never dials such a PC.
        if how == How::ByHand {
            rules.unlinked.remove(&peer.id);
            rules.blocked.remove(&peer.id);
        }
        rules.layout_notice = None;
    }
    let now = host.now_ms();
    // A failed save is shown in the window and does not stop the link.
    let _ = save(engine, host, |p| {
        // Moves the layout used to the front.
        choose(p, &peer.id, &local.monitors, &layout_monitors, preset);
        p.auto_link.entry(peer.id.clone()).or_default().last_linked = now;
    });
    host.linked(&peer.name, &peer.address);
    host.changed();
    Ok(true)
}

/// A changed monitor layout of either PC under a live link: the saved layout for the new
/// one, or the preset on the side in use.
fn relayout<H: Host>(engine: &Engine, host: &H, prefs: &KvmPrefs) {
    let Some((peer_id, peer_monitors)) = host.main_link() else {
        return;
    };
    let topology = host.topology();
    let (Some(before), Some(peer)) = (
        topology.computers.iter().find(|c| c.is_local),
        topology.computers.iter().find(|c| c.id == peer_id),
    ) else {
        return;
    };
    let Ok(local) = host.local() else {
        return;
    };
    let here = !before.monitors.is_empty() && monitors_changed(&before.monitors, &local.monitors);
    // Geometry only, and an empty report says nothing: Windows renumbers display names.
    let mut peer = peer.clone();
    let there = layout_changed(&mut peer.monitors, peer_monitors.clone());
    if !here && !there {
        return;
    }
    let layout_monitors = if peer_monitors.is_empty() {
        node_monitors(&peer)
    } else {
        peer_monitors
    };
    let side = topology
        .links
        .first()
        .and_then(|l| Edge::from_str(&l.from_edge))
        .unwrap_or(prefs.placement);
    let chosen = choose(
        &mut prefs.clone(),
        &peer_id,
        &local.monitors,
        &layout_monitors,
        side,
    );
    let next = linked_topology(
        &local,
        peer,
        &layout_monitors,
        chosen.placed(),
        chosen.side,
        &prefs.settings,
    );
    if !matches!(host.apply(Some(&peer_id), next), Ok(true)) {
        return;
    }
    engine.rules().layout_notice = (!chosen.saved).then(|| {
        format!(
            "Display layout changed on {} PC — reset to {} preset.",
            if here { "Main" } else { "Linked" },
            chosen.side.as_str().to_uppercase()
        )
    });
    if chosen.saved {
        let _ = save(engine, host, |p| {
            choose(p, &peer_id, &local.monitors, &layout_monitors, side);
        });
    }
    host.changed();
}

/// Called by the 2 s loop; does nothing while the one before is still at work.
pub async fn tick<H: Host>(engine: &Engine, host: &H) {
    if engine.ticking.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ticking = Ticking(engine);
    let Some(prefs) = loaded_prefs(host) else {
        return;
    };
    host.ensure_discovery();
    relayout(engine, host, &prefs);

    let mut wanted: Vec<_> = prefs.auto_link.iter().filter(|(_, p)| p.enabled).collect();
    let seq = {
        let rules = engine.rules();
        wanted.retain(|(id, _)| !rules.unlinked.contains(*id) && !rules.blocked.contains_key(*id));
        if rules.pairing_open || rules.by_hand > 0 || wanted.is_empty() {
            return;
        }
        rules.by_hand_seq
    };
    let discovered = host.discovered();
    engine
        .rules()
        .retry
        .retain(|id, _| discovered.iter().any(|d| &d.id == id));
    if host.is_linked() {
        engine.rules().due_at.clear();
        return;
    }
    let trusted = host.trusted_ids();
    wanted.sort_by_key(|(_, p)| std::cmp::Reverse(p.last_linked));
    let Ok(local) = host.local() else {
        return;
    };
    let now = host.now();

    let (done, target) = {
        let mut rules = engine.rules();
        if rules.pairing_open || rules.by_hand > 0 || rules.by_hand_seq != seq {
            return;
        }
        let candidates: Vec<String> = wanted
            .iter()
            .map(|(id, _)| (*id).clone())
            .filter(|id| !rules.unlinked.contains(id))
            .filter(|id| trusted.contains(id))
            .filter(|id| discovered.iter().any(|d| &d.id == id))
            .collect();
        let Some(id) = rules.next_dial(&candidates, &local.id, now) else {
            return;
        };
        let Some(node) = discovered.iter().find(|d| d.id == id) else {
            return;
        };
        let target = Target {
            id,
            name: node.name.clone(),
            ip: node.ip.clone(),
            port: node.port,
            screen_w: node.screen_w,
            screen_h: node.screen_h,
        };
        let (done, waiting) = watch::channel(None);
        rules.trying = Some(Trying {
            id: target.id.clone(),
            ip: target.ip.clone(),
            done: waiting,
        });
        (done, target)
    };
    host.changed();

    let id = target.id.clone();
    let result = link(engine, host, target, How::Automatic(seq)).await;
    if let Err(why) = &result {
        let lower = why.to_lowercase();
        if lower.contains("not paired") || lower.contains("identity changed") {
            engine.rules().blocked.insert(id, why.clone());
        } else {
            let now = host.now();
            engine.rules().note_failure(&id, now);
        }
        super::debug_log::note(|| format!("AUTO_LINK_FAIL {why}"));
    }
    let _ = done.send(Some(result == Ok(true)));
    engine.rules().trying = None;
    host.changed();
}

pub fn unlink<H: Host>(engine: &Engine, host: &H) {
    let main = host.main_link().map(|(id, _)| id);
    let peers = host
        .topology()
        .computers
        .into_iter()
        .filter(|c| !c.is_local);
    let ids: Vec<String> = peers.map(|c| c.id).chain(main).collect();
    {
        // Before the disconnect: a tick during it must already see the Unlink.
        let mut rules = engine.rules();
        let trying = rules.trying.as_ref().map(|t| t.id.clone());
        rules.unlinked.extend(ids.into_iter().chain(trying));
        rules.layout_notice = None;
    }
    host.disconnect();
    host.changed();
}

/// The user placed the screens (`user_choice`), or the window redrew them.
pub fn set_layout<H: Host>(
    engine: &Engine,
    host: &H,
    mut topology: TopologyConfig,
    user_choice: bool,
) -> Result<(), String> {
    let prefs = loaded_prefs(host);
    if let Some(prefs) = &prefs {
        // The window's copy of these may be older than the settings.
        for link in &mut topology.links {
            link.deadzone_px = Some(prefs.settings.corner_deadzone_px as i32);
            link.resistance_ms = Some(prefs.settings.edge_resistance_ms);
        }
    }
    let from_edge = topology
        .links
        .first()
        .and_then(|l| Edge::from_str(&l.from_edge));
    let local = topology.computers.iter().find(|c| c.is_local);
    let peer = topology.computers.iter().find(|c| !c.is_local);
    let mut placement = from_edge;
    let mut remembered = None;
    if let (Some(origin), Some(local), Some(peer)) = (topology.remote_origin, local, peer) {
        let fallback = from_edge
            .or(prefs.map(|p| p.placement))
            .unwrap_or(Edge::Right);
        let from = Placed {
            origin,
            unit: topology.origin_unit,
        };
        let (main, linked) = (node_monitors(local), node_monitors(peer));
        let placed = convert(&main, &linked, from, fallback);
        let seams = rects(&main, &linked, placed.unit)
            .map(|(main, linked)| compute_seams(&main, &linked, placed.origin))
            .unwrap_or_default();
        let side = primary_seam_side(&seams, fallback);
        placement = Some(side);
        if let Some((id, monitors)) = host.main_link() {
            if user_choice && id == peer.id {
                remembered = Some((id, host.local()?.monitors, monitors, from, side));
            }
        }
    }
    let _ = save(engine, host, |p| {
        if let Some(side) = placement {
            p.placement = side;
        }
        if let Some((id, main, peer, origin, side)) = &remembered {
            remember(p, id, main, peer, *origin, *side);
        }
    });
    let applied = host.apply(None, topology);
    host.changed();
    applied.map(|_| ())
}

/// Dwell time and corner dead zone live in the links: a live link has to get the new ones.
pub fn reapply_link_settings<H: Host>(_engine: &Engine, host: &H) -> Result<(), String> {
    let Some(prefs) = loaded_prefs(host) else {
        return Ok(());
    };
    let deadzone = Some(prefs.settings.corner_deadzone_px as i32);
    let resistance = Some(prefs.settings.edge_resistance_ms);
    let mut topology = host.topology();
    let mut stale = false;
    for link in &mut topology.links {
        stale |= link.deadzone_px != deadzone || link.resistance_ms != resistance;
        link.deadzone_px = deadzone;
        link.resistance_ms = resistance;
    }
    if !stale {
        return Ok(());
    }
    let applied = host.apply(None, topology);
    host.changed();
    applied.map(|_| ())
}

pub fn set_auto_link<H: Host>(
    engine: &Engine,
    host: &H,
    id: &str,
    enabled: bool,
) -> Result<(), String> {
    let result = save(engine, host, |p| {
        p.auto_link.entry(id.into()).or_default().enabled = enabled;
    });
    host.changed();
    result
}

pub fn forget<H: Host>(engine: &Engine, host: &H, id: &str) -> Result<(), String> {
    {
        let mut rules = engine.rules();
        rules.unlinked.remove(id);
        rules.blocked.remove(id);
        rules.retry.remove(id);
        rules.due_at.remove(id);
    }
    let result = save(engine, host, |p| {
        p.auto_link.remove(id);
        p.layouts.remove(id);
    });
    host.changed();
    result
}

/// What the window shows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub prefs: Option<KvmPrefs>,
    pub topology: TopologyConfig,
    /// The PC an automatic try is dialling.
    pub linking: Option<String>,
    pub auto_link_blocked: BTreeMap<String, String>,
    pub layout_notice: Option<String>,
    /// A layout or automatic link that could not be written to the file.
    pub save_error: Option<String>,
}

pub fn snapshot<H: Host>(engine: &Engine, host: &H) -> Snapshot {
    let mut topology = host.topology();
    if let Ok(local) = host.local() {
        topology.computers.retain(|c| !c.is_local);
        topology.computers.insert(0, this_pc(&local));
    }
    let ids: HashSet<String> = topology.computers.iter().map(|c| c.id.clone()).collect();
    topology
        .links
        .retain(|l| ids.contains(&l.from_id) && ids.contains(&l.to_id));
    let alone = !topology.computers.iter().any(|c| !c.is_local);
    if alone {
        topology.remote_origin = None;
        topology.origin_unit = Default::default();
    }
    let prefs = loaded_prefs(host);
    let rules = engine.rules();
    Snapshot {
        prefs,
        topology,
        linking: rules.trying.as_ref().map(|t| t.id.clone()),
        auto_link_blocked: rules.blocked.clone(),
        layout_notice: rules.layout_notice.clone().filter(|_| !alone),
        save_error: rules.save_error.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kvm::prefs::{AutoLinkPref, RawPrefs};
    use crate::kvm::protocol::Point;
    use crate::test_dir::TempDir;
    use std::sync::Arc;
    use tokio::sync::Notify;

    const IP: &str = "10.0.0.2";

    fn mon(x: i32, width: i32) -> MonitorDisplay {
        MonitorDisplay {
            id: format!("m{x}"),
            device_name: format!("m{x}"),
            x,
            y: 0,
            width,
            height: 1080,
            is_primary: x == 0,
            mm: None,
        }
    }

    fn beacon(id: &str, ip: &str) -> DiscoveredNode {
        DiscoveredNode {
            id: id.into(),
            name: id.into(),
            ip: ip.into(),
            port: 4177,
            screen_w: 1920,
            screen_h: 1080,
            last_seen_secs: 0,
        }
    }

    fn target(id: &str, ip: &str) -> Target {
        Target {
            id: id.into(),
            name: id.into(),
            ip: ip.into(),
            port: 4177,
            screen_w: 1920,
            screen_h: 1080,
        }
    }

    struct World {
        now: Instant,
        now_ms: i64,
        my_id: String,
        monitors: Vec<MonitorDisplay>,
        peer_monitors: Vec<MonitorDisplay>,
        discovered: Vec<DiscoveredNode>,
        trusted: Vec<String>,
        /// A controller is connected to this PC.
        controlled: bool,
        main: Option<(String, Vec<MonitorDisplay>)>,
        topology: TopologyConfig,
        /// Every dial: address and expected id.
        dials: Vec<(String, Option<String>)>,
        fail: Option<String>,
        /// The next dial waits for this.
        hold: Option<Arc<Notify>>,
        applied: usize,
        disconnects: usize,
        logged: Vec<String>,
    }

    struct Fake {
        world: Mutex<World>,
        store: Mutex<Store>,
        dir: TempDir,
    }

    impl Fake {
        /// Paired and discovered: `bbb`. Settings carried over, nothing enabled.
        fn new() -> Self {
            let fake = Self::without_prefs();
            fake.store
                .lock()
                .unwrap()
                .import(RawPrefs::default())
                .unwrap();
            fake
        }

        fn without_prefs() -> Self {
            let dir = TempDir::new("anyleap-link-engine");
            Self {
                world: Mutex::new(World {
                    now: Instant::now(),
                    now_ms: 1_000,
                    my_id: "aaa".into(),
                    monitors: vec![mon(0, 1920)],
                    peer_monitors: vec![mon(0, 1920)],
                    discovered: vec![beacon("bbb", IP)],
                    trusted: vec!["bbb".into()],
                    controlled: false,
                    main: None,
                    topology: TopologyConfig::default(),
                    dials: Vec::new(),
                    fail: None,
                    hold: None,
                    applied: 0,
                    disconnects: 0,
                    logged: Vec::new(),
                }),
                store: Mutex::new(Store::new(dir.to_path_buf())),
                dir,
            }
        }

        fn w(&self) -> MutexGuard<'_, World> {
            self.world.lock().unwrap()
        }

        fn saved(&self) -> KvmPrefs {
            self.store.lock().unwrap().prefs().unwrap().clone()
        }

        fn dialled(&self) -> Vec<Option<String>> {
            self.w().dials.iter().map(|d| d.1.clone()).collect()
        }

        fn after(&self, secs: u64) {
            self.w().now += Duration::from_secs(secs);
            self.w().now_ms += secs as i64 * 1000;
        }

        /// The link breaks; nobody pressed Unlink.
        fn lose_link(&self) {
            let mut w = self.w();
            w.main = None;
            w.topology = TopologyConfig::default();
        }

        fn origin(&self) -> Option<Point> {
            self.w().topology.remote_origin
        }

        fn hold_next_dial(&self) -> Arc<Notify> {
            let gate = Arc::new(Notify::new());
            self.w().hold = Some(gate.clone());
            gate
        }
    }

    impl Host for Fake {
        fn now(&self) -> Instant {
            self.w().now
        }
        fn now_ms(&self) -> i64 {
            self.w().now_ms
        }
        fn local(&self) -> Result<Local, String> {
            let w = self.w();
            Ok(Local {
                id: w.my_id.clone(),
                name: "Main".into(),
                monitors: w.monitors.clone(),
            })
        }
        fn ensure_discovery(&self) {}
        fn discovered(&self) -> Vec<DiscoveredNode> {
            self.w().discovered.clone()
        }
        fn trusted_ids(&self) -> Vec<String> {
            self.w().trusted.clone()
        }
        fn is_linked(&self) -> bool {
            let w = self.w();
            w.main.is_some() || w.controlled
        }
        fn main_link(&self) -> Option<(String, Vec<MonitorDisplay>)> {
            self.w().main.clone()
        }
        fn topology(&self) -> TopologyConfig {
            self.w().topology.clone()
        }
        async fn dial(
            &self,
            ip: &str,
            _port: u16,
            expected_id: Option<&str>,
        ) -> Result<LinkedPeer, String> {
            let hold = {
                let mut w = self.w();
                w.dials.push((ip.into(), expected_id.map(String::from)));
                w.hold.take()
            };
            if let Some(hold) = hold {
                hold.notified().await;
            }
            let mut w = self.w();
            if let Some(why) = w.fail.clone() {
                return Err(why);
            }
            let id = w
                .discovered
                .iter()
                .find(|d| d.ip == ip)
                .map(|d| d.id.clone())
                .or_else(|| expected_id.map(String::from))
                .unwrap_or_else(|| "bbb".into());
            w.main = Some((id.clone(), w.peer_monitors.clone()));
            Ok(LinkedPeer {
                name: id.clone(),
                address: ip.into(),
                monitors: w.peer_monitors.clone(),
                id,
            })
        }
        fn apply(&self, peer: Option<&str>, topology: TopologyConfig) -> Result<bool, String> {
            let mut w = self.w();
            if peer.is_some() && w.main.as_ref().map(|m| m.0.as_str()) != peer {
                return Ok(false);
            }
            w.topology = topology;
            w.applied += 1;
            Ok(true)
        }
        fn disconnect(&self) {
            let mut w = self.w();
            w.disconnects += 1;
            w.main = None;
            w.controlled = false;
            w.topology = TopologyConfig::default();
        }
        fn drop_link(&self, peer_id: &str) {
            let mut w = self.w();
            if w.main.as_ref().is_some_and(|m| m.0 == peer_id) {
                w.main = None;
            }
        }
        fn prefs<R>(&self, f: impl FnOnce(&mut Store) -> R) -> Result<R, String> {
            Ok(f(&mut self.store.lock().unwrap()))
        }
        fn linked(&self, name: &str, address: &str) {
            self.w().logged.push(format!("{name} {address}"));
        }
        fn changed(&self) {}
    }

    fn enable(engine: &Engine, host: &Fake, ids: &[&str]) {
        for id in ids {
            set_auto_link(engine, host, id, true).unwrap();
        }
    }

    fn setup() -> (Engine, Fake) {
        let (engine, host) = (Engine::default(), Fake::new());
        enable(&engine, &host, &["bbb"]);
        (engine, host)
    }

    fn by_hand(id: &str) -> Target {
        target(id, IP)
    }

    fn yielding() -> impl Future<Output = ()> {
        tokio::task::yield_now()
    }

    // --- Rules, without any network ---

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_first_candidate_is_dialled() {
        let mut rules = Rules::default();
        let now = Instant::now();
        assert_eq!(
            rules
                .next_dial(&ids(&["ccc", "bbb"]), "aaa", now)
                .as_deref(),
            Some("ccc")
        );
        assert_eq!(rules.next_dial(&[], "aaa", now), None);
    }

    #[test]
    fn retries_double_from_5_to_60_s_and_others_go_meanwhile() {
        let mut rules = Rules::default();
        let mut now = Instant::now();
        let one = ids(&["bbb"]);
        for wait in [5, 10, 20, 40, 60, 60] {
            rules.note_failure("bbb", now);
            now += Duration::from_secs(wait) - Duration::from_millis(1);
            assert_eq!(rules.next_dial(&one, "aaa", now), None, "{wait}");
            now += Duration::from_millis(1);
            assert_eq!(rules.next_dial(&one, "aaa", now), Some("bbb".into()));
        }
        rules.note_failure("bbb", now);
        assert_eq!(
            rules.next_dial(&ids(&["bbb", "ccc"]), "aaa", now),
            Some("ccc".into())
        );
    }

    #[test]
    fn the_greater_id_waits_5_s_from_when_the_other_appeared() {
        let mut rules = Rules::default();
        let now = Instant::now();
        let one = ids(&["bbb"]);
        let at = |s| now + Duration::from_secs(s);
        assert_eq!(rules.next_dial(&one, "zzz", at(0)), None);
        assert_eq!(rules.next_dial(&one, "zzz", at(4)), None);
        assert_eq!(rules.next_dial(&one, "zzz", at(5)), Some("bbb".into()));
        // Gone and back: the wait starts over.
        assert_eq!(rules.next_dial(&one, "zzz", at(6)), None);
        assert_eq!(rules.next_dial(&[], "zzz", at(7)), None);
        assert_eq!(rules.next_dial(&one, "zzz", at(11)), None);
    }

    // --- automatic link ---

    #[tokio::test]
    async fn nothing_happens_before_the_settings_are_there() {
        let (engine, host) = (Engine::default(), Fake::without_prefs());
        tick(&engine, &host).await;
        assert!(host.dialled().is_empty());
        assert_eq!(std::fs::read_dir(&*host.dir).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn is_off_by_default_and_after_switching_off() {
        let (engine, host) = (Engine::default(), Fake::new());
        tick(&engine, &host).await;
        enable(&engine, &host, &["bbb"]);
        set_auto_link(&engine, &host, "bbb", false).unwrap();
        tick(&engine, &host).await;
        assert!(host.dialled().is_empty());
    }

    #[tokio::test]
    async fn an_unpaired_pc_is_not_dialled() {
        let (engine, host) = setup();
        host.w().trusted.clear();
        tick(&engine, &host).await;
        assert!(host.dialled().is_empty());
    }

    #[tokio::test]
    async fn nothing_is_dialled_while_linked_either_way_or_pairing() {
        let (engine, host) = setup();
        host.w().main = Some(("ccc".into(), vec![]));
        tick(&engine, &host).await;
        host.w().main = None;
        host.w().controlled = true;
        tick(&engine, &host).await;
        host.w().controlled = false;
        engine.set_pairing_open(true);
        tick(&engine, &host).await;
        assert!(host.dialled().is_empty());
        engine.set_pairing_open(false);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 1);
    }

    #[tokio::test]
    async fn dials_the_beacon_address_applies_the_preset_and_logs_it() {
        let (engine, host) = setup();
        tick(&engine, &host).await;
        assert_eq!(host.w().dials, [(IP.to_string(), Some("bbb".to_string()))]);
        assert_eq!(host.origin(), Some(Point { x: 1920, y: 0 }));
        let topology = host.topology();
        assert_eq!(topology.computers[0].id, "aaa");
        assert_eq!(topology.computers[0].name, "Main (This PC)");
        assert_eq!(topology.computers[1].id, "bbb");
        let link = &topology.links[0];
        assert_eq!(
            (link.from_edge.as_str(), link.to_edge.as_str()),
            ("right", "left")
        );
        assert_eq!(
            (link.deadzone_px, link.resistance_ms),
            (Some(48), Some(120))
        );
        assert_eq!(host.w().logged, [format!("bbb {IP}")]);
        assert_eq!(
            host.saved().auto_link["bbb"],
            AutoLinkPref {
                enabled: true,
                last_linked: 1_000
            }
        );
        assert_eq!(snapshot(&engine, &host).linking, None);
    }

    #[tokio::test]
    async fn picks_the_pc_linked_most_recently_also_after_a_restart() {
        let (engine, host) = (Engine::default(), Fake::new());
        host.w().discovered = vec![beacon("bbb", IP), beacon("ccc", "10.0.0.3")];
        host.w().trusted = vec!["bbb".into(), "ccc".into()];
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        host.lose_link();
        host.after(1);
        link(&engine, &host, target("ccc", "10.0.0.3"), How::ByHand)
            .await
            .unwrap();
        host.lose_link();
        enable(&engine, &host, &["bbb", "ccc"]);
        tick(&Engine::default(), &host).await;
        assert_eq!(host.dialled().last().unwrap().as_deref(), Some("ccc"));
    }

    #[tokio::test]
    async fn waits_for_the_other_pc_when_its_id_is_greater_and_checks_again() {
        let (engine, host) = setup();
        host.w().my_id = "zzz".into();
        tick(&engine, &host).await;
        host.after(4);
        tick(&engine, &host).await;
        assert!(host.dialled().is_empty());
        host.after(1);
        host.w().controlled = true;
        tick(&engine, &host).await;
        assert!(host.dialled().is_empty());
        host.w().controlled = false;
        tick(&engine, &host).await;
        host.after(5);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 1);
    }

    #[tokio::test]
    async fn backs_off_silently_and_starts_again_after_the_pc_was_gone() {
        let (engine, host) = setup();
        host.w().fail = Some("Connection timed out".into());
        tick(&engine, &host).await;
        host.after(4);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 1);
        host.after(1);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 2);
        let shown = snapshot(&engine, &host);
        assert!(shown.auto_link_blocked.is_empty() && shown.save_error.is_none());
        host.w().discovered.clear();
        tick(&engine, &host).await;
        host.w().discovered = vec![beacon("bbb", IP)];
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 3);
    }

    #[tokio::test]
    async fn not_paired_or_a_changed_identity_blocks_until_a_link_by_hand() {
        for why in [
            "Peer not paired — enter its PIN first",
            "Peer identity changed — re-pair",
        ] {
            let (engine, host) = setup();
            host.w().fail = Some(why.into());
            tick(&engine, &host).await;
            host.after(600);
            tick(&engine, &host).await;
            assert_eq!(host.dialled().len(), 1);
            assert_eq!(snapshot(&engine, &host).auto_link_blocked["bbb"], why);

            host.w().fail = None;
            link(&engine, &host, by_hand("bbb"), How::ByHand)
                .await
                .unwrap();
            assert!(snapshot(&engine, &host).auto_link_blocked.is_empty());
            host.lose_link();
            tick(&engine, &host).await;
            assert_eq!(host.dialled().len(), 3);
        }
    }

    #[tokio::test]
    async fn a_pc_linked_elsewhere_is_tried_again_and_not_blocked() {
        let (engine, host) = setup();
        host.w().fail = Some(crate::kvm::client::PEER_BUSY.into());
        tick(&engine, &host).await;
        host.after(5);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 2);
        assert!(snapshot(&engine, &host).auto_link_blocked.is_empty());
    }

    #[tokio::test]
    async fn unlink_here_holds_until_link_is_pressed() {
        let (engine, host) = setup();
        tick(&engine, &host).await;
        unlink(&engine, &host);
        assert_eq!(host.w().disconnects, 1);
        host.after(600);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 1);
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        host.lose_link();
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 3);
    }

    #[tokio::test]
    async fn an_unlink_by_the_other_pc_holds() {
        let (engine, host) = setup();
        tick(&engine, &host).await;
        engine.mark_unlinked("bbb");
        host.lose_link();
        host.after(600);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 1);
    }

    #[tokio::test]
    async fn an_unlink_during_a_try_drops_what_it_dialled() {
        let (engine, host) = setup();
        let release = host.hold_next_dial();
        tokio::join!(tick(&engine, &host), async {
            yielding().await;
            unlink(&engine, &host);
            release.notify_one();
        });
        assert!(host.w().main.is_none());
        assert_eq!(host.w().applied, 0);
        host.after(600);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 1);
    }

    #[tokio::test]
    async fn a_broken_link_is_made_again() {
        let (engine, host) = setup();
        tick(&engine, &host).await;
        host.lose_link();
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 2);
    }

    #[tokio::test]
    async fn a_link_by_hand_to_another_pc_overtakes_a_try() {
        let (engine, host) = setup();
        host.w().discovered = vec![beacon("bbb", IP), beacon("ccc", "10.0.0.3")];
        let release = host.hold_next_dial();
        let (_, by_hand) = tokio::join!(tick(&engine, &host), async {
            yielding().await;
            let linked = link(&engine, &host, target("ccc", "10.0.0.3"), How::ByHand).await;
            release.notify_one();
            linked
        });
        assert_eq!(by_hand, Ok(true));
        assert_eq!(host.w().applied, 1);
        assert_eq!(host.topology().computers[1].id, "ccc");
    }

    #[tokio::test]
    async fn a_link_by_hand_to_the_pc_being_tried_waits_for_that_try() {
        let (engine, host) = setup();
        let release = host.hold_next_dial();
        let (_, by_hand, _) = tokio::join!(
            tick(&engine, &host),
            link(&engine, &host, target("peer-10-0-0-2", IP), How::ByHand),
            async {
                yielding().await;
                release.notify_one();
            }
        );
        assert_eq!(by_hand, Ok(true));
        assert_eq!(host.dialled().len(), 1);
        assert_eq!(host.topology().computers[1].id, "bbb");
    }

    #[tokio::test]
    async fn a_link_by_hand_dials_itself_after_the_try_it_waited_for_failed() {
        let (engine, host) = setup();
        let release = host.hold_next_dial();
        host.w().fail = Some("Connection timed out".into());
        let (_, by_hand, _) = tokio::join!(
            tick(&engine, &host),
            link(&engine, &host, by_hand("bbb"), How::ByHand),
            async {
                yielding().await;
                release.notify_one();
            }
        );
        assert_eq!(by_hand, Err("Connection timed out".into()));
        assert_eq!(host.dialled(), [Some("bbb".into()), None]);
    }

    #[tokio::test]
    async fn two_ticks_never_overlap() {
        let (engine, host) = setup();
        let release = host.hold_next_dial();
        tokio::join!(tick(&engine, &host), async {
            yielding().await;
            assert_eq!(snapshot(&engine, &host).linking.as_deref(), Some("bbb"));
            tick(&engine, &host).await;
            release.notify_one();
        });
        assert_eq!(host.dialled().len(), 1);
    }

    #[tokio::test]
    async fn a_refused_try_changes_nothing() {
        let (engine, host) = setup();
        host.w().fail = Some("Automatic link refused: another PC answered".into());
        tick(&engine, &host).await;
        assert_eq!(host.w().applied, 0);
        assert!(host.w().logged.is_empty());
        assert_eq!(host.saved().auto_link["bbb"].last_linked, 0);
    }

    #[tokio::test]
    async fn forget_removes_everything_about_the_pc() {
        let (engine, host) = setup();
        tick(&engine, &host).await;
        set_layout(&engine, &host, dragged(&host), true).unwrap();
        unlink(&engine, &host);
        assert!(
            host.saved().layouts.contains_key("bbb"),
            "stays after Unlink"
        );
        forget(&engine, &host, "bbb").unwrap();
        assert!(host.saved().auto_link.is_empty() && host.saved().layouts.is_empty());
        enable(&engine, &host, &["bbb"]);
        tick(&engine, &host).await;
        assert_eq!(host.dialled().len(), 2, "the Unlink is forgotten too");
    }

    #[tokio::test]
    async fn a_failed_save_is_reported_and_does_not_stop_the_link() {
        let (engine, host) = (Engine::default(), Fake::without_prefs());
        let blocked = host.dir.join("blocked");
        std::fs::write(&blocked, b"x").unwrap();
        *host.store.lock().unwrap() = Store::new(blocked);
        assert!(host
            .store
            .lock()
            .unwrap()
            .import(RawPrefs::default())
            .is_err());
        assert_eq!(
            link(&engine, &host, by_hand("bbb"), How::ByHand).await,
            Ok(true)
        );
        assert_eq!(host.w().applied, 1);
        assert!(snapshot(&engine, &host).save_error.is_some());
        assert!(set_auto_link(&engine, &host, "bbb", true).is_err());
    }

    // --- layouts of a link ---

    const CHOSEN: Point = Point { x: 200, y: 1080 };

    /// The window's topology after the user dragged the other PC under this one.
    fn dragged(host: &Fake) -> TopologyConfig {
        let mut topology = host.topology();
        topology.remote_origin = Some(CHOSEN);
        topology.links[0].from_edge = "bottom".into();
        topology.links[0].to_edge = "top".into();
        topology
    }

    async fn linked_and_dragged(engine: &Engine, host: &Fake) {
        link(engine, host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        set_layout(engine, host, dragged(host), true).unwrap();
        assert_eq!(host.origin(), Some(CHOSEN));
    }

    #[tokio::test]
    async fn a_new_pc_goes_on_the_preferred_side_and_a_dragged_origin_comes_back() {
        let (engine, host) = (Engine::default(), Fake::new());
        linked_and_dragged(&engine, &host).await;
        assert_eq!(host.saved().placement, Edge::Bottom);
        host.lose_link();
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        assert_eq!(host.origin(), Some(CHOSEN));
        assert_eq!(host.topology().links[0].from_edge, "bottom");
    }

    #[tokio::test]
    async fn a_link_by_typed_ip_uses_the_real_id() {
        let (engine, host) = (Engine::default(), Fake::new());
        link(&engine, &host, by_hand("peer-10-0-0-2"), How::ByHand)
            .await
            .unwrap();
        set_layout(&engine, &host, dragged(&host), true).unwrap();
        assert_eq!(host.saved().layouts.keys().collect::<Vec<_>>(), ["bbb"]);
        assert_eq!(host.saved().auto_link.keys().collect::<Vec<_>>(), ["bbb"]);
    }

    #[tokio::test]
    async fn only_the_users_choice_for_the_linked_pc_is_remembered() {
        let (engine, host) = (Engine::default(), Fake::new());
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        set_layout(&engine, &host, dragged(&host), false).unwrap();
        assert!(host.saved().layouts.is_empty());
        // No status names the peer yet.
        let topology = dragged(&host);
        host.w().main = None;
        set_layout(&engine, &host, topology, true).unwrap();
        assert!(host.saved().layouts.is_empty());
        assert_eq!(host.saved().placement, Edge::Bottom);
    }

    #[tokio::test]
    async fn the_window_cannot_bring_back_old_link_settings() {
        let (engine, host) = (Engine::default(), Fake::new());
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        let mut stale = dragged(&host);
        stale.links[0].deadzone_px = Some(1);
        stale.links[0].resistance_ms = Some(1);
        set_layout(&engine, &host, stale, true).unwrap();
        assert_eq!(host.topology().links[0].deadzone_px, Some(48));
        assert_eq!(host.topology().links[0].resistance_ms, Some(120));
    }

    fn patch(host: &Fake, json: serde_json::Value) {
        let serde_json::Value::Object(map) = json else {
            unreachable!()
        };
        host.store.lock().unwrap().patch_settings(map).unwrap();
    }

    #[tokio::test]
    async fn changed_deadzone_or_dwell_reaches_the_live_link_only() {
        let (engine, host) = (Engine::default(), Fake::new());
        reapply_link_settings(&engine, &host).unwrap();
        assert_eq!(host.w().applied, 0, "no link");
        linked_and_dragged(&engine, &host).await;
        let (applied, layouts) = (host.w().applied, host.saved().layouts);
        reapply_link_settings(&engine, &host).unwrap();
        assert_eq!(host.w().applied, applied, "nothing changed");
        patch(
            &host,
            serde_json::json!({ "edgeResistanceMs": 200, "cornerDeadzonePx": 12 }),
        );
        reapply_link_settings(&engine, &host).unwrap();
        let link = host.topology().links[0].clone();
        assert_eq!(
            (link.resistance_ms, link.deadzone_px),
            (Some(200), Some(12))
        );
        assert_eq!(host.origin(), Some(CHOSEN));
        assert_eq!(host.saved().layouts, layouts);
    }

    #[tokio::test]
    async fn a_peer_without_monitors_is_placed_by_its_screen_size() {
        let (engine, host) = (Engine::default(), Fake::new());
        host.w().peer_monitors.clear();
        let mut small = by_hand("bbb");
        (small.screen_w, small.screen_h) = (1280, 720);
        host.store
            .lock()
            .unwrap()
            .change(|p| p.placement = Edge::Left)
            .unwrap();
        link(&engine, &host, small, How::ByHand).await.unwrap();
        assert_eq!(host.origin(), Some(Point { x: -1280, y: 0 }));
        let peer = &host.topology().computers[1];
        assert_eq!((peer.bounds.width, peer.bounds.height), (1280, 720));
        assert!(peer.monitors.is_empty());

        // No size anywhere: the full HD stand-in.
        host.lose_link();
        host.w().discovered.clear();
        let mut blank = by_hand("bbb");
        (blank.screen_w, blank.screen_h) = (0, 0);
        link(&engine, &host, blank, How::ByHand).await.unwrap();
        assert_eq!(host.origin(), Some(Point { x: -1920, y: 0 }));
    }

    #[tokio::test]
    async fn a_typed_ip_link_takes_the_size_from_the_beacon_of_the_answering_pc() {
        let (engine, host) = (Engine::default(), Fake::new());
        host.w().peer_monitors.clear();
        host.w().discovered[0].screen_w = 1280;
        host.w().discovered[0].screen_h = 720;
        let mut typed = by_hand("peer-10-0-0-2");
        (typed.screen_w, typed.screen_h) = (0, 0);
        link(&engine, &host, typed, How::ByHand).await.unwrap();
        assert_eq!(host.topology().computers[1].bounds.width, 1280);
    }

    #[tokio::test]
    async fn a_monitor_change_resets_on_the_current_side_with_a_notice_and_back_without() {
        let (engine, host) = (Engine::default(), Fake::new());
        linked_and_dragged(&engine, &host).await;
        // The preferred side differs from the link's: the link's wins.
        host.store
            .lock()
            .unwrap()
            .change(|p| p.placement = Edge::Left)
            .unwrap();
        host.w().monitors = vec![mon(0, 1920), mon(1920, 1920)];
        tick(&engine, &host).await;
        assert_eq!(host.origin(), Some(Point { x: 0, y: 1080 }));
        assert_eq!(host.topology().links[0].from_edge, "bottom");
        assert_eq!(
            snapshot(&engine, &host).layout_notice.as_deref(),
            Some("Display layout changed on Main PC — reset to BOTTOM preset.")
        );
        engine.dismiss_layout_notice();
        assert_eq!(snapshot(&engine, &host).layout_notice, None);

        host.w().monitors = vec![mon(0, 1920), mon(1920, 1920)];
        let applied = host.w().applied;
        tick(&engine, &host).await;
        assert_eq!(host.w().applied, applied, "nothing changed since");

        host.w().monitors = vec![mon(0, 1920)];
        tick(&engine, &host).await;
        assert_eq!(host.origin(), Some(CHOSEN));
        assert_eq!(snapshot(&engine, &host).layout_notice, None);
    }

    /// What the Linked PC reports while the link is up.
    fn linked_pc_reports(host: &Fake, monitors: Vec<MonitorDisplay>) {
        host.w().main.as_mut().unwrap().1 = monitors;
    }

    #[tokio::test]
    async fn a_changed_monitor_on_the_linked_pc_brings_its_saved_layout() {
        let (engine, host) = (Engine::default(), Fake::new());
        linked_and_dragged(&engine, &host).await;

        linked_pc_reports(&host, vec![mon(0, 1920), mon(1920, 1920)]);
        tick(&engine, &host).await;
        assert_eq!(host.origin(), Some(Point { x: 0, y: 1080 }));
        assert_eq!(host.topology().links[0].from_edge, "bottom");
        assert_eq!(host.topology().computers[1].monitors.len(), 2);
        assert_eq!(host.topology().computers[1].bounds.width, 3840);
        assert_eq!(
            snapshot(&engine, &host).layout_notice.as_deref(),
            Some("Display layout changed on Linked PC — reset to BOTTOM preset.")
        );
        let applied = host.w().applied;
        tick(&engine, &host).await;
        assert_eq!(host.w().applied, applied, "nothing changed since");

        // Back to the arrangement the dragged layout was saved for.
        linked_pc_reports(&host, vec![mon(0, 1920)]);
        tick(&engine, &host).await;
        assert_eq!(host.origin(), Some(CHOSEN));
        assert_eq!(snapshot(&engine, &host).layout_notice, None);
    }

    #[tokio::test]
    async fn the_same_monitors_again_or_none_at_all_move_nothing() {
        let (engine, host) = (Engine::default(), Fake::new());
        linked_and_dragged(&engine, &host).await;
        let applied = host.w().applied;
        let mut renamed = mon(0, 1920);
        renamed.id = "renumbered".into();
        renamed.device_name = "renumbered".into();
        for reported in [vec![mon(0, 1920)], vec![renamed], Vec::new()] {
            linked_pc_reports(&host, reported);
            tick(&engine, &host).await;
        }
        assert_eq!(host.w().applied, applied);
        assert_eq!(snapshot(&engine, &host).layout_notice, None);
    }

    #[tokio::test]
    async fn nothing_is_dialled_while_a_link_by_hand_is_under_way() {
        let (engine, host) = setup();
        let release = host.hold_next_dial();
        let (linked, _) = tokio::join!(
            link(&engine, &host, target("ccc", "10.0.0.3"), How::ByHand),
            async {
                yielding().await;
                tick(&engine, &host).await;
                release.notify_one();
            }
        );
        assert_eq!(linked, Ok(true));
        assert_eq!(host.dialled().len(), 1);
    }

    #[tokio::test]
    async fn the_other_pc_is_as_large_as_all_its_monitors() {
        let (engine, host) = (Engine::default(), Fake::new());
        host.w().peer_monitors = vec![mon(0, 1920), mon(1920, 1920)];
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        let peer = host.topology().computers[1].clone();
        assert_eq!((peer.bounds.x, peer.bounds.width), (1920, 3840));
        assert_eq!(peer.monitors.len(), 2);
    }

    #[tokio::test]
    async fn the_snapshot_starts_with_this_pc_and_has_no_origin_without_a_peer() {
        let (engine, host) = (Engine::default(), Fake::new());
        host.w().topology.remote_origin = Some(CHOSEN);
        host.w().topology.origin_unit = Unit::Desk;
        host.w().topology.links = vec![TopologyLink {
            from_id: "aaa".into(),
            from_edge: "right".into(),
            to_id: "gone".into(),
            to_edge: "left".into(),
            offset_x: None,
            offset_y: None,
            deadzone_px: None,
            resistance_ms: None,
        }];
        let shown = snapshot(&engine, &host);
        assert_eq!(shown.topology.computers.len(), 1);
        assert!(shown.topology.computers[0].is_local);
        assert_eq!(shown.topology.computers[0].bounds.width, 1920);
        assert_eq!(shown.topology.remote_origin, None);
        assert_eq!(shown.topology.origin_unit, Unit::Px);
        assert!(shown.topology.links.is_empty());
        assert!(shown.prefs.is_some());
    }

    // --- SPEC-40: the unit beside the origin, the whole way ---

    use crate::kvm::commands::prepare_topology_update;
    use crate::kvm::desk::Unit;
    use crate::kvm::dragdrop::compute_main_seam_strips;
    use crate::kvm::input_logic::{compute_linked_seams, crossing};

    /// The entry 1.4.0 kept in the window: the laptop left of the monitor, lower.
    const OLD: &str = r#"{"bbb":[
        {"main":"0,0,1920x1080","peer":"0,0,1920x1200","x":-1920,"y":540,"side":"left"}]}"#;

    fn screen(height: i32, mm: Option<[i32; 2]>) -> Vec<MonitorDisplay> {
        vec![MonitorDisplay {
            height,
            mm,
            ..mon(0, 1920)
        }]
    }

    fn upgraded(main_mm: Option<[i32; 2]>, peer_mm: Option<[i32; 2]>) -> (Engine, Fake) {
        let (engine, host) = (Engine::default(), Fake::without_prefs());
        let raw = RawPrefs {
            layouts: Some(OLD.into()),
            ..RawPrefs::default()
        };
        host.store.lock().unwrap().import(raw).unwrap();
        host.w().monitors = screen(1080, main_mm);
        host.w().peer_monitors = screen(1200, peer_mm);
        (engine, host)
    }

    fn screens(host: &Fake) -> (Vec<MonitorDisplay>, Vec<MonitorDisplay>) {
        let w = host.w();
        (w.monitors.clone(), w.peer_monitors.clone())
    }

    /// What the app does with a topology before it crosses with it.
    fn applied(host: &Fake) -> TopologyConfig {
        let (main, peer) = screens(host);
        prepare_topology_update(
            &Default::default(),
            host.topology(),
            &main,
            Some(("bbb", &peer)),
        )
        .unwrap()
        .0
    }

    const MONITOR_MM: Option<[i32; 2]> = Some([530, 290]);
    const LAPTOP_MM: Option<[i32; 2]> = Some([302, 188]);

    #[tokio::test]
    async fn an_origin_of_1_4_0_is_desk_all_the_way_when_both_pcs_report_sizes() {
        let (engine, host) = upgraded(MONITOR_MM, LAPTOP_MM);
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        let (main, peer) = screens(&host);

        let topology = applied(&host);
        let desk = Some(Point { x: -3020, y: 1752 });
        assert_eq!(
            (topology.remote_origin, topology.origin_unit),
            (desk, Unit::Desk)
        );
        // `bounds` stays pixels.
        let bounds = &topology.computers[1].bounds;
        assert!(
            bounds.x == -1920 && (bounds.y - 540).abs() <= 200,
            "{bounds:?}"
        );

        let cross = crossing(&topology, &main, &peer, Some("aaa"));
        assert_eq!(cross.origin.map(|p| p.unit), Some(Unit::Desk));
        // The same height on the desk: 750 of 1080 is 270 of 1200.
        let seam = &cross.seams[0];
        assert_eq!(seam.open, Some([0, 1080]));
        assert!(cross.linked[0].main_start.is_some());
        let strips = compute_main_seam_strips(&main, &cross.seams);
        assert_eq!((strips[0].y, strips[0].height), (0, 1080));

        let saved = &host.saved().layouts["bbb"];
        assert_eq!(saved.len(), 2, "the pixel entry stays");
        assert_eq!(
            (saved[0].x, saved[0].y, saved[0].unit),
            (-3020, 1752, Unit::Desk)
        );
        assert_eq!(saved[0].peer, "0,0,1920x1200@302x188");

        // The window sends it back, with its unit or, until Task 4, a pixel one without.
        set_layout(&engine, &host, topology.clone(), true).unwrap();
        assert_eq!(applied(&host).remote_origin, desk);
        let mut window = topology;
        (window.remote_origin, window.origin_unit) = (Some(Point { x: -1920, y: 0 }), Unit::Px);
        set_layout(&engine, &host, window, true).unwrap();
        let saved = &host.saved().layouts["bbb"][0];
        assert_eq!(saved.unit, Unit::Desk);
        assert_eq!(
            applied(&host).remote_origin,
            Some(Point {
                x: saved.x,
                y: saved.y
            })
        );
    }

    #[tokio::test]
    async fn with_one_size_missing_everything_is_the_pixels_of_1_4_0() {
        for (main_mm, peer_mm) in [(MONITOR_MM, None), (None, LAPTOP_MM)] {
            let (engine, host) = upgraded(main_mm, peer_mm);
            link(&engine, &host, by_hand("bbb"), How::ByHand)
                .await
                .unwrap();
            let (main, peer) = screens(&host);
            let old = Point { x: -1920, y: 540 };

            let topology = applied(&host);
            assert_eq!(
                (topology.remote_origin, topology.origin_unit),
                (Some(old), Unit::Px)
            );
            let cross = crossing(&topology, &main, &peer, Some("aaa"));
            assert_eq!(cross.seams, compute_seams(&main, &peer, old));
            assert_eq!(
                cross.linked,
                compute_linked_seams(&main, &peer, old, Unit::Px)
            );
            assert_eq!(cross.linked[0].main_start, None);
            let strips = compute_main_seam_strips(&main, &cross.seams);
            assert_eq!((strips[0].y, strips[0].height), (540, 540));
            let saved = &host.saved().layouts["bbb"];
            assert_eq!(saved.len(), 1);
            assert_eq!(
                (saved[0].x, saved[0].y, saved[0].unit),
                (-1920, 540, Unit::Px)
            );
        }
    }

    #[tokio::test]
    async fn a_size_that_appears_and_disappears_during_a_link_changes_the_unit() {
        let (engine, host) = upgraded(MONITOR_MM, None);
        link(&engine, &host, by_hand("bbb"), How::ByHand)
            .await
            .unwrap();
        let shown = |host: &Fake| {
            let t = host.topology();
            (t.remote_origin.map(|p| (p.x, p.y)), t.origin_unit)
        };
        assert_eq!(shown(&host), (Some((-1920, 540)), Unit::Px));
        let size = |host: &Fake, mm| {
            let peer = screen(1200, mm);
            host.w().peer_monitors = peer.clone();
            host.w().main = Some(("bbb".into(), peer));
        };

        size(&host, LAPTOP_MM);
        tick(&engine, &host).await;
        assert_eq!(shown(&host), (Some((-3020, 1752)), Unit::Desk));
        assert_eq!(snapshot(&engine, &host).layout_notice, None);

        size(&host, None);
        tick(&engine, &host).await;
        assert_eq!(shown(&host), (Some((-1920, 540)), Unit::Px));
    }
}
