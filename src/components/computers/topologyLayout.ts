import type {
  ComputerNode,
  EdgeSide,
  KvmStatus,
  MonitorDisplay,
  Point,
  ScreenRect,
  Seam,
  TopologyLink,
} from "@/types/kvm";

export type ComputerRole = "none" | "main" | "linked";

export interface VisibleSections {
  showStatusCard: boolean;
  showAllowControlToggle: boolean;
  showPairingCode: boolean;
  showDiscoveredPeers: boolean;
  showLayoutCanvas: boolean;
  showEdgeControls: boolean;
  showBringCursorBack: boolean;
  showControlledByCard: boolean;
  showTrustedPeers: boolean;
  showUnlink: boolean;
}

export function getComputerRole(status: KvmStatus): ComputerRole {
  if (status.linked_peer?.role === "main") return "main";
  if (status.linked_peer?.role === "linked") return "linked";
  if (status.controller_edge) return "main";
  if (status.is_host_running && status.connected_peers.length > 0) {
    return "linked";
  }
  return "none";
}

export function getVisibleSections(role: ComputerRole): VisibleSections {
  switch (role) {
    case "main":
      return {
        showStatusCard: true,
        showAllowControlToggle: false,
        showPairingCode: false,
        showDiscoveredPeers: false,
        showLayoutCanvas: true,
        showEdgeControls: true,
        showBringCursorBack: true,
        showControlledByCard: false,
        showTrustedPeers: false,
        showUnlink: true,
      };
    case "linked":
      return {
        showStatusCard: false,
        showAllowControlToggle: false,
        showPairingCode: false,
        showDiscoveredPeers: false,
        showLayoutCanvas: false,
        showEdgeControls: false,
        showBringCursorBack: false,
        showControlledByCard: true,
        showTrustedPeers: true,
        showUnlink: true,
      };
    case "none":
    default:
      return {
        showStatusCard: true,
        showAllowControlToggle: true,
        showPairingCode: true,
        showDiscoveredPeers: true,
        showLayoutCanvas: false,
        showEdgeControls: false,
        showBringCursorBack: false,
        showControlledByCard: false,
        showTrustedPeers: false,
        showUnlink: false,
      };
  }
}

export function oppositeEdge(edge: EdgeSide): EdgeSide {
  switch (edge) {
    case "left":
      return "right";
    case "right":
      return "left";
    case "top":
      return "bottom";
    case "bottom":
      return "top";
  }
}

export function unionRect(monitors: MonitorDisplay[]): ScreenRect {
  if (!monitors || monitors.length === 0) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const m of monitors) {
    minX = Math.min(minX, m.x);
    minY = Math.min(minY, m.y);
    maxX = Math.max(maxX, m.x + m.width);
    maxY = Math.max(maxY, m.y + m.height);
  }
  return {
    x: minX,
    y: minY,
    width: Math.max(0, maxX - minX),
    height: Math.max(0, maxY - minY),
  };
}

export interface CanvasRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface PlacedMonitor {
  id: string;
  deviceName?: string;
  isPrimary: boolean;
  physical: ScreenRect;
  canvas: CanvasRect;
}

export interface SharedEdgeSpan {
  physicalStart: number;
  physicalEnd: number;
  canvas: CanvasRect;
}

export interface SeamCanvasRect {
  seam: Seam;
  /** The main monitor's place, in the layout's unit. */
  monitor: ScreenRect;
  orientation: "vertical" | "horizontal";
  canvas: CanvasRect;
}

export interface CanvasViewport {
  scale: number;
  minX: number;
  minY: number;
  originX: number;
  originY: number;
}

export interface CanvasLayoutResult {
  scale: number;
  viewport: CanvasViewport;
  remoteOrigin: Point;
  localUnionPhysical: ScreenRect;
  peerUnionPhysical: ScreenRect;
  localUnionCanvas: CanvasRect;
  peerUnionCanvas: CanvasRect;
  localMonitors: PlacedMonitor[];
  peerMonitors: PlacedMonitor[];
  seams: Seam[];
  seamRects: SeamCanvasRect[];
  sharedEdgeSpans: SharedEdgeSpan[];
}

function isEdgeMonitor(rect: ScreenRect, union: ScreenRect, side: EdgeSide): boolean {
  if (rect.width <= 0 || rect.height <= 0) return false;
  switch (side) {
    case "left":
      return rect.x === union.x;
    case "right":
      return rect.x + rect.width === union.x + union.width;
    case "top":
      return rect.y === union.y;
    case "bottom":
      return rect.y + rect.height === union.y + union.height;
  }
}

function mergeIntervals(intervals: Array<[number, number]>): Array<[number, number]> {
  if (intervals.length === 0) return [];
  const sorted = [...intervals].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const merged: Array<[number, number]> = [sorted[0]];
  for (let i = 1; i < sorted.length; i++) {
    const [start, end] = sorted[i];
    const last = merged[merged.length - 1];
    if (start <= last[1]) {
      last[1] = Math.max(last[1], end);
    } else {
      merged.push([start, end]);
    }
  }
  return merged;
}

