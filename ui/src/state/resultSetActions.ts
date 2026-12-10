// Commands on result sets: send search results into one, open it as a tab, combine, export.
import { api, events } from "../api/ipc";
import { tt } from "../i18n";
import { type LiveQuery, type SetOp, setPath, toPathList, toScript } from "../core/resultSet";
import * as A from "./actions";
import { combineSets, createSet, getSet, removeFromSet, updateSet } from "./resultSets";

/** Opens a set in a new tab of browser `b` (default: the active one). */
export function openSet(id: string, b = A.activeBrowser()) {
  A.openOverlay(null);
  A.sessionCmd({ op: "newTab", b, path: setPath(id), activate: true });
  A.focusBrowser(b);
}

/** Puts found files into a new set and shows it. Returns the set's id. */
export function sendToSet(name: string, paths: readonly string[], extra: { live?: LiveQuery; notes?: Record<string, string> } = {}): string | null {
  if (!paths.length) {
    A.notify(tt("Nothing to collect yet"), "warn");
    return null;
  }
  const set = createSet(name, paths, extra);
  openSet(set.id);
  A.notify(tt("{count} items collected: {name}", { count: set.paths.length, name: set.name }), "success");
  return set.id;
}

export async function renameSet(id: string) {
  const s = getSet(id);
  if (!s) return;
  const name = (await A.promptText(tt("Name of this collection"), s.name, tt("Rename")))?.trim();
  if (name) updateSet(id, { name });
}

/** A new set from two (union, intersection, difference); shown at once. */
export function combineInto(op: SetOp, aId: string, bId: string) {
  const a = getSet(aId);
  const b = getSet(bId);
  if (!a || !b) return;
  const sign = op === "union" ? "∪" : op === "intersection" ? "∩" : "∖";
  const made = combineSets(op, aId, bId, `${a.name} ${sign} ${b.name}`);
  if (made) openSet(made.id);
}

/** Takes items out of the set; the files stay where they are. */
export function dropFromSet(id: string, paths: readonly string[]) {
  removeFromSet(id, paths);
  A.notify(tt("{count} removed from the collection (the files are untouched)", { count: paths.length }), "info");
}

export async function copySetAsList(paths: readonly string[]) {
  try {
    await api.clipSetText(toPathList(paths));
    A.notify(tt("Copied {length} paths", { length: paths.length }), "success");
  } catch (e) {
    A.fail(e);
  }
}

export async function copySetAsScript(paths: readonly string[], verb: string) {
  try {
    await api.clipSetText(toScript(paths, verb));
    A.notify(tt("Copied a script for {length} files", { length: paths.length }), "success");
  } catch (e) {
    A.fail(e);
  }
}

/** Files with identical content in the set (whatever their names): the extra copies, or every copy, as a new set. */
export async function collectIdentical(id: string, mode: "extras" | "all") {
  const s = getSet(id);
  if (!s) return;
  let stopped = false;
  const n = A.notify(tt("Comparing the content of {count} items…", { count: s.paths.length }), "info",
    { label: tt("Stop"), run: () => { stopped = true; void api.identicalCancel(); } }, undefined, undefined, true);
  try {
    const groups = await api.identicalGroups(s.paths);
    A.dismiss(n);
    if (stopped) return;
    if (!groups.length) return A.notify(tt("No two files in this collection have the same content"), "success");
    const paths = groups.flatMap((g) => (mode === "extras" ? g.slice(1) : g));
    const notes: Record<string, string> = {};
    groups.forEach((g, i) => g.forEach((p) => { notes[p] = tt("identical group {n} of {total}", { n: i + 1, total: groups.length }); }));
    const label = mode === "extras" ? tt("Extra copies of {name}", { name: s.name }) : tt("Identical files in {name}", { name: s.name });
    sendToSet(label, paths, { notes });
  } catch (e) {
    A.fail(e);
  }
}

// ───────── live sets ─────────
// Ids count from a high base so they never meet those of the search windows.
let liveSeq = Date.now() * 1000 + 500_000_000;

/** Runs a set's stored query again and resolves with every path it finds now. Rejects when the run
 *  was cancelled (the window has one search at a time: a search the user starts wins) or hangs,
 *  so a partial answer never shrinks the set. */
export async function runLiveQuery(q: LiveQuery): Promise<string[]> {
  const id = liveSeq++;
  const found: string[] = [];
  let finish: (err?: unknown) => void = () => {};
  const done = new Promise<void>((resolve, reject) => {
    finish = (err) => (err ? reject(err instanceof Error ? err : new Error(String(err))) : resolve());
  });
  const offs = q.kind === "name"
    ? [
        events.searchBatch((b) => { if (b.id === id) found.push(...b.entries.map((e) => e.path)); }),
        events.searchDone((d) => { if (d.id === id) finish(d.cancelled ? "cancelled" : undefined); }),
      ]
    : [
        events.grepBatch((b) => { if (b.id === id) found.push(...b.files.map((f) => f.path)); }),
        events.grepDone((d) => { if (d.id === id) finish(d.error ?? (d.cancelled ? "cancelled" : undefined)); }),
      ];
  const unlisten = await Promise.all(offs); // listening before the search starts: no batch is missed
  const timeout = setTimeout(() => finish("timeout"), 120_000);
  try {
    const started = q.kind === "name"
      ? api.searchStart(id, q.root, q.pattern, q.hidden, q.everything)
      : api.grepStart(id, q.root, q.pattern, { case: "smart", respectGitignore: true, everything: q.everything, maxMatches: 20000 });
    started.catch(finish);
    await done;
    return found;
  } finally {
    clearTimeout(timeout);
    unlisten.forEach((f) => f());
  }
}

const refreshing = new Set<string>();

/** Brings a live set up to date: new matches appear, files that no longer match (or exist) leave. */
export async function refreshLive(id: string, quiet = false) {
  const s = getSet(id);
  if (!s?.live || refreshing.has(id)) return;
  refreshing.add(id);
  try {
    const paths = await runLiveQuery(s.live);
    const before = new Set(s.paths);
    const added = paths.filter((p) => !before.has(p)).length;
    const now = new Set(paths);
    const removed = s.paths.filter((p) => !now.has(p)).length;
    if (added || removed) updateSet(id, { paths });
    if (!quiet) A.notify(tt("Collection refreshed: {added} new, {removed} gone", { added, removed }), "info");
  } catch (e) {
    // A cancelled or timed-out run leaves the set as it was.
    if (!quiet && String(e) !== "Error: cancelled") A.fail(e);
  } finally {
    refreshing.delete(id);
  }
}

export function setAuto(id: string, auto: boolean) {
  const s = getSet(id);
  if (s?.live) updateSet(id, { live: { ...s.live, auto } });
}
