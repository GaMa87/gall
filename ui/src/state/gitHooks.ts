import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { hooksFor, hooksMode, type GitHooks, type HooksMode, type HookUse } from "../core/gitHooks";
import { tt } from "../i18n";
import * as A from "./actions";
import { getState, useStore } from "./store";

const readHooks = (path: string) => invoke<GitHooks>("git_hooks", { path });

/** The hooks of the repository at `path`, read again when `revision` changes, and the user's choice. */
export function useGitHooks(path: string, revision?: unknown): { hooks: GitHooks | null; mode: HooksMode } {
  const [found, setFound] = useState<{ path: string; hooks: GitHooks } | null>(null);
  const choices = useStore((s) => s.settings?.gitHooks);
  useEffect(() => {
    let live = true;
    readHooks(path).then((hooks) => { if (live) setFound({ path, hooks }); }).catch(() => { if (live) setFound(null); });
    return () => { live = false; };
  }, [path, revision]);
  const hooks = found?.path === path ? found.hooks : null;
  return { hooks, mode: hooksMode(hooks, choices) };
}

export function setGitHooks(hooks: GitHooks, on: boolean): Promise<void> {
  return A.updateSettings({ gitHooks: { ...getState().settings?.gitHooks, [hooks.repository]: on } });
}

/** Before the first action that would run hooks of the repository: whether they may run. False cancels the action. */
export async function askGitHooks(path: string, ...uses: HookUse[]): Promise<boolean> {
  // Read now, not from the panel: a hook may have been added since.
  const hooks = await readHooks(path);
  if (hooksMode(hooksFor(hooks, uses), getState().settings?.gitHooks) !== "ask") return true;
  const answer = await A.dialog({
    title: tt("Run the hooks of this repository?"),
    message: tt("This repository has Git hooks: {hooks}.\n\nHooks are programs that Git runs at a commit, merge, push and similar steps, for example to check or complete the message. Allow them only in a repository you trust.\n\nGall remembers the answer for this repository. Change it below the commit message or in Repository tools › Maintenance.", { hooks: hooks.events.join(", ") }),
    buttons: [
      { id: "cancel", label: tt("Cancel") },
      { id: "off", label: tt("Continue without hooks"), key: "w" },
      { id: "on", label: tt("Run hooks"), primary: true, key: "r" },
    ],
  });
  if (!answer || answer.button === "cancel") return false;
  await setGitHooks(hooks, answer.button === "on");
  return true;
}

/** A line for the confirmation of an action that runs hooks; empty when the repository has none. */
export async function gitHooksNote(path: string, use: HookUse): Promise<string> {
  const hooks = await readHooks(path).catch(() => null);
  const mode = hooksMode(hooks && hooksFor(hooks, [use]), getState().settings?.gitHooks);
  if (mode === "none") return "";
  return `\n\n${mode === "on" ? tt("The hooks of this repository run.") : tt("The hooks of this repository do not run. Allow them in Repository tools › Maintenance.")}`;
}