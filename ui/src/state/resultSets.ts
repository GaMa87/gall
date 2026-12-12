// Registry of result sets. Kept in the window and in localStorage, so a set tab that comes
// back with the session still has its items; paths that no longer exist drop out when the
// set is listed (the backend leaves missing ones out).
import { parent as parentOf } from "../core/path";
import { combine, type LiveQuery, type ResultSet, type SetOp, uniquePaths } from "../core/resultSet";

const STORAGE_KEY = "gall.resultSets.v1";
const MAX_SETS = 50;

const sets = new Map<string, ResultSet>();
const subs = new Set<() => void>();
let loaded = false;
let version = 0;

function load() {
  if (loaded) return;
  loaded = true;
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(STORAGE_KEY);
    if (!raw) return;
    for (const s of JSON.parse(raw) as ResultSet[]) {
      if (s && typeof s.id === "string" && Array.isArray(s.paths)) sets.set(s.id, s);
    }
  } catch {
    // A damaged store is the same as none.
  }
}

function changed() {
  version++;
  try {
    const newest = [...sets.values()].sort((a, b) => b.createdAt - a.createdAt).slice(0, MAX_SETS);
    for (const id of [...sets.keys()]) if (!newest.some((s) => s.id === id)) sets.delete(id);
    if (typeof localStorage !== "undefined") localStorage.setItem(STORAGE_KEY, JSON.stringify(newest));
  } catch {
    // Storage full or unavailable: the set still lives in this window.
  }
  for (const f of [...subs]) f();
}

export const setsVersion = () => version;

export function subscribeSets(cb: () => void): () => void {
  subs.add(cb);
  return () => { subs.delete(cb); };
}

export function getSet(id: string): ResultSet | undefined {
  load();
  return sets.get(id);
}

export function allSets(): ResultSet[] {
  load();
  return [...sets.values()].sort((a, b) => b.createdAt - a.createdAt);
}

let seq = 0;
export function createSet(name: string, paths: readonly string[], extra: Partial<Pick<ResultSet, "live" | "notes">> = {}): ResultSet {
  load();
  const set: ResultSet = {
    id: `${Date.now().toString(36)}${(seq++).toString(36)}`,
    name,
    paths: uniquePaths(paths),
    createdAt: Date.now(),
    ...extra,
  };
  sets.set(set.id, set);
  changed();
  return set;
}

export function updateSet(id: string, patch: Partial<Omit<ResultSet, "id">>) {
  const s = getSet(id);
  if (!s) return;
  sets.set(id, { ...s, ...patch, paths: patch.paths ? uniquePaths(patch.paths) : s.paths });
  changed();
}

export function addToSet(id: string, paths: readonly string[]) {
  const s = getSet(id);
  if (s) updateSet(id, { paths: [...s.paths, ...paths] });
}

export function removeFromSet(id: string, paths: readonly string[]) {
  const s = getSet(id);
  if (!s) return;
  const drop = new Set(paths);
  updateSet(id, { paths: s.paths.filter((p) => !drop.has(p)) });
}

/** Where `p` went when files moved: itself, or a folder above it (then the rest of the path stays). */
function movedTo(p: string, map: ReadonlyMap<string, string>): string {
  let cur = p;
  for (;;) {
    const to = map.get(cur);
    if (to !== undefined) return to + p.slice(cur.length);
    const up = parentOf(cur);
    if (!up || up === cur) return p;
    cur = up;
  }
}

/** After files moved or were renamed: the set follows them. */
export function renamePaths(map: ReadonlyMap<string, string>) {
  if (!map.size) return;
  let any = false;
  for (const s of sets.values()) {
    const next = s.paths.map((p) => movedTo(p, map));
    if (next.every((p, i) => p === s.paths[i])) continue;
    const notes = s.notes && Object.fromEntries(Object.entries(s.notes).map(([k, v]) => [movedTo(k, map), v]));
    sets.set(s.id, { ...s, paths: uniquePaths(next), ...(notes ? { notes } : {}) });
    any = true;
  }
  if (any) changed();
}

/** Starts following moves reported by the backend (batched: a big move reports every file). */
export function followMoves(listen: (cb: (p: { from: string; to: string }) => void) => Promise<() => void>): () => void {
  let pending = new Map<string, string>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const off = listen((m) => {
    pending.set(m.from, m.to);
    clearTimeout(timer);
    timer = setTimeout(() => {
      const batch = pending;
      pending = new Map();
      renamePaths(batch);
    }, 150);
  });
  return () => { clearTimeout(timer); void off.then((f) => f()); };
}

export function deleteSet(id: string) {
  if (sets.delete(id)) changed();
}

/** A new set from two others (union, intersection, difference). */
export function combineSets(op: SetOp, aId: string, bId: string, name: string): ResultSet | null {
  const a = getSet(aId);
  const b = getSet(bId);
  if (!a || !b) return null;
  return createSet(name, combine(op, a.paths, b.paths));
}

export type { LiveQuery };