export function normalizeMonitors(
  monitors: MonitorDisplay[] | undefined,
  fallbackBounds: ScreenRect | undefined,
  prefix: string
): MonitorDisplay[] {
  if (monitors && monitors.length > 0) {
    return monitors.map((m, idx) => {
      const id = m.id || m.device_name || `${prefix}-${idx + 1}`;
      return {
        ...m,
        id,
        device_name: m.device_name ?? m.id,
      };
    });
  }
  const w = fallbackBounds && fallbackBounds.width > 0 ? fallbackBounds.width : 1920;
  const h = fallbackBounds && fallbackBounds.height > 0 ? fallbackBounds.height : 1080;
  const fallbackId = `${prefix}-fallback`;
  return [
    {
      id: fallbackId,
      device_name: fallbackId,
      x: 0,
      y: 0,
      width: w,
      height: h,
      is_primary: true,
    },
  ];
}

function rectsStrictlyOverlap(a: ScreenRect, b: ScreenRect): boolean {
  if (a.width <= 0 || a.height <= 0 || b.width <= 0 || b.height <= 0) {
    return false;
  }
  return (
    a.x < b.x + b.width &&
    a.x + a.width > b.x &&
    a.y < b.y + b.height &&
    a.y + a.height > b.y
  );
}

/**
 * Pure TS twin of the Rust seam computation (used by the canvas for drawing).
 * Only touching edges (shared boundary line with positive overlap) form seams.
 */
export function computeSeams(
  mainMonitors: MonitorDisplay[],
  linkedMonitors: MonitorDisplay[],
  remoteOrigin: Point
): Seam[] {
  const seams: Seam[] = [];
  for (const mm of mainMonitors) {
    if (mm.width <= 0 || mm.height <= 0) continue;
    const mainId = mm.id || mm.device_name || "";
    for (const lm of linkedMonitors) {
      if (lm.width <= 0 || lm.height <= 0) continue;
      const linkedId = lm.id || lm.device_name || "";
      const lx = remoteOrigin.x + lm.x;
      const ly = remoteOrigin.y + lm.y;

      if (mm.x === lx + lm.width) {
        const start = Math.max(mm.y, ly);
        const end = Math.min(mm.y + mm.height, ly + lm.height);
        if (end > start) {
          seams.push({
            main_monitor_id: mainId,
            linked_monitor_id: linkedId,
            side: "left",
            start,
            end,
          });
        }
      }

      if (mm.x + mm.width === lx) {
        const start = Math.max(mm.y, ly);
        const end = Math.min(mm.y + mm.height, ly + lm.height);
        if (end > start) {
          seams.push({
            main_monitor_id: mainId,
            linked_monitor_id: linkedId,
            side: "right",
            start,
            end,
          });
        }
      }

      if (mm.y === ly + lm.height) {
        const start = Math.max(mm.x, lx);
        const end = Math.min(mm.x + mm.width, lx + lm.width);
        if (end > start) {
          seams.push({
            main_monitor_id: mainId,
            linked_monitor_id: linkedId,
            side: "top",
            start,
            end,
          });
        }
      }

      if (mm.y + mm.height === ly) {
        const start = Math.max(mm.x, lx);
        const end = Math.min(mm.x + mm.width, lx + lm.width);
        if (end > start) {
          seams.push({
            main_monitor_id: mainId,
            linked_monitor_id: linkedId,
            side: "bottom",
            start,
            end,
          });
        }
      }
    }
  }
  return seams;
}

/**
 * Returns true if placing Linked PC monitors at `remoteOrigin` causes any
 * Linked monitor to strictly overlap any Main monitor. Touching edges do not overlap.
 */
export function hasMonitorOverlap(
  mainMonitors: MonitorDisplay[],
  linkedMonitors: MonitorDisplay[],
  remoteOrigin: Point
): boolean {
  for (const mm of mainMonitors) {
    for (const lm of linkedMonitors) {
      const translated: ScreenRect = {
        x: remoteOrigin.x + lm.x,
        y: remoteOrigin.y + lm.y,
        width: lm.width,
        height: lm.height,
      };
      if (rectsStrictlyOverlap(mm, translated)) {
        return true;
      }
    }
  }
  return false;
}

export interface SnapResult {
  origin: Point;
  snapped: boolean;
  valid: boolean;
  overlaps: boolean;
  seams: Seam[];
  reason?: "overlap" | "no-seam";
}

/**
 * Snaps a candidate `remote_origin` within `maxSnapScreenPx` (default 24px)
 * screen distance so that at least one Linked monitor edge touches a Main
 * monitor edge with positive overlap and zero monitor overlaps.
 */
