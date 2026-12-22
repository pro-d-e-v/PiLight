// Box Maker geometry checks: npm run test-box
import { DEFAULT_BOX, makeBox, type Panel } from "../src/lib/boxMaker";
import { DEFAULT_HEX, makeHexBox } from "../src/lib/hexBox";

let bad = 0, n = 0;
const ok = (c: boolean, what: string) => { n++; if (!c) { bad++; console.log("FAIL " + what); } };
const near = (a: number, b: number, eps = 1e-6) => Math.abs(a - b) <= eps;

function checkPanel(p: Panel, what: string) {
  ok(p.paths.length >= 1, what + ": has an outline");
  const pts = p.paths[0].pts;
  ok(p.paths[0].closed, what + ": closed");
  ok(pts.every((q) => Number.isFinite(q.x) && Number.isFinite(q.y)), what + ": finite points");
  const xs = pts.map((q) => q.x), ys = pts.map((q) => q.y);
  ok(Math.min(...xs) >= -1e-6 && Math.max(...xs) <= p.w + 1e-6, what + ": inside width " + p.w);
  ok(Math.min(...ys) >= -1e-6 && Math.max(...ys) <= p.h + 1e-6, what + ": inside height " + p.h);
  ok(Math.min(...xs) <= 1e-6 && Math.max(...xs) >= p.w - 1e-6, what + ": reaches both sides");
  ok(Math.min(...ys) <= 1e-6 && Math.max(...ys) >= p.h - 0.35, what + ": reaches top/bottom");
  for (let i = 1; i < pts.length; i++) {
    if (Math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y) < 1e-9) { ok(false, what + ": no repeated points"); break; }
  }
}

// Rectangular box still works
const box = makeBox(DEFAULT_BOX);
ok(box.panels.length === 5, "default box: 5 panels");
box.panels.forEach((pn, i) => checkPanel(pn, "box panel " + i));

// Hex box: open top = hex bottom + 6 identical walls
const side = DEFAULT_HEX.across / Math.sqrt(3);
const hex = makeHexBox(DEFAULT_HEX);
ok(hex.panels.length === 7, "open hex: 7 panels (bottom + 6 walls)");
ok(near(hex.panels[0].w, 2 * side) && near(hex.panels[0].h, DEFAULT_HEX.across), "hex bottom is 2s wide (across corners) by across flats");
hex.panels.forEach((pn, i) => checkPanel(pn, "hex panel " + i));
ok(hex.panels.slice(1).every((pn) => near(pn.w, side) && near(pn.h, DEFAULT_HEX.height)), "six walls are side x height");
const wall0 = JSON.stringify(hex.panels[1].paths[0].pts);
ok(hex.panels.slice(1).every((pn) => JSON.stringify(pn.paths[0].pts) === wall0), "all six walls are identical");
ok(near(hex.outer.across, DEFAULT_HEX.across) && near(hex.outer.corners, 2 * side), "outer across flats and corners");
ok(near(hex.inner.across, DEFAULT_HEX.across - 2 * DEFAULT_HEX.thickness), "inside across flats");

// Hex box: fitted lid and inside dimensions round-trip
const h2 = makeHexBox({ ...DEFAULT_HEX, across: 100, height: 50, inside: true, closedTop: true });
ok(h2.panels.length === 8, "closed hex: 8 panels (bottom + 6 walls + lid)");
ok(near(h2.outer.across, 106) && near(h2.outer.height, 56), "inside sizes add 2t (height 2t with lid)");
ok(near(h2.inner.across, 100) && near(h2.inner.height, 50), "inside sizes come back");
ok(h2.panels[0].name !== h2.panels[1].name && h2.panels[2].name !== h2.panels[3].name, "panels have distinct names");
const honey = makeHexBox({ ...DEFAULT_HEX, thickness: 3, finger: 2 });
ok(honey.warnings.some((w) => w.includes("fragile")), "thin fingers warn");

console.log(`${n - bad}/${n} checks passed`);
if (bad) process.exit(1);
