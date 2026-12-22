// Hexagonal (six-sided) finger-jointed box: six identical walls and a hexagonal
// bottom, with an optional fitted hexagonal lid. Geometry uses the same edge
// patterns as the rectangular box: F edges own the corners and start/end with a
// tab, f edges are their complement (recessed by the sheet thickness).
import { fingerCount, fingerPanel, type EdgeType, type Panel } from "./boxMaker";
import { t as tr } from "./i18n";
import type { Pt } from "./types";

export interface HexParams {
  /** distance between opposite walls, mm ("across flats") */
  across: number;
  /** box height, mm */
  height: number;
  /** true: sizes are inside dimensions; false: outside */
  inside: boolean;
  /** material thickness, mm */
  thickness: number;
  /** target finger width, mm */
  finger: number;
  /** laser kerf, mm (applied as an outline offset of kerf/2) */
  kerf: number;
  /** fitted lid (with one, one hexagonal panel extra) */
  closedTop: boolean;
  /** gap between laid-out panels, mm */
  spacing: number;
}

export const DEFAULT_HEX: HexParams = {
  across: 120, height: 80, inside: false, thickness: 3, finger: 10, kerf: 0.15, closedTop: false, spacing: 6,
};

export interface HexResult {
  panels: Panel[];
  outer: { across: number; corners: number; height: number };
  inner: { across: number; height: number };
  warnings: string[];
}

const SQRT3 = Math.sqrt(3);

/** Regular flat-top hexagon of side `side` with matching fingers on all six edges (F edges). */
function hexagonPanel(side: number, t: number, finger: number): Pt[] {
  const a = (side * SQRT3) / 2; // apothem; the panel is 2*side wide and 2*a tall
  const verts: Pt[] = [
    { x: -side / 2, y: -a }, { x: side / 2, y: -a }, { x: side, y: 0 },
    { x: side / 2, y: a }, { x: -side / 2, y: a }, { x: -side, y: 0 },
  ];
  const n = fingerCount(side, finger, t);
  const off = Array.from({ length: n }, (_, k) => (k % 2 === 0 ? 0 : t)); // F edge: tab, gap, tab, ...
  const pts: Pt[] = [];
  const push = (p: Pt) => {
    const l = pts[pts.length - 1];
    if (!l || Math.hypot(l.x - p.x, l.y - p.y) > 1e-9) pts.push(p);
  };
  for (let e = 0; e < 6; e++) {
    const A = verts[e], B = verts[(e + 1) % 6];
    const dx = (B.x - A.x) / side, dy = (B.y - A.y) / side;
    const nx = -dy, ny = dx; // inward normal for clockwise order in screen coords (y down)
    const startS = off[n - 1], endS = side - off[0];
    for (let k = 0; k < n; k++) {
      const s0 = k === 0 ? startS : (side * k) / n;
      const s1 = k === n - 1 ? endS : (side * (k + 1)) / n;
      for (const s of [s0, s1]) push({ x: A.x + dx * s + nx * off[k] + side, y: A.y + dy * s + ny * off[k] + a });
    }
  }
  if (pts.length > 1 && Math.hypot(pts[0].x - pts[pts.length - 1].x, pts[0].y - pts[pts.length - 1].y) < 1e-9) pts.pop();
  return pts;
}

export function makeHexBox(p: HexParams): HexResult {
  const t = p.thickness;
  const warnings: string[] = [];
  const fitted = p.closedTop;
  const across = p.inside ? p.across + 2 * t : p.across;
  const side = across / SQRT3;
  const height = p.inside ? p.height + t + (fitted ? t : 0) : p.height;
  if (side < 4 * t || height < 4 * t) warnings.push(tr("The box is very small for this material thickness."));
  if (p.finger < 2 * t) warnings.push(tr("Fingers narrower than twice the thickness are fragile."));

  const panels: Panel[] = [];
  const hexW = 2 * side, hexH = SQRT3 * side;
  panels.push({ name: tr("Bottom||box panel"), w: hexW, h: hexH, paths: [{ closed: true, pts: hexagonPanel(side, t, p.finger) }] });
  if (fitted) panels.push({ name: tr("Lid"), w: hexW, h: hexH, paths: [{ closed: true, pts: hexagonPanel(side, t, p.finger) }] });
  // Walls are drawn from outside: all six are identical, each with a tab edge (F) on
  // the right and a gap edge (f) on the left, so around the ring every tab meets a gap.
  const top: EdgeType = fitted ? "f" : "E";
  for (let i = 0; i < 6; i++) {
    panels.push({ name: tr("Wall {n}", { n: i + 1 }), w: side, h: height, paths: [{ closed: true, pts: fingerPanel(side, height, [top, "F", "f", "f"], t, p.finger) }] });
  }
  return {
    panels,
    outer: { across, corners: 2 * side, height },
    inner: { across: across - 2 * t, height: height - t - (fitted ? t : 0) },
    warnings,
  };
}