export function snapRemoteOrigin(params: {
  mainMonitors: MonitorDisplay[];
  linkedMonitors: MonitorDisplay[];
  candidateOrigin: Point;
  scale: number;
  maxSnapScreenPx?: number;
  alignSnapScreenPx?: number;
}): SnapResult {
  const {
    mainMonitors,
    linkedMonitors,
    candidateOrigin,
    scale,
    maxSnapScreenPx = 24,
    alignSnapScreenPx = 8,
  } = params;

  const safeScale = Math.max(scale, 1e-6);
  const touchThresholdPhys = maxSnapScreenPx / safeScale;
  const alignThresholdPhys = alignSnapScreenPx / safeScale;

  const rawX = Math.round(candidateOrigin.x);
  const rawY = Math.round(candidateOrigin.y);

  const xMap = new Map<number, boolean>();
  const yMap = new Map<number, boolean>();
  xMap.set(rawX, false);
  yMap.set(rawY, false);

  const addCand = (map: Map<number, boolean>, val: number, isAlign: boolean) => {
    const rounded = Math.round(val);
    const prev = map.get(rounded);
    if (prev === undefined || (!isAlign && prev)) {
      map.set(rounded, isAlign);
    }
  };

  for (const mm of mainMonitors) {
    for (const lm of linkedMonitors) {
      const touchX1 = mm.x - (lm.x + lm.width);
      const touchX2 = mm.x + mm.width - lm.x;
      if (Math.abs(touchX1 - rawX) <= touchThresholdPhys) {
        addCand(xMap, touchX1, false);
      }
      if (Math.abs(touchX2 - rawX) <= touchThresholdPhys) {
        addCand(xMap, touchX2, false);
      }

      const alignX1 = mm.x - lm.x;
      const alignX2 = mm.x + mm.width - (lm.x + lm.width);
      if (Math.abs(alignX1 - rawX) <= alignThresholdPhys) {
        addCand(xMap, alignX1, true);
      }
      if (Math.abs(alignX2 - rawX) <= alignThresholdPhys) {
        addCand(xMap, alignX2, true);
      }

      const touchY1 = mm.y - (lm.y + lm.height);
      const touchY2 = mm.y + mm.height - lm.y;
      if (Math.abs(touchY1 - rawY) <= touchThresholdPhys) {
        addCand(yMap, touchY1, false);
      }
      if (Math.abs(touchY2 - rawY) <= touchThresholdPhys) {
        addCand(yMap, touchY2, false);
      }

      const alignY1 = mm.y - lm.y;
      const alignY2 = mm.y + mm.height - (lm.y + lm.height);
      if (Math.abs(alignY1 - rawY) <= alignThresholdPhys) {
        addCand(yMap, alignY1, true);
      }
      if (Math.abs(alignY2 - rawY) <= alignThresholdPhys) {
        addCand(yMap, alignY2, true);
      }
    }
  }

  let best: {
    origin: Point;
    seams: Seam[];
    score: number;
  } | null = null;

  for (const [cx, isAlignX] of xMap.entries()) {
    for (const [cy, isAlignY] of yMap.entries()) {
      const distScreen = Math.hypot((cx - rawX) * safeScale, (cy - rawY) * safeScale);
      if (distScreen > maxSnapScreenPx + 1e-6) continue;

      const candidate = { x: cx, y: cy };
      if (hasMonitorOverlap(mainMonitors, linkedMonitors, candidate)) continue;
      const seams = computeSeams(mainMonitors, linkedMonitors, candidate);
      if (seams.length === 0) continue;

      const alignBonus = (isAlignX ? alignSnapScreenPx : 0) + (isAlignY ? alignSnapScreenPx : 0);
      const score = distScreen - alignBonus;
      if (!best || score < best.score) {
        best = { origin: candidate, seams, score };
      }
    }
  }

  if (best) {
    return {
      origin: best.origin,
      snapped: best.origin.x !== rawX || best.origin.y !== rawY,
      valid: true,
      overlaps: false,
      seams: best.seams,
    };
  }

  const rawPoint = { x: rawX, y: rawY };
  const overlaps = hasMonitorOverlap(mainMonitors, linkedMonitors, rawPoint);
  const seams = overlaps ? [] : computeSeams(mainMonitors, linkedMonitors, rawPoint);
  if (!overlaps && seams.length > 0) {
    return {
      origin: rawPoint,
      snapped: false,
      valid: true,
      overlaps: false,
      seams,
    };
  }

  return {
    origin: rawPoint,
    snapped: false,
    valid: false,
    overlaps,
    seams: [],
    reason: overlaps ? "overlap" : "no-seam",
  };
}

export function computePeerOrigin(
  localUnion: ScreenRect,
  peerUnion: ScreenRect,
  edge: EdgeSide,
  offsetPx: number
): Point {
  switch (edge) {
    case "right":
      return { x: localUnion.x + localUnion.width, y: localUnion.y + offsetPx };
    case "left":
      return { x: localUnion.x - peerUnion.width, y: localUnion.y + offsetPx };
    case "bottom":
      return { x: localUnion.x + offsetPx, y: localUnion.y + localUnion.height };
    case "top":
      return { x: localUnion.x + offsetPx, y: localUnion.y - peerUnion.height };
  }
}

