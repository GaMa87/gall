// Mirror of crates/gall-core/src/view/sort.rs — keep the two in sync.
import type { FileEntry, SortKey } from "../api/types";

export interface SortSpec {
  key: SortKey;
  descending: boolean;
  foldersOnTop: boolean;
  foldersByName: boolean;
}

/** ASCII digits only, by UTF-16 code unit. */
const isDigit = (c: number) => c >= 48 && c <= 57;
/** The lower case of an ASCII code unit. */
const lowerAscii = (c: number) => (c >= 65 && c <= 90 ? c + 32 : c);

/** Natural, case-insensitive comparison: "file2" < "file10". Only the sign of the result counts.
 *  A big folder calls this about a million times on the UI thread, so it works on code units and
 *  creates no strings while both characters are ASCII. */
export function naturalCmp(a: string, b: string): number {
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    const x = a.charCodeAt(i);
    const y = b.charCodeAt(j);
    if (isDigit(x) && isDigit(y)) {
      let ei = i + 1;
      while (ei < a.length && isDigit(a.charCodeAt(ei))) ei++;
      let ej = j + 1;
      while (ej < b.length && isDigit(b.charCodeAt(ej))) ej++;
      // Without leading zeros the longer number is the larger one.
      let si = i;
      while (si < ei && a.charCodeAt(si) === 48) si++;
      let sj = j;
      while (sj < ej && b.charCodeAt(sj) === 48) sj++;
      const digits = ei - si - (ej - sj);
      if (digits !== 0) return digits;
      for (let k = 0; k < ei - si; k++) {
        const d = a.charCodeAt(si + k) - b.charCodeAt(sj + k);
        if (d !== 0) return d;
      }
      // The same value: the one with fewer leading zeros first.
      const zeros = ei - i - (ej - j);
      if (zeros !== 0) return zeros;
      i = ei;
      j = ej;
    } else {
      if (x !== y) {
        if (x < 128 && y < 128) {
          const d = lowerAscii(x) - lowerAscii(y);
          if (d !== 0) return d;
        } else {
          const lx = a[i].toLowerCase();
          const ly = b[j].toLowerCase();
          if (lx !== ly) return lx < ly ? -1 : 1;
        }
      }
      i++;
      j++;
    }
  }
  if (i < a.length) return 1;
  if (j < b.length) return -1;
  return a < b ? -1 : a > b ? 1 : 0;
}

const num = (v: number | null) => v ?? -Infinity;

function byKey(a: FileEntry, b: FileEntry, key: SortKey): number {
  const n = () => naturalCmp(a.name, b.name);
  switch (key) {
    case "name":
      return n();
    case "ext":
      return a.ext < b.ext ? -1 : a.ext > b.ext ? 1 : n();
    case "modified":
      return num(a.modified) - num(b.modified) || n();
    case "created":
      return num(a.created) - num(b.created) || n();
    case "size":
      return a.size - b.size || n();
  }
}

/** Calculated total size of a folder, when known (UI only: the Rust mirror has none). */
export type DirSizeOf = (path: string) => number | undefined;

export function compare(a: FileEntry, b: FileEntry, s: SortSpec, dirSize?: DirSizeOf): number {
  if (s.foldersOnTop && a.isDir !== b.isDir) return a.isDir ? -1 : 1;
  const bothDirs = a.isDir && b.isDir;
  // Folders sort by size once their sizes are calculated (unknown ones first, by name).
  if (bothDirs && s.key === "size" && !s.foldersByName && dirSize) {
    const x = dirSize(a.path) ?? -1, y = dirSize(b.path) ?? -1;
    const o = x - y || naturalCmp(a.name, b.name);
    return s.descending ? -o : o;
  }
  const key: SortKey = bothDirs && (s.foldersByName || s.key === "size") ? "name" : s.key;
  const o = byKey(a, b, key);
  return s.descending && !(bothDirs && s.foldersByName) ? -o : o;
}

export function sortEntries(v: FileEntry[], s: SortSpec, dirSize?: DirSizeOf): FileEntry[] {
  return [...v].sort((a, b) => compare(a, b, s, dirSize));
}
