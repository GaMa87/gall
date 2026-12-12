import { describe, expect, it } from "vitest";
import { emblemPlacement, emblemStrokePx, folderGeometry } from "./folderGlyph";

// Icon sizes in device pixels: 16 px at 100 %, 20 at 125 %, 24 at 150 %, 28 at 175 %, 32 at 200 %, 48 at 300 %.
const SIZES = [16, 18, 20, 22, 24, 28, 32, 40, 48];

/** The x/y numbers of a path made of M, H, V, L and A commands, without the arc radii and flags. */
function coordinates(d: string): number[] {
  const out: number[] = [];
  for (const m of d.matchAll(/([MHVLAZ])([^MHVLAZ]*)/g)) {
    const n = m[2].trim().split(/[\s,]+/).filter(Boolean).map(Number);
    if (m[1] === "A") out.push(n[0], n[5], n[6]); // radius and end point (rotation and flags are not positions)
    else out.push(...n);
  }
  return out;
}

/** The emblem's drawn box in device pixels, strokes included. */
function drawn(size: number, box: { x: number; y: number; width: number; height: number }) {
  const g = folderGeometry(size);
  const p = emblemPlacement(g, box);
  const m = /translate\((-?[\d.]+) (-?[\d.]+)\) scale\(([\d.]+)\)/.exec(p.transform)!;
  const [tx, ty, k] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const half = p.strokePx / 2;
  return { g, p, left: tx + box.x * k - half, right: tx + (box.x + box.width) * k + half, top: ty + box.y * k - half, bottom: ty + (box.y + box.height) * k + half };
}

describe("folder glyph geometry", () => {
  it.each(SIZES)("every edge and corner of the %i px folder is on a whole device pixel", (size) => {
    const g = folderGeometry(size);
    expect(g.size).toBe(size);
    for (const part of [g.back, g.front]) {
      const nums = coordinates(part);
      expect(nums.length).toBeGreaterThan(10);
      for (const v of nums) expect(Number.isInteger(v), `${size}: ${part} has ${v}`).toBe(true);
    }
    // The highlight line is centred on a whole pixel: its 1 px stroke covers one row exactly.
    expect(g.line.y % 1).toBe(0.5);
    expect(g.frontTop).toBeGreaterThan(g.body.top);
  });

  it("matches the 16-unit art at 100 %", () => {
    const g = folderGeometry(16);
    expect(g.body).toEqual({ left: 1, right: 15, top: 2, bottom: 14 });
    expect(g.frontTop).toBe(6);
  });

  it.each(SIZES)("at %i px a glyph is centred in the front and stays inside it", (size) => {
    // The bottom-right quarter most Catppuccin glyphs use, and a wide and a tall one.
    for (const box of [{ x: 7.5, y: 7.5, width: 8, height: 8 }, { x: 7, y: 9, width: 8.5, height: 4 }, { x: 9, y: 7, width: 3, height: 8.5 }]) {
      const { g, left, right, top, bottom } = drawn(size, box);
      expect(left).toBeGreaterThanOrEqual(g.body.left);
      expect(right).toBeLessThanOrEqual(g.body.right);
      expect(top).toBeGreaterThanOrEqual(g.frontTop);
      expect(bottom).toBeLessThanOrEqual(g.body.bottom);
      expect(Math.abs((left + right) / 2 - (g.body.left + g.body.right) / 2)).toBeLessThan(0.02);
      expect(Math.abs((top + bottom) / 2 - (g.frontTop + g.body.bottom) / 2)).toBeLessThan(0.02);
    }
  });

  it("keeps the glyph the same share of the folder at every scale", () => {
    const share = SIZES.map((size) => { const { left, right } = drawn(size, { x: 7.5, y: 7.5, width: 8, height: 8 }); return (right - left) / size; });
    for (const s of share) expect(s).toBeGreaterThan(0.34);
    expect(Math.max(...share) - Math.min(...share)).toBeLessThan(0.08);
  });

  it("draws the glyph's strokes a whole number of device pixels wide", () => {
    expect([16, 20, 24, 28, 32, 44, 48, 72].map(emblemStrokePx)).toEqual([1, 1, 1, 1, 1, 2, 2, 3]);
    const { p } = drawn(24, { x: 7.5, y: 7.5, width: 8, height: 8 });
    expect(p.stroke * p.scale).toBeCloseTo(p.strokePx, 1);
  });
});