/**
 * Computes a valid, non-overlapping, seam-forming `remote_origin` preset on
 * the requested side of Main PC (Left / Right / Top / Bottom).
 */
export function computePresetOrigin(
  mainMonitors: MonitorDisplay[],
  linkedMonitors: MonitorDisplay[],
  side: EdgeSide
): Point {
  const mainMons = normalizeMonitors(mainMonitors, undefined, "local");
  const linkedMons = normalizeMonitors(linkedMonitors, undefined, "peer");
  const mainUnion = unionRect(mainMons);
  const linkedUnion = unionRect(linkedMons);

  const fromUnion = (ux: number, uy: number): Point => ({
    x: Math.round(ux - linkedUnion.x),
    y: Math.round(uy - linkedUnion.y),
  });

  const isValid = (origin: Point) =>
    !hasMonitorOverlap(mainMons, linkedMons, origin) &&
    computeSeams(mainMons, linkedMons, origin).length > 0;

  const unionPos = computePeerOrigin(mainUnion, linkedUnion, side, 0);
  const defaultOrigin = fromUnion(unionPos.x, unionPos.y);
  if (isValid(defaultOrigin)) {
    return defaultOrigin;
  }

  const sortedMains = [...mainMons].sort((a, b) => {
    switch (side) {
      case "left":
        return a.x - b.x;
      case "right":
        return b.x + b.width - (a.x + a.width);
      case "top":
        return a.y - b.y;
      case "bottom":
        return b.y + b.height - (a.y + a.height);
    }
  });

  for (const mm of sortedMains) {
    if (side === "left" || side === "right") {
      const ux = side === "left" ? mm.x - linkedUnion.width : mm.x + mm.width;
      const candidatesY = [
        mm.y,
        mm.y + Math.round((mm.height - linkedUnion.height) / 2),
        mm.y + mm.height - linkedUnion.height,
      ];
      for (const uy of candidatesY) {
        const candidate = fromUnion(ux, uy);
        if (isValid(candidate)) return candidate;
      }
    } else {
      const uy = side === "top" ? mm.y - linkedUnion.height : mm.y + mm.height;
      const candidatesX = [
        mm.x,
        mm.x + Math.round((mm.width - linkedUnion.width) / 2),
        mm.x + mm.width - linkedUnion.width,
      ];
      for (const ux of candidatesX) {
        const candidate = fromUnion(ux, uy);
        if (isValid(candidate)) return candidate;
      }
    }
  }

  return defaultOrigin;
}

/**
 * Resolves `remote_origin` from explicit SPEC-24 `remote_origin`, migrating
 * from a SPEC-23 `TopologyLink` if absent, or falling back to a side preset.
 */
export function resolveRemoteOrigin(params: {
  mainMonitors: MonitorDisplay[];
  linkedMonitors: MonitorDisplay[];
  remoteOrigin?: Point | null;
  link?: Pick<TopologyLink, "from_edge" | "offset_x" | "offset_y"> | null;
  fallbackSide?: EdgeSide;
}): Point {
  const {
    mainMonitors,
    linkedMonitors,
    remoteOrigin,
    link,
    fallbackSide = "right",
  } = params;

  if (remoteOrigin && Number.isFinite(remoteOrigin.x) && Number.isFinite(remoteOrigin.y)) {
    return {
      x: Math.round(remoteOrigin.x),
      y: Math.round(remoteOrigin.y),
    };
  }

  const mainMons = normalizeMonitors(mainMonitors, undefined, "local");
  const linkedMons = normalizeMonitors(linkedMonitors, undefined, "peer");

  if (link) {
    const edge = link.from_edge;
    const isTopBottom = edge === "top" || edge === "bottom";
    const offsetPx = isTopBottom ? (link.offset_x ?? 0) : (link.offset_y ?? 0);
    const mainUnion = unionRect(mainMons);
    const linkedUnion = unionRect(linkedMons);
    const unionOrigin = computePeerOrigin(mainUnion, linkedUnion, edge, offsetPx);
    return {
      x: Math.round(unionOrigin.x - linkedUnion.x),
      y: Math.round(unionOrigin.y - linkedUnion.y),
    };
  }

  return computePresetOrigin(mainMons, linkedMons, fallbackSide);
}

export function primarySeamSide(seams: Seam[], fallbackSide: EdgeSide = "right"): EdgeSide {
  if (seams.length === 0) return fallbackSide;
  let best = seams[0];
  let bestLen = best.end - best.start;
  for (let i = 1; i < seams.length; i++) {
    const len = seams[i].end - seams[i].start;
    if (len > bestLen) {
      best = seams[i];
      bestLen = len;
    }
  }
  return best.side;
}

