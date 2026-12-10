/** The maintenance state of a repository, as `git_maintenance` reports it. */
export type GitKind = "gitForWindows" | "apple" | "homebrew" | "macPorts" | "wsl" | "linux" | "other";
export type MaintenanceObjects = { loose: number; looseBytes: number; packs: number; packBytes: number; inPack: number; prunePackable: number; garbage: number; garbageBytes: number };
export type LockFile = { path: string; name: string; ageSeconds: number; bytes: number };
export type MaintenanceOverview = {
  repository: string;
  gitDir: string;
  config: string;
  exclude: string;
  globalConfig: string | null;
  git: { version: string; kind: GitKind; update: string | null; hint: string };
  objects: MaintenanceObjects;
  locks: LockFile[];
  gitProcesses: number | null;
  gcLog: string | null;
  commitGraph: boolean;
  background: boolean;
  settings: Record<string, { value: string; scope: string }>;
  httpsRemotes: boolean;
  sshRemotes: boolean;
  sshKey: boolean | null;
  sshFolder: string | null;
  goneBranches: string[];
  shallow: boolean;
  lfs: boolean | null;
  hooksMissing: string | null;
  indexBytes: number;
  stashes: number;
};
export type LatestGit = { version: string; newer: boolean; notes: string };
export type LostCommit = { id: string; subject: string; author: string; time: number; stash: boolean };
export type LostObjects = { folder: string; commits: LostCommit[]; more: number; blobs: number; trees: number };

export type ConfigChange = { key: string; value: string; global: boolean };
export type CheckFix = "update" | "installLfs" | "identity" | "settings" | "openSsh" | "editGlobal" | "editHooks" | "deleteLocks" | "clearGcLog" | "goneBranches" | "pruneWorktrees" | "compress" | "commitGraph" | "background";
export type CheckGroup = "git" | "access" | "repository" | "speed";
/** One row of the health check: English text with parameters, translated where it is shown. */
export type Check = { id: string; group: CheckGroup; level: "ok" | "error" | "warn" | "tip"; text: string; params?: Record<string, string | number>; fix?: CheckFix; changes?: ConfigChange[] };

/** Above this many loose objects `git gc --auto` would pack them too. */
export const LOOSE_LIMIT = 1000;
export const PACK_LIMIT = 20;
/** A lock older than this is most likely left behind by a Git that was killed. */
export const STALE_LOCK_SECONDS = 60;
/** Above this index size, caching untracked folders noticeably speeds up status. */
export const LARGE_INDEX_BYTES = 1 << 20;
export const MANY_STASHES = 50;

export function formatBytes(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes, unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  return `${unit === 0 ? value : value.toFixed(value < 10 ? 1 : 0)} ${units[unit]}`;
}

export function formatAge(seconds: number): string {
  if (seconds < 60) return `${seconds} s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)} h`;
  return `${Math.floor(seconds / 86400)} d`;
}

const isTrue = (value: string | undefined) => ["true", "yes", "on", "1"].includes((value ?? "").toLowerCase());

/** The credential helper that ships with, or is built into, the installed Git. */
export function defaultHelper(kind: GitKind): string {
  if (kind === "gitForWindows") return "manager";
  if (kind === "apple" || kind === "homebrew" || kind === "macPorts") return "osxkeychain";
  return "cache";
}

/**
 * The health checklist, grouped like the sections of the tab: every row says what is fine or
 * what is wrong, and a row that can be fixed names its fix. Recommended settings carry the
 * config changes, so "apply all" can write them in one go.
 */
