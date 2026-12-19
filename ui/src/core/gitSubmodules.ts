import type { Repository } from "./gitRepository";
import type { WorktreeState } from "./gitWorktree";

/** A submodule at any depth: `label` is its path from the opened repository, `name` the one from its parent, `path` its absolute folder. */
export type SubmoduleEntry = { label: string; path: string; state: string; depth: number; name: string };
/** What a repository is at (see `Checkout` in gitworktrees.rs). */
export type RepositoryCheckout = WorktreeState & { head: string; tag: string | null };

/** A loaded repository and the path it was loaded for. */
export type LoadedRepository = { path: string; repository: Repository };
/** The loaded repository, unless the workspace has moved on to another path since. */
export const repositoryOf = (loaded: LoadedRepository | null, path: string): Repository | null => loaded?.path === path ? loaded.repository : null;

/** A submodule with a checkout Git can work in. */
export const isOpenable = (entry: Pick<SubmoduleEntry, "state">) => entry.state === "current" || entry.state === "differentCommit";

/** The submodule that records this one; undefined when the opened repository does. */
export function parentRepository(entries: SubmoduleEntry[], entry: SubmoduleEntry): SubmoduleEntry | undefined {
  if (entry.depth === 0) return undefined;
  const label = entry.label.slice(0, entry.label.length - entry.name.length - 1);
  return entries.find((candidate) => candidate.label === label);
}

export const hasSubmodules = (entries: SubmoduleEntry[], entry: SubmoduleEntry) =>
  entries.some((other) => other.depth === entry.depth + 1 && other.label.startsWith(`${entry.label}/`));

/** The entries (depth first) without those below a collapsed one. */
export function visibleRepositories(entries: SubmoduleEntry[], collapsed: ReadonlySet<string>): SubmoduleEntry[] {
  let hidden = Infinity;
  return entries.filter((entry) => {
    if (entry.depth > hidden) return false;
    hidden = collapsed.has(entry.label) ? entry.depth : Infinity;
    return true;
  });
}

/** A repository is named by its branch, else by a tag at its commit, else by the commit. */
export function checkoutName(checkout: RepositoryCheckout): { kind: "branch" | "tag" | "commit"; text: string } {
  if (checkout.branch) return { kind: "branch", text: checkout.branch };
  if (checkout.tag) return { kind: "tag", text: checkout.tag };
  return { kind: "commit", text: checkout.head.slice(0, 8) };
}

/**
 * A line of the tree below the opened repository: a submodule, or a heading for the folder that two
 * or more sibling submodules share, which then carry only the rest of their path. `depth` counts
 * from the top-level submodules (0).
 */
export type TreeLine =
  | { kind: "repo"; entry: SubmoduleEntry; depth: number; dir: string; base: string; grouped: boolean }
  | { kind: "dir"; key: string; depth: number; dir: string };

export function treeLines(visible: SubmoduleEntry[]): TreeLine[] {
  const parentOf = (entry: SubmoduleEntry) => entry.depth === 0 ? "" : entry.label.slice(0, entry.label.length - entry.name.length - 1);
  const split = (name: string) => { const cut = name.lastIndexOf("/"); return { dir: cut < 0 ? "" : name.slice(0, cut + 1), base: name.slice(cut + 1) }; };
  const key = (entry: SubmoduleEntry, dir: string) => `${parentOf(entry)}\0${dir}`;
  const shared = new Map<string, number>();
  for (const entry of visible) {
    const { dir } = split(entry.name);
    if (dir) shared.set(key(entry, dir), (shared.get(key(entry, dir)) ?? 0) + 1);
  }
  const lastDir = new Map<string, string>(), lines: TreeLine[] = [];
  for (const entry of visible) {
    const { dir, base } = split(entry.name), grouped = !!dir && (shared.get(key(entry, dir)) ?? 0) > 1;
    if (grouped && lastDir.get(parentOf(entry)) !== dir) lines.push({ kind: "dir", key: key(entry, dir), depth: entry.depth, dir });
    lastDir.set(parentOf(entry), grouped ? dir : "");
    lines.push({ kind: "repo", entry, depth: entry.depth, dir, base, grouped });
  }
  return lines;
}