export function clampEdgeOffset(
  localUnion: ScreenRect,
  peerUnion: ScreenRect,
  edge: EdgeSide,
  offsetPx: number
): number {
  const isHorizontalEdge = edge === "left" || edge === "right";
  const localSpan = isHorizontalEdge ? localUnion.height : localUnion.width;
  const peerSpan = isHorizontalEdge ? peerUnion.height : peerUnion.width;
  const minOverlap = 64;
  const minOffset = peerSpan > minOverlap ? -(peerSpan - minOverlap) : -1000;
  const maxOffset = localSpan > minOverlap ? localSpan - minOverlap : 1000;
  return Math.round(Math.max(minOffset, Math.min(maxOffset, offsetPx)));
}

/**
 * Pure drawing helper: maps `Seam[]` in Main PC physical coordinates into
 * canvas-space rectangles aligned on each Main monitor's boundary edge.
 */
export function computeSeamCanvasRects(params: {
  seams: Seam[];
  localMonitors: PlacedMonitor[];
  viewport: CanvasViewport;
  thickness?: number;
}): SeamCanvasRect[] {
  const { seams, localMonitors, viewport, thickness = 6 } = params;
  const { scale, minX, minY, originX, originY } = viewport;
  const monMap = new Map<string, PlacedMonitor>();
  for (const mon of localMonitors) {
    monMap.set(mon.id, mon);
    if (mon.deviceName) monMap.set(mon.deviceName, mon);
  }

  const results: SeamCanvasRect[] = [];
  for (const seam of seams) {
    const mm = monMap.get(seam.main_monitor_id);
    if (!mm || seam.end <= seam.start) continue;

    if (seam.side === "left" || seam.side === "right") {
      const boundaryX =
        seam.side === "left" ? mm.physical.x : mm.physical.x + mm.physical.width;
      results.push({
        seam,
        monitor: mm.physical,
        orientation: "vertical",
        canvas: {
          left: originX + (boundaryX - minX) * scale - thickness / 2,
          top: originY + (seam.start - minY) * scale,
          width: thickness,
          height: (seam.end - seam.start) * scale,
        },
      });
    } else {
      const boundaryY =
        seam.side === "top" ? mm.physical.y : mm.physical.y + mm.physical.height;
      results.push({
        seam,
        monitor: mm.physical,
        orientation: "horizontal",
        canvas: {
          left: originX + (seam.start - minX) * scale,
          top: originY + (boundaryY - minY) * scale - thickness / 2,
          width: (seam.end - seam.start) * scale,
          height: thickness,
        },
      });
    }
  }
  return results;
}

