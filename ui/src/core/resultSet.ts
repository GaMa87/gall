// Result sets ("collections"): a list of files from many folders that lives in a tab.
// A set tab's path is `gall-set://<id>`; the items are paths, never names, because the
// same name appears in many folders.

export const SET_SCHEME = "gall-set://";

export interface ResultSet {
  id: string;
  name: string;
  /** Absolute paths, in the order they were added. */
  paths: string[];
  /** A live set re-runs its query, so new matches appear and vanished files drop out. */
  live?: LiveQuery;
  /** Why each path is in the set (Find in files: the matching lines). */
  notes?: Record<string, string>;
  createdAt: number;
}

export interface LiveQuery {
  kind: "name" | "grep";
  pattern: string;
  root: string;
  hidden: boolean;
  everything: boolean;
  /** Re-run now and then (and when a folder of the set changes) while the set is shown. */
  auto?: boolean;
}

export const isSetPath = (path: string | null | undefined): boolean => !!path && path.startsWith(SET_SCHEME);
export const setPath = (id: string): string => SET_SCHEME + id;
export const setIdOf = (path: string): string | null => (isSetPath(path) ? path.slice(SET_SCHEME.length) : null);

/** Keeps the first occurrence of every path. */
export function uniquePaths(paths: readonly string[]): string[] {
  return [...new Set(paths)];
}

export type SetOp = "union" | "intersection" | "difference";

/** Set algebra on two lists of paths; the order of `a`, then the new items of `b`, is kept. */
export function combine(op: SetOp, a: readonly string[], b: readonly string[]): string[] {
  const inB = new Set(b);
  switch (op) {
    case "union": return uniquePaths([...a, ...b]);
    case "intersection": return uniquePaths(a.filter((p) => inB.has(p)));
    case "difference": return uniquePaths(a.filter((p) => !inB.has(p)));
  }
}

/** Items in exactly one of the two lists. */
export function symmetricDifference(a: readonly string[], b: readonly string[]): string[] {
  return uniquePaths([...combine("difference", a, b), ...combine("difference", b, a)]);
}

/** Text lists of paths, one per line, for export. */
export function toPathList(paths: readonly string[]): string {
  return paths.join("\n") + (paths.length ? "\n" : "");
}

const shQuote = (p: string) => `'${p.replace(/'/g, `'\\''`)}'`;

/** A shell script that acts on every path of the set. `verb` is a template with `{}` for the quoted path. */
export function toScript(paths: readonly string[], verb = "ls -ld {}"): string {
  const lines = paths.map((p) => verb.replace("{}", () => shQuote(p)));
  return ["#!/bin/sh", "set -eu", ...lines, ""].join("\n");
}
