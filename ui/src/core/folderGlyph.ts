// Geometry of the filled folder icon in whole device pixels.
//
// The folder is designed on a 16-unit grid. Drawn as a 16-unit viewBox scaled to the icon's size, every
// edge lands on a fraction of a device pixel at 125 %, 150 % and so on (1.5 device px per unit at 150 %:
// an edge at x = 1 is at 1.5 px) and the icon is blurred. Here the viewBox is the icon's size in device
// pixels, 1:1, and every straight edge and corner radius is a whole number of device pixels.
//
// A special folder (src, .git, docs…) carries the glyph of its Catppuccin icon pressed into the
// front, in a darker shade of the folder colour, as Finder does: always the same share of the
// front, centred in it, with strokes a whole number of device pixels wide.

/** The glyph's bounding box in its own 16-unit space, strokes not included. */
export interface EmblemBox {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface FolderGeometry {
  /** Side of the icon in device pixels (the viewBox is `0 0 size size`). */
  size: number;
  back: string;
  front: string;
  /** The light line along the top of the front. */
  line: { y: number; x1: number; x2: number };
  /** Outer edges of the folder. */
  body: { left: number; right: number; top: number; bottom: number };
  /** The front's top edge: the front spans `frontTop`…`body.bottom`. */
  frontTop: number;
}

export interface EmblemPlacement {
  /** SVG transform from the glyph's 16-unit space into the icon. */
  transform: string;
  /** Device pixels per glyph unit. */
  scale: number;
  /** Stroke width in device pixels (a whole number) … */
  strokePx: number;
  /** … and in glyph units, for the `stroke-width` inside the transform. */
  stroke: number;
}

/** Where the glyph may go: this share of the front's width and height, strokes included. */
const EMBLEM_W = 0.62;
const EMBLEM_H = 0.74;

/** Folder geometry for an icon of `size` device pixels. */
export function folderGeometry(size: number): FolderGeometry {
  const n = Math.max(8, Math.round(size));
  const u = n / 16;
  const r = (v: number) => Math.round(v * u);
  // Outer edges: outwards, so the folder keeps the width the 16-unit art has at this size.
  const left = Math.floor(1 * u);
  const right = Math.ceil(15 * u);
  const top = Math.floor(2 * u);
  const bottom = Math.ceil(14 * u);
  const rad = Math.max(1, Math.round(1.5 * u));
  const shoulder = Math.max(top + 1, r(4));
  const frontTop = Math.max(shoulder + 1, r(5.5));
  const tabEnd = r(6.2);
  const slopeEnd = Math.max(tabEnd + 1, r(8.2));
  const a = (px: number, py: number) => `A${rad} ${rad} 0 0 1 ${px} ${py}`;
  const back = [
    `M${left} ${top + rad}`, a(left + rad, top), `H${tabEnd}`, `L${slopeEnd} ${shoulder}`,
    `H${right - rad}`, a(right, shoulder + rad), `V${bottom - rad}`, a(right - rad, bottom),
    `H${left + rad}`, a(left, bottom - rad), "Z",
  ].join("");
  const front = [
    `M${left} ${frontTop + rad}`, a(left + rad, frontTop), `H${right - rad}`, a(right, frontTop + rad),
    `V${bottom - rad}`, a(right - rad, bottom), `H${left + rad}`, a(left, bottom - rad), "Z",
  ].join("");
  return {
    size: n,
    back,
    front,
    line: { y: frontTop + 0.5, x1: left + rad, x2: right - rad },
    body: { left, right, top, bottom },
    frontTop,
  };
}

/** Stroke width of the pressed-in glyph in device pixels: one pixel up to 32 px icons (two pixels
 *  at 24 px already closed up the globe and the GitHub cat), then one more per 22 px. */
export const emblemStrokePx = (size: number): number => Math.max(1, Math.round(size / 22));

/** Places a glyph with bounding box `box` centred in the front of the folder `g`. */
export function emblemPlacement(g: FolderGeometry, box: EmblemBox): EmblemPlacement {
  const strokePx = emblemStrokePx(g.size);
  const frontW = g.body.right - g.body.left;
  const frontH = g.body.bottom - g.frontTop;
  const w = Math.max(box.width, 0.5);
  const h = Math.max(box.height, 0.5);
  const round = (v: number) => Math.round(v * 1000) / 1000;
  const scale = round(Math.max(0.1, Math.min((frontW * EMBLEM_W - strokePx) / w, (frontH * EMBLEM_H - strokePx) / h)));
  const cx = (g.body.left + g.body.right) / 2;
  const cy = (g.frontTop + g.body.bottom) / 2;
  const tx = round(cx - (box.x + w / 2) * scale);
  const ty = round(cy - (box.y + h / 2) * scale);
  return { transform: `translate(${tx} ${ty}) scale(${scale})`, scale, strokePx, stroke: round(strokePx / scale) };
}