export function computeCanvasLayout(params: {
  localNode: Pick<ComputerNode, "bounds" | "monitors">;
  peerNode: Pick<ComputerNode, "bounds" | "monitors"> | null;
  remoteOrigin?: Point | null;
  edge?: EdgeSide;
  offsetPx?: number;
  canvasWidth: number;
  canvasHeight: number;
  padding?: number;
  frozenViewport?: CanvasViewport | null;
}): CanvasLayoutResult {
  const {
    localNode,
    peerNode,
    remoteOrigin,
    edge = "right",
    offsetPx = 0,
    canvasWidth,
    canvasHeight,
    padding = 24,
    frozenViewport = null,
  } = params;

  const rawLocalMons = normalizeMonitors(localNode.monitors, localNode.bounds, "local");
  const localUnion = unionRect(rawLocalMons);

  const rawPeerMons = peerNode
    ? normalizeMonitors(peerNode.monitors, peerNode.bounds, "peer")
    : [];
  const rawPeerUnion = peerNode ? unionRect(rawPeerMons) : { x: 0, y: 0, width: 0, height: 0 };

  let effectiveOrigin: Point = { x: 0, y: 0 };
  if (peerNode) {
    if (remoteOrigin) {
      effectiveOrigin = {
        x: Math.round(remoteOrigin.x),
        y: Math.round(remoteOrigin.y),
      };
    } else {
      const unionOrigin = computePeerOrigin(localUnion, rawPeerUnion, edge, offsetPx);
      effectiveOrigin = {
        x: Math.round(unionOrigin.x - rawPeerUnion.x),
        y: Math.round(unionOrigin.y - rawPeerUnion.y),
      };
    }
  }

  const peerUnionPhysical: ScreenRect = peerNode
    ? {
        x: effectiveOrigin.x + rawPeerUnion.x,
        y: effectiveOrigin.y + rawPeerUnion.y,
        width: rawPeerUnion.width,
        height: rawPeerUnion.height,
      }
    : { x: 0, y: 0, width: 0, height: 0 };

  let viewport: CanvasViewport;
  if (frozenViewport) {
    viewport = frozenViewport;
  } else {
    const minX = peerNode ? Math.min(localUnion.x, peerUnionPhysical.x) : localUnion.x;
    const minY = peerNode ? Math.min(localUnion.y, peerUnionPhysical.y) : localUnion.y;
    const maxX = peerNode
      ? Math.max(localUnion.x + localUnion.width, peerUnionPhysical.x + peerUnionPhysical.width)
      : localUnion.x + localUnion.width;
    const maxY = peerNode
      ? Math.max(localUnion.y + localUnion.height, peerUnionPhysical.y + peerUnionPhysical.height)
      : localUnion.y + localUnion.height;

    const totalW = Math.max(1, maxX - minX);
    const totalH = Math.max(1, maxY - minY);
    const availW = Math.max(1, canvasWidth - padding * 2);
    const availH = Math.max(1, canvasHeight - padding * 2);
    const scale = Math.min(availW / totalW, availH / totalH);

    const originX = (canvasWidth - totalW * scale) / 2;
    const originY = (canvasHeight - totalH * scale) / 2;
    viewport = { scale, minX, minY, originX, originY };
  }

  const { scale, minX, minY, originX, originY } = viewport;

  const toCanvas = (r: ScreenRect): CanvasRect => ({
    left: originX + (r.x - minX) * scale,
    top: originY + (r.y - minY) * scale,
    width: r.width * scale,
    height: r.height * scale,
  });

  const localMonitors: PlacedMonitor[] = rawLocalMons.map((m) => {
    const physical: ScreenRect = { x: m.x, y: m.y, width: m.width, height: m.height };
    return {
      id: m.id,
      deviceName: m.device_name,
      isPrimary: m.is_primary,
      physical,
      canvas: toCanvas(physical),
    };
  });

  const peerMonitors: PlacedMonitor[] = peerNode
    ? rawPeerMons.map((m) => {
        const physical: ScreenRect = {
          x: effectiveOrigin.x + m.x,
          y: effectiveOrigin.y + m.y,
          width: m.width,
          height: m.height,
        };
        return {
          id: m.id,
          deviceName: m.device_name,
          isPrimary: m.is_primary,
          physical,
          canvas: toCanvas(physical),
        };
      })
    : [];

  const localUnionCanvas = toCanvas(localUnion);
  const peerUnionCanvas = peerNode
    ? toCanvas(peerUnionPhysical)
    : { left: 0, top: 0, width: 0, height: 0 };

  const seams: Seam[] = peerNode
    ? computeSeams(rawLocalMons, rawPeerMons, effectiveOrigin)
    : [];

  const seamRects = computeSeamCanvasRects({
    seams,
    localMonitors,
    viewport,
    thickness: 6,
  });

  const sharedEdgeSpans: SharedEdgeSpan[] = [];
  if (peerNode) {
    const localEdgeMons = localMonitors.filter((m) =>
      isEdgeMonitor(m.physical, localUnion, edge)
    );
    const peerEdgeSide = oppositeEdge(edge);
    const peerEdgeMons = peerMonitors.filter((m) =>
      isEdgeMonitor(m.physical, peerUnionPhysical, peerEdgeSide)
    );
    const isHorizEdge = edge === "left" || edge === "right";
    const rawSpans: Array<[number, number]> = [];
    for (const lm of localEdgeMons) {
      for (const pm of peerEdgeMons) {
        const start = isHorizEdge
          ? Math.max(lm.physical.y, pm.physical.y)
          : Math.max(lm.physical.x, pm.physical.x);
        const end = isHorizEdge
          ? Math.min(lm.physical.y + lm.physical.height, pm.physical.y + pm.physical.height)
          : Math.min(lm.physical.x + lm.physical.width, pm.physical.x + pm.physical.width);
        if (end > start) {
          rawSpans.push([start, end]);
        }
      }
    }

    const seamThickness = 6;
    for (const [physicalStart, physicalEnd] of mergeIntervals(rawSpans)) {
      const canvas: CanvasRect = isHorizEdge
        ? {
            left:
              edge === "left"
                ? localUnionCanvas.left - seamThickness / 2
                : localUnionCanvas.left + localUnionCanvas.width - seamThickness / 2,
            top: originY + (physicalStart - minY) * scale,
            width: seamThickness,
            height: (physicalEnd - physicalStart) * scale,
          }
        : {
            left: originX + (physicalStart - minX) * scale,
            top:
              edge === "top"
                ? localUnionCanvas.top - seamThickness / 2
                : localUnionCanvas.top + localUnionCanvas.height - seamThickness / 2,
            width: (physicalEnd - physicalStart) * scale,
            height: seamThickness,
          };
      sharedEdgeSpans.push({ physicalStart, physicalEnd, canvas });
    }
  }

  return {
    scale,
    viewport,
    remoteOrigin: effectiveOrigin,
    localUnionPhysical: localUnion,
    peerUnionPhysical,
    localUnionCanvas,
    peerUnionCanvas,
    localMonitors,
    peerMonitors,
    seams,
    seamRects,
    sharedEdgeSpans,
  };
}

/** `mm` when it can be the size of a screen of `px` pixels, turned if only that fits. */
function plausibleSize([w, h]: [number, number], px: [number, number]): [number, number] | null {
  if (![w, h].every((side) => side >= 100 && side <= 3000) || px[0] <= 0 || px[1] <= 0) {
    return null;
  }
  // The shape in millimetres within 10 % of the shape in pixels.
  const fits = ([a, b]: [number, number]) => Math.abs(a * px[1] - b * px[0]) * 10 <= b * px[0];
  if (fits([w, h])) return [w, h];
  return fits([h, w]) ? [h, w] : null;
}

