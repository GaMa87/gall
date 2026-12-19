import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { tt } from "../i18n";

/** A remote-tracking reference to create (`old` null), move, or delete (`new` null). */
export type RefUpdate = { name: string; old: string | null; new: string | null };
type Incoming = { updates: RefUpdate[]; failed: [string, string][]; skipped: boolean };

export type AutoFetchState =
  | { kind: "idle" }
  | { kind: "checking" }
  /** Downloaded; the references move at the next quiet moment (or on a click). */
  | { kind: "ready"; updates: RefUpdate[] }
  | { kind: "done"; updates: RefUpdate[] }
  | { kind: "failed"; message: string };

/** `refs/remotes/origin/main` → `origin/main`. */
const short = (name: string) => name.replace(/^refs\/remotes\//, "");
/** One `ls-remote --heads` per remote: a handshake and a few kilobytes, so every three minutes is cheap. */
const POLL_MS = 3 * 60 * 1000;

/** One line per reference, for the tooltip: `+` new, `↻` moved, `−` deleted on the remote. */
export function describeUpdates(updates: RefUpdate[]): string {
  const sign = (u: RefUpdate) => (u.new == null ? "−" : u.old == null ? "+" : "↻");
  const lines = updates.map((u) => `${sign(u)} ${short(u.name)}`);
  return lines.length > 12 ? [...lines.slice(0, 12), "…"].join("\n") : lines.join("\n");
}

/** What one background pass leaves behind: downloaded updates win over a remote that could not be reached. */
export function incomingState(incoming: Incoming): AutoFetchState {
  if (incoming.updates.length) return { kind: "ready", updates: incoming.updates };
  if (incoming.failed.length) return { kind: "failed", message: incoming.failed.map(([remote, message]) => `${remote}: ${message}`).join("\n") };
  return incoming.skipped ? { kind: "idle" } : { kind: "done", updates: [] };
}

/**
 * Fetches the remotes in the background while the Git workspace is open (see `fs::gitautofetch`):
 * when it opens, when the window gets focus again, and when the network comes back. Nothing here
 * blocks the workspace: the download leaves the repository token alone, and the remote-tracking
 * references only move while `quiet` is true, so no reviewed action is invalidated under the user.
 */
export function useGitAutoFetch(path: string, enabled: boolean, quiet: boolean, onApplied: () => Promise<void>) {
  const [state, setState] = useState<AutoFetchState>({ kind: "idle" });
  const job = useRef<string | null>(null);
  const generation = useRef(0);
  const applying = useRef(false);
  const hide = useRef<number | undefined>(undefined);
  const settle = (next: AutoFetchState, ms: number) => {
    setState(next);
    window.clearTimeout(hide.current);
    hide.current = window.setTimeout(() => setState((now) => (now === next ? { kind: "idle" } : now)), ms);
  };
  /** `silent`: a periodic look shows only what it found, not that it looked or that nothing changed. */
  const run = useCallback(async (force: boolean, silent = false) => {
    if (!enabled || job.current || applying.current) return;
    if (typeof navigator !== "undefined" && navigator.onLine === false) return;
    const ticket = generation.current;
    const id = crypto.randomUUID();
    job.current = id;
    if (!silent) setState((now) => (now.kind === "ready" ? now : { kind: "checking" }));
    try {
      const incoming = await invoke<Incoming>("git_auto_fetch", { path, id, force });
      if (ticket !== generation.current) return;
      const next = incomingState(incoming);
      if (next.kind === "ready") setState(next);
      else if (silent) return;
      else if (next.kind === "idle") setState((now) => (now.kind === "checking" ? next : now));
      else settle(next, next.kind === "failed" ? 20000 : 4000);
    } catch (e) {
      if (ticket === generation.current && !silent) settle({ kind: "failed", message: String(e) }, 20000);
    } finally {
      if (job.current === id) job.current = null;
    }
  }, [path, enabled]);
  const apply = useCallback(async (updates: RefUpdate[]) => {
    if (applying.current) return;
    applying.current = true;
    const ticket = generation.current;
    try {
      await invoke("git_auto_fetch_apply", { path, updates });
      if (ticket !== generation.current) return;
      settle({ kind: "done", updates }, 8000);
    } catch {
      // The references moved meanwhile (an explicit fetch or pull); the reload shows where they are.
      if (ticket === generation.current) setState({ kind: "idle" });
    } finally {
      applying.current = false;
      if (ticket === generation.current) await onApplied().catch(() => {});
    }
  }, [path, onApplied]);
  useEffect(() => {
    generation.current++;
    setState({ kind: "idle" });
    if (!enabled) return;
    const timer = window.setTimeout(() => void run(false), 0);
    // While the window stays open it looks again every few minutes, but never for a hidden window:
    // getting focus back catches up at once.
    const poll = window.setInterval(() => { if (!document.hidden) void run(false, true); }, POLL_MS);
    const onFocus = () => { if (!document.hidden) void run(false); };
    const onOnline = () => void run(true);
    window.addEventListener("focus", onFocus);
    window.addEventListener("online", onOnline);
    return () => {
      // eslint-disable-next-line react-hooks/exhaustive-deps -- the counter is read at cleanup on purpose: it voids answers still on the way
      generation.current++;
      window.clearTimeout(timer);
      window.clearInterval(poll);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("online", onOnline);
      if (job.current) void invoke("git_network_cancel", { id: job.current });
      job.current = null;
    };
  }, [enabled, run]);
  useEffect(() => () => window.clearTimeout(hide.current), []);
  useEffect(() => {
    if (state.kind === "ready" && quiet) void apply(state.updates);
  }, [state, quiet, apply]);
  /** The chip was clicked: apply what is waiting, otherwise look again now. */
  const activate = () => {
    if (state.kind === "ready") void apply(state.updates);
    else void run(true);
  };
  const label = state.kind === "checking" ? tt("Checking remotes…")
    : state.kind === "ready" ? tt("Remote updates: {count}", { count: state.updates.length })
    : state.kind === "done" ? (state.updates.length ? tt("Remotes fetched") : tt("Remotes up to date"))
    : state.kind === "failed" ? tt("Remote unreachable")
    : "";
  const title = state.kind === "ready" ? `${tt("Downloaded. Remote branches move when you are not in the middle of an action; click to apply now.")}\n\n${describeUpdates(state.updates)}`
    : state.kind === "done" && state.updates.length ? describeUpdates(state.updates)
    : state.kind === "failed" ? `${state.message}\n\n${tt("Click to try again.")}`
    : tt("Look for new commits on the remotes now");
  return { state, label, title, activate };
}
