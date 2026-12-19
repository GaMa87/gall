/** The hooks of a repository (`fs::githooks`): `repository` is its name in `settings.gitHooks`. */
export interface GitHooks { repository: string; events: string[] }

/** none: the repository has no hook; ask: the user has not chosen yet (nothing runs). */
export type HooksMode = "none" | "ask" | "on" | "off";

export function hooksMode(hooks: GitHooks | null, choices: Record<string, boolean> | undefined): HooksMode {
  if (!hooks?.events.length) return "none";
  const choice = choices?.[hooks.repository];
  return choice === undefined ? "ask" : choice ? "on" : "off";
}

/** What the user is about to do, as far as hooks are concerned. */
export type HookUse = "commit" | "pick" | "rebase" | "merge" | "pull" | "continue" | "push" | "checkout";

const COMMIT = ["pre-commit", "prepare-commit-msg", "commit-msg", "post-commit", "post-rewrite"];
const MERGE = ["pre-merge-commit", "prepare-commit-msg", "commit-msg", "post-merge"];
const REBASE = [...COMMIT, "pre-rebase", "post-checkout"];
/** The hooks Git runs for it (measured with Git 2.56). */
const EVENTS: Record<HookUse, readonly string[]> = {
  commit: COMMIT,
  // A cherry-pick and a revert; after a conflict `continue` runs the others.
  pick: ["prepare-commit-msg", "post-commit"],
  rebase: REBASE,
  merge: MERGE,
  pull: [...MERGE, ...REBASE],
  continue: [...MERGE, ...REBASE],
  push: ["pre-push"],
  checkout: ["post-checkout"],
};

/** The hooks of the repository that one of `uses` runs: without one there is nothing to ask. */
export function hooksFor(hooks: GitHooks, uses: readonly HookUse[]): GitHooks {
  return { ...hooks, events: hooks.events.filter((event) => uses.some((use) => EVENTS[use].includes(event))) };
}

/** What an action of the Git window (`useGitRepositoryActions`) runs hooks for. A switch asks for itself. */
export function hookUse(action: string, remoteBranch = false): HookUse | null {
  if (action === "reword" || action === "amendSelected") return "commit";
  if (action.startsWith("quick:") || action === "rebase") return "rebase";
  if (action === "revert") return "pick";
  if (action === "skip") return "continue";
  if (action === "merge" || action === "pull" || action === "continue") return action;
  if (["push", "forcePush", "pushTag", "deleteRemoteTag"].includes(action) || (action === "deleteBranch" && remoteBranch)) return "push";
  return null;
}

/** The line under the commit button. */
export function commitNote(mode: HooksMode): string {
  if (mode === "none") return "Only staged changes · unsigned · Ctrl+Enter commits";
  if (mode === "on") return "Only staged changes · unsigned · hooks run · Ctrl+Enter commits";
  return "Only staged changes · unsigned · hooks disabled · Ctrl+Enter commits";
}