/** A rectangle as position and size, `[x, y]` each. */
interface Area {
  at: number[];
  len: number[];
}

const AXES = [0, 1];

/** Length of the part both cover on `axis`; zero when they only meet there. */
const sharedLength = (a: Area, b: Area, axis: number) =>
  Math.min(a.at[axis] + a.len[axis], b.at[axis] + b.len[axis]) - Math.max(a.at[axis], b.at[axis]);

/** Whether one begins on `axis` where the other ends. */
const meets = (a: Area, b: Area, axis: number) =>
  a.at[axis] + a.len[axis] === b.at[axis] || b.at[axis] + b.len[axis] === a.at[axis];

const sharesEdge = (a: Area, b: Area) =>
  AXES.some((axis) => meets(a, b, axis) && sharedLength(a, b, 1 - axis) > 0);

const sharesCorner = (a: Area, b: Area) => AXES.every((axis) => meets(a, b, axis));

/** One PC's monitors in tenths of a millimetre; null when that cannot be done. */
function placeOnDesk(monitors: MonitorDisplay[]): MonitorDisplay[] | null {
  const px: Area[] = monitors.map((m) => ({ at: [m.x, m.y], len: [m.width, m.height] }));
  const sizes: number[][] = [];
  for (const m of monitors) {
    const mm = m.mm && plausibleSize(m.mm, [m.width, m.height]);
    if (!mm) return null;
    sizes.push([mm[0] * 10, mm[1] * 10]);
  }
  if (monitors.length === 0) return null;

  const desk: Array<Area | undefined> = monitors.map(() => undefined);
  const primary = Math.max(0, monitors.findIndex((m) => m.is_primary));
  desk[primary] = { at: [0, 0], len: sizes[primary] };
  const order = [primary];
  /** The first unplaced monitor that `from` touches in that way. */
  const touching = (from: number, how: (a: Area, b: Area) => boolean) =>
    px.findIndex((area, i) => !desk[i] && how(px[from], area));
  let head = 0;
  while (order.length < px.length) {
    // The next monitor and the one that places it.
    let from: number;
    let next: number;
    if (head < order.length) {
      from = order[head];
      next = touching(from, sharesEdge);
      if (next < 0) {
        head += 1;
        continue;
      }
    } else {
      const corner = order.find((i) => touching(i, sharesCorner) >= 0);
      if (corner === undefined) return null;
      from = corner;
      next = touching(from, sharesCorner);
    }

    const len = sizes[next];
    const n = px[next];
    const atCorner = !sharesEdge(px[from], n);
    const at = AXES.map((axis) => {
      // Against the edge of `other`, when the two meet on this axis.
      const against = (other: number): number | undefined => {
        const placed = desk[other]!;
        const o = px[other];
        if (o.at[axis] + o.len[axis] === n.at[axis]) return placed.at[axis] + placed.len[axis];
        if (n.at[axis] + n.len[axis] === o.at[axis]) return placed.at[axis] - len[axis];
        return undefined;
      };
      const neighbours = atCorner
        ? [from]
        : order.filter((other) => sharedLength(px[other], n, 1 - axis) > 0);
      for (const other of neighbours) {
        const edge = against(other);
        if (edge !== undefined) return edge;
      }
      const f = px[from];
      const placed = desk[from]!;
      // Twice the middle of the shared edge, in pixels.
      const mid2 = 2 * Math.max(f.at[axis], n.at[axis]) + sharedLength(f, n, axis);
      const num =
        (mid2 - 2 * f.at[axis]) * placed.len[axis] * n.len[axis] -
        (mid2 - 2 * n.at[axis]) * len[axis] * f.len[axis];
      const den = 2 * f.len[axis] * n.len[axis];
      return placed.at[axis] + Math.floor((2 * num + den) / (2 * den));
    });
    desk[next] = { at, len };
    order.push(next);
  }

  const placed = monitors.map((m, i) => {
    const { at, len } = desk[i]!;
    return { ...m, x: at[0], y: at[1], width: len[0], height: len[1] };
  });
  const overlap = placed.some((a, i) => placed.slice(i + 1).some((b) => rectsStrictlyOverlap(a, b)));
  return overlap ? null : placed;
}

/**
 * SPEC-40: the monitors of both PCs at their real size, in tenths of a millimetre, or
 * untouched in pixels. The twin of `layout` in `kvm/desk.rs`, which states the rules and
 * the rounding; the shared fixture holds both to the same numbers.
 */
export function deskLayout(
  main: MonitorDisplay[],
  linked: MonitorDisplay[]
): { unit: "px" | "desk"; main: MonitorDisplay[]; linked: MonitorDisplay[] } {
  const a = placeOnDesk(main);
  const b = placeOnDesk(linked);
  return a && b ? { unit: "desk", main: a, linked: b } : { unit: "px", main, linked };
}

