import { describe, expect, it } from "vitest";
import { naturalCmp } from "./sort";

/** The straightforward version `naturalCmp` replaced: it defines the order. */
function reference(a: string, b: string): number {
  const isDigit = (c: string) => c >= "0" && c <= "9";
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    const x = a[i];
    const y = b[j];
    if (isDigit(x) && isDigit(y)) {
      let ei = i;
      while (ei < a.length && isDigit(a[ei])) ei++;
      let ej = j;
      while (ej < b.length && isDigit(b[ej])) ej++;
      const na = a.slice(i, ei);
      const nb = b.slice(j, ej);
      const ta = na.replace(/^0+/, "");
      const tb = nb.replace(/^0+/, "");
      if (ta.length !== tb.length) return ta.length - tb.length;
      if (ta !== tb) return ta < tb ? -1 : 1;
      if (na.length !== nb.length) return na.length - nb.length;
      i = ei;
      j = ej;
    } else {
      const lx = x.toLowerCase();
      const ly = y.toLowerCase();
      if (lx !== ly) return lx < ly ? -1 : 1;
      i++;
      j++;
    }
  }
  if (i < a.length) return 1;
  if (j < b.length) return -1;
  return a < b ? -1 : a > b ? 1 : 0;
}

/** Parts that meet every branch: digits and leading zeros, long numbers, the ASCII characters
 *  next to the letters, letters whose lower case is ASCII (Kelvin) or two units long (İ),
 *  surrogate pairs and digits that are not ASCII. */
const PARTS = [
  "", "0", "00", "1", "2", "9", "10", "007", "12345678901234567890", "12345678901234567891",
  "a", "A", "b", "B", "k", "K", "z", "Z", "@", "[", "`", "{", "_", "-", ".", " ", "(", "~", "\u007f",
  "č", "Č", "š", "Ž", "ß", "ẞ", "é", "É", "é", "Σ", "σ", "ς", "İ", "i", "I", "ı", "K",
  "😀", "𐐀", "𐐨", "\ud800", "١", "２", "Ａ", "ａ", "中",
];

describe("naturalCmp", () => {
  it("orders every pair of short names as the straightforward version does", () => {
    const names = PARTS.flatMap((p) => ["", "a", "A1", "file0"].map((head) => head + p));
    const wrong: string[] = [];
    for (const a of names) for (const b of names) {
      if (Math.sign(naturalCmp(a, b)) !== Math.sign(reference(a, b))) wrong.push(JSON.stringify([a, b]));
    }
    expect(wrong).toEqual([]);
  });

  it("orders random longer names as the straightforward version does", () => {
    let seed = 1;
    const next = (n: number) => {
      seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
      return (seed >>> 8) % n;
    };
    // Few parts per name pool, so that names often share long beginnings.
    const name = (pool: string[]) => Array.from({ length: next(7) }, () => pool[next(pool.length)]).join("");
    const wrong: string[] = [];
    for (let round = 0; round < 60_000; round++) {
      const pool = Array.from({ length: 5 }, () => PARTS[next(PARTS.length)]);
      const a = name(pool);
      const b = name(pool);
      if (Math.sign(naturalCmp(a, b)) !== Math.sign(reference(a, b))) wrong.push(JSON.stringify([a, b]));
    }
    expect(wrong).toEqual([]);
  });
});