export function maintenanceChecks(overview: MaintenanceOverview, latest: LatestGit | null, prunable: number): Check[] {
  const checks: Check[] = [];
  const add = (check: Check) => checks.push(check);
  const { git, settings, objects } = overview;
  const setting = (key: string) => settings[key]?.value;

  if (latest?.newer) add({ id: "version", group: "git", level: "warn", text: "Git {latest} is available; {installed} is installed.", params: { latest: latest.version, installed: git.version }, fix: "update" });
  else add({ id: "version", group: "git", level: "ok", text: latest ? "Git {installed} is the latest version." : "Git {installed} is installed.", params: { installed: git.version } });
  if (overview.lfs === false) add({ id: "lfs", group: "git", level: "error", text: "The repository stores files with Git LFS, but Git LFS is not installed: those files stay small pointer files.", fix: "installLfs" });
  else if (overview.lfs) add({ id: "lfs", group: "git", level: "ok", text: "Git LFS is installed for the large files of this repository." });

  const name = setting("user.name"), email = setting("user.email");
  if (name && email) add({ id: "identity", group: "access", level: "ok", text: "Commits are made as {name} <{email}>.", params: { name, email } });
  else add({ id: "identity", group: "access", level: "error", text: "No user name or email is set, so Git refuses to commit.", fix: "identity" });
  if (overview.httpsRemotes) {
    const helper = setting("credential.helper");
    if (helper) add({ id: "credentials", group: "access", level: "ok", text: "Passwords for HTTPS remotes are kept by {helper}.", params: { helper } });
    else {
      const value = defaultHelper(git.kind);
      add({ id: "credentials", group: "access", level: "warn", text: "No credential helper: HTTPS remotes ask for the password on every fetch and push. Use {helper}.", params: { helper: value }, fix: "settings", changes: [{ key: "credential.helper", value, global: true }] });
    }
  }
  if (overview.sshRemotes && overview.sshKey !== null) {
    if (overview.sshKey || setting("core.sshcommand")) add({ id: "ssh", group: "access", level: "ok", text: "An SSH key is set up for the SSH remotes." });
    else add({ id: "ssh", group: "access", level: "warn", text: "The remotes use SSH, but {folder} holds no key or configuration.", params: { folder: overview.sshFolder ?? "~/.ssh" }, fix: overview.sshFolder ? "openSsh" : undefined });
  }
  if (isTrue(setting("commit.gpgsign")) && !setting("user.signingkey")) add({ id: "signing", group: "access", level: "warn", text: "Commits must be signed, but no signing key is set: Git uses the key of your email address, if there is one.", fix: overview.globalConfig ? "editGlobal" : undefined });

  const stale = overview.locks.filter((lock) => lock.ageSeconds >= STALE_LOCK_SECONDS);
  if (stale.length) add({ id: "locks", group: "repository", level: "error", text: "Stale lock files block Git commands ({count}). Delete them if no Git program is running.", params: { count: stale.length }, fix: "deleteLocks" });
  if (overview.gcLog) add({ id: "gcLog", group: "repository", level: "warn", text: "Automatic cleanup failed and stays off until gc.log is removed.", fix: "clearGcLog" });
  if (overview.hooksMissing) add({ id: "hooks", group: "repository", level: "warn", text: "core.hooksPath names a folder that does not exist, so no hook runs: {path}", params: { path: overview.hooksMissing }, fix: "editHooks" });
  if (overview.goneBranches.length) add({ id: "gone", group: "repository", level: "tip", text: "Branches whose remote branch was deleted ({count}): {branches}", params: { count: overview.goneBranches.length, branches: overview.goneBranches.join(", ") }, fix: "goneBranches" });
  if (prunable) add({ id: "worktrees", group: "repository", level: "tip", text: "Worktrees whose folder is gone ({count}) still hold their branches.", params: { count: prunable }, fix: "pruneWorktrees" });
  if (overview.shallow) add({ id: "shallow", group: "repository", level: "tip", text: "This is a shallow clone: older history, blame and some merges are not available." });
  if (overview.stashes > MANY_STASHES) add({ id: "stashes", group: "repository", level: "tip", text: "{count} stashes have piled up; old ones are easy to forget.", params: { count: overview.stashes } });
  if (objects.loose > LOOSE_LIMIT || objects.packs > PACK_LIMIT || objects.garbage > 0) add({ id: "compress", group: "repository", level: objects.garbage > 0 ? "warn" : "tip", text: "Loose objects: {loose}, packs: {packs}. Compressing saves space and speeds Git up.", params: { loose: objects.loose, packs: objects.packs }, fix: "compress" });
  else add({ id: "compress", group: "repository", level: "ok", text: "The database is compact: {size} in {packs} packs.", params: { size: formatBytes(objects.packBytes + objects.looseBytes), packs: objects.packs } });

  if (overview.commitGraph) add({ id: "commitGraph", group: "speed", level: "ok", text: "A commit graph speeds up history and blame." });
  else add({ id: "commitGraph", group: "speed", level: "tip", text: "No commit graph: writing one makes history, file history and blame faster.", fix: "commitGraph" });
  if (overview.background) add({ id: "background", group: "speed", level: "ok", text: "Git maintains this repository in the background." });
  else add({ id: "background", group: "speed", level: "tip", text: "Let Git maintain this repository in the background, so it stays fast without waiting for you.", fix: "background" });
  const recommend = (id: string, key: string, global: boolean, ok: string, tip: string) => {
    if (isTrue(setting(key))) add({ id, group: "speed", level: "ok", text: ok });
    else add({ id, group: "speed", level: "tip", text: tip, fix: "settings", changes: [{ key, value: "true", global }] });
  };
  if (git.kind === "gitForWindows") recommend("longPaths", "core.longpaths", true, "Paths longer than 260 characters work.", "Allow paths longer than 260 characters, which deep node_modules or Java packages need (core.longpaths).");
  if (overview.indexBytes > LARGE_INDEX_BYTES) recommend("untrackedCache", "core.untrackedcache", false, "Status caches untracked folders.", "A large working tree: caching untracked folders makes status faster (core.untrackedCache).");
  recommend("rerere", "rerere.enabled", true, "Git reuses the conflict resolutions you recorded.", "Let Git remember how you resolved a conflict and reuse it when the same conflict comes back (rerere).");
  recommend("prune", "fetch.prune", true, "Fetch removes remote branches that were deleted.", "Let fetch remove remote branches that were deleted on the server (fetch.prune).");
  return checks;
}

/** Every recommended setting that is not set yet, for one "apply all" action. */
export function recommendedChanges(checks: Check[]): ConfigChange[] {
  return checks.filter((check) => check.level !== "ok" && check.fix === "settings").flatMap((check) => check.changes ?? []);
}