/** The size of a monitor in millimetres, when it reports a believable one. */
export function sizeOf(m: MonitorDisplay): [number, number] | null {
  return m.mm ? plausibleSize(m.mm, [m.width, m.height]) : null;
}

/** Resolution in pixels, with the diagonal in inches (to the half) when the size is known. */
export function screenLabel(m: MonitorDisplay): string {
  const mm = sizeOf(m);
  const inches = mm ? ` · ${Math.round(Math.hypot(...mm) / 12.7) / 2}"` : "";
  return `${m.width}×${m.height}${inches}`;
}

/**
 * The rectangles to draw and the origin that lies between them: an origin is only ever used
 * with rectangles of its own unit. A desk origin without a desk layout is dropped.
 */
export function screensFor(
  main: MonitorDisplay[],
  linked: MonitorDisplay[],
  origin: Point | null,
  originUnit: "px" | "desk" = "px"
): ReturnType<typeof deskLayout> & { origin: Point | null } {
  if (origin && originUnit === "px") return { unit: "px", main, linked, origin };
  const desk = deskLayout(main, linked);
  return { ...desk, origin: desk.unit === "desk" ? origin : null };
}

/**
 * What each seam lets through of its main monitor's edge, `[from, to]` along it: the twin of
 * `open_edges` in `kvm/input_logic.rs`, in the layout's unit.
 */
function openRange(
  monitors: ScreenRect[],
  mon: ScreenRect,
  seam: Seam,
  seams: Seam[]
): [number, number] | null {
  const sideways = seam.side === "left" || seam.side === "right";
  const along = (r: ScreenRect): [number, number] =>
    sideways ? [r.y, r.y + r.height] : [r.x, r.x + r.width];
  const [first, last] = along(mon);
  const others = seams.filter(
    (o) => o.main_monitor_id === seam.main_monitor_id && o.side === seam.side
  );
  const before = others.filter((o) => o.start < seam.start).map((o) => o.end);
  const after = others.filter((o) => o.start > seam.start).map((o) => o.start);
  const low = before.length ? Math.floor((Math.max(...before) + seam.start) / 2) : first;
  const high = after.length ? Math.floor((seam.end + Math.min(...after)) / 2) : last;

  const continues = (o: ScreenRect) =>
    ({
      left: o.x + o.width === mon.x,
      right: o.x === mon.x + mon.width,
      top: o.y + o.height === mon.y,
      bottom: o.y === mon.y + mon.height,
    })[seam.side];
  const closed = monitors.filter(continues).map(along);
  closed.sort((a, b) => a[0] - b[0]);
  closed.push([high, high]);
  // The free part that holds most of the seam.
  let from = low;
  let held = 0;
  let open: [number, number] | null = null;
  for (const [a, b] of closed) {
    const to = Math.min(a, high);
    const length = Math.min(to, seam.end) - Math.max(from, seam.start);
    if (length > held) {
      held = length;
      open = [from, to];
    }
    from = Math.max(from, b);
  }
  return open;
}

/**
 * Where the corner dead zone is drawn: at the ends of a seam, or, on a desk layout, at the
 * ends of the open edge that are corners of the monitor.
 */
export function deadzoneMarks(params: {
  layout: CanvasLayoutResult;
  /** The main monitors in pixels, in the order of the layout's. */
  pixels: MonitorDisplay[];
  unit: "px" | "desk";
  deadzonePx: number;
}): CanvasRect[] {
  const { layout, pixels, unit, deadzonePx } = params;
  if (deadzonePx <= 0) return [];
  const { scale, minX, minY, originX, originY } = layout.viewport;
  const monitors = layout.localMonitors.map((m) => m.physical);

  return layout.seamRects.flatMap((item) => {
    const sideways = item.orientation === "vertical";
    const index = monitors.indexOf(item.monitor);
    const mon = item.monitor;
    const [first, len, pixelLen] = sideways
      ? [mon.y, mon.height, pixels[index].height]
      : [mon.x, mon.width, pixels[index].width];
    const open = unit === "desk" ? openRange(monitors, mon, item.seam, layout.seams) : null;
    const [low, high] = open ?? [item.seam.start, item.seam.end];
    // The dead zone is in the monitor's pixels; drawn at least 4 and at most 24 canvas px.
    const drawn = Math.min(24, Math.max(4, Math.round((deadzonePx * len * scale) / pixelLen)));
    const size = Math.min(drawn, ((high - low) * scale) / 2);

    const at = (pos: number): CanvasRect =>
      sideways
        ? {
            left: item.canvas.left,
            top: originY + (pos - minY) * scale,
            width: item.canvas.width,
            height: size,
          }
        : {
            left: originX + (pos - minX) * scale,
            top: item.canvas.top,
            width: size,
            height: item.canvas.height,
          };
    const marks: CanvasRect[] = [];
    if (!open || low === first) marks.push(at(low));
    if (!open || high === first + len) marks.push(at(high - size / scale));
    return marks;
  });
}
