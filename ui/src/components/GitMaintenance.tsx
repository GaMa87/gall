import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import * as A from "../state/actions";
import { setGitHooks, useGitHooks } from "../state/gitHooks";
import { tt } from "../i18n";
import { formatAge, formatBytes, maintenanceChecks, recommendedChanges, STALE_LOCK_SECONDS, type Check, type CheckFix, type CheckGroup, type ConfigChange, type LatestGit, type LostObjects, type MaintenanceOverview } from "../core/gitMaintenance";

export type MaintenanceRequest = { action: string; [field: string]: unknown };
type Act = (request: MaintenanceRequest, title: string, description: string, danger?: boolean, options?: { format?: (result: string) => string; confirm?: boolean }) => Promise<string | undefined>;
type Props = { path: string; disabled: boolean; act: Act; openPath: (folder: string) => void; onOutput: (text: string) => void; prunable: number; /** Changes when Repository tools › Refresh is pressed. */ refresh?: number };
const GROUPS: [CheckGroup, string][] = [["git", "Git"], ["access", "Identity and access"], ["repository", "Repository"], ["speed", "Speed and recommended settings"]];
const openUrl = (url: string) => import("@tauri-apps/plugin-opener").then(({ openUrl }) => openUrl(url));
const describeChanges = (changes: ConfigChange[]) => changes.map((change) => `git config ${change.global ? "--global " : ""}${change.key} ${change.value}`).join("\n");

/** Repository tools › Maintenance: the health of the repository and of the installed Git, each problem with its fix. */
export function GitMaintenance({ path, disabled, act, openPath, onOutput, prunable, refresh = 0 }: Props) {
  const [overview, setOverview] = useState<MaintenanceOverview | null>(null);
  const [latest, setLatest] = useState<LatestGit | null>(null);
  const [latestError, setLatestError] = useState("");
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState("");
  const [lost, setLost] = useState<LostObjects | null>(null);
  const ticket = useRef(0);
  const { hooks, mode: hooksMode } = useGitHooks(path, overview);
  const load = useCallback(async (again = false) => {
    const own = ++ticket.current;
    // `again` also finds Git anew: an update may have installed it in another folder.
    try { const value = await invoke<MaintenanceOverview>("git_maintenance", { path, refresh: again }); if (own === ticket.current) { setOverview(value); setError(""); } }
    catch (e) { if (own === ticket.current) setError(String(e)); }
  }, [path]);
  const check = useCallback(async (force: boolean) => {
    setChecking(true); setLatestError("");
    try { setLatest(await invoke<LatestGit>("git_latest_version", { path, force })); }
    catch (e) { setLatestError(String(e)); }
    finally { setChecking(false); }
  }, [path]);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- the counter is read at cleanup on purpose: it voids answers still on the way
  useEffect(() => { setOverview(null); setLost(null); setLatest(null); void load(); void check(false); return () => { ticket.current++; }; }, [load, check]);
  const checkAgain = useCallback(async (force: boolean) => { await load(true); await check(force); }, [load, check]);
  const refreshed = useRef(refresh);
  useEffect(() => { if (refresh !== refreshed.current) { refreshed.current = refresh; void checkAgain(false); } }, [refresh, checkAgain]);
  const checks = useMemo(() => overview ? maintenanceChecks(overview, latest, prunable) : [], [overview, latest, prunable]);
  const recommended = useMemo(() => recommendedChanges(checks), [checks]);
  const run = async (...args: Parameters<Act>) => { const result = await act(...args); await load(); return result; };

  const update = async () => {
    if (!overview?.git.update) return;
    if (!await A.confirm(tt("Update Git"), tt("Open a terminal that runs:\n{command}\n\nClose other Git programs first; the installer may ask for permission.", { command: overview.git.update }), tt("Update Git"))) return;
    try { const command = await invoke<string>("git_update", { path }); onOutput(tt("Started in a terminal: {command}\nCheck again when it has finished.", { command })); }
    catch (e) { setError(String(e)); }
  };
  const compress = (aggressive: boolean) => run({ action: "compressDatabase", aggressive }, tt("Compress Git database"), tt(aggressive ? "Repack every object with git gc --aggressive. This finds the smallest packs but can take many minutes on a large repository." : "Pack loose objects, drop unreachable ones older than two weeks and expire old reflog entries with git gc.\n\nCommits that were lost less than two weeks ago stay recoverable."));
  const stale = overview?.locks.filter((lock) => lock.ageSeconds >= STALE_LOCK_SECONDS) ?? [];
  const deleteLocks = (files: string[]) => run({ action: "deleteLocks", files }, tt("Delete lock files"), `${tt("Delete these lock files:\n{files}\n\nA lock belongs to a Git command that is still running or was killed. Close editors waiting for a commit message and other Git programs first; deleting the lock of a running command can damage the index.", { files: overview!.locks.filter((lock) => files.includes(lock.path)).map((lock) => `${lock.name} (${formatAge(lock.ageSeconds)})`).join("\n") })}${overview?.gitProcesses ? `\n\n${tt("Git programs running now: {count}.", { count: overview.gitProcesses })}` : ""}`, true);
  const clearGcLog = () => run({ action: "clearGcLog" }, tt("Clear gc.log"), tt("Remove gc.log so Git cleans up automatically again. Its message:\n\n{log}", { log: overview?.gcLog ?? "" }));
  const commitGraph = () => run({ action: "writeCommitGraph" }, tt("Speed up history"), tt("Write a commit graph with changed-path filters. History, file history and blame read it instead of every commit."));
  const background = (enabled: boolean) => run({ action: "setBackgroundMaintenance", enabled }, enabled ? tt("Enable background maintenance") : tt("Disable background maintenance"), tt(enabled ? "Register this repository with git maintenance start. The system scheduler then runs Git hourly to prefetch and update the commit graph, daily for loose objects and weekly to repack, without touching your branches." : "Unregister this repository from Git's background maintenance."));
  const recover = async () => {
    const result = await run({ action: "recoverLostObjects" }, tt("Recover lost objects"), tt("Look for commits and file contents that no branch, tag or reflog reaches any more with git fsck --lost-found, for example a dropped stash or a reset commit. Copies are written to the lost-found folder; nothing else changes."), false, { format: (value) => { try { const found = JSON.parse(value) as LostObjects; return tt("Lost commits: {commits}, file contents: {blobs}, folders: {trees}.", { commits: found.commits.length + found.more, blobs: found.blobs, trees: found.trees }); } catch { return value; } } });
    if (result) try { setLost(JSON.parse(result) as LostObjects); } catch { /* shown as text */ }
  };
  const recoverCommit = async (id: string, stash: boolean) => {
    const branch = await A.promptText(tt("Branch for the recovered commit"), `${stash ? "recovered-stash" : "recovered"}-${id.slice(0, 8)}`, tt("Create branch"));
    if (!branch?.trim()) return;
    const result = await run({ action: "recoverCommit", commit: id, branch: branch.trim() }, tt("Create branch"), "", false, { confirm: false });
    if (result) setLost((value) => value && { ...value, commits: value.commits.filter((commit) => commit.id !== id) });
  };
  const setConfig = (changes: ConfigChange[], title: string) => run({ action: "setConfig", changes }, title, tt("Change these Git settings:\n{changes}\n\n--global settings apply to every repository of this user.", { changes: describeChanges(changes) }));
  const identity = async () => {
    const name = await A.promptText(tt("Your name for commits"), overview?.settings["user.name"]?.value ?? "", tt("Next"));
    if (!name?.trim()) return;
    const email = await A.promptText(tt("Your email for commits"), overview?.settings["user.email"]?.value ?? "", tt("Save"));
    if (!email?.trim()) return;
    await run({ action: "setConfig", changes: [{ key: "user.name", value: name.trim(), global: true }, { key: "user.email", value: email.trim(), global: true }] }, tt("Set identity"), "", false, { confirm: false });
  };
  const goneBranches = () => run({ action: "deleteGoneBranches", branches: overview!.goneBranches }, tt("Delete branches"), tt("Delete these local branches whose remote branch was deleted:\n{branches}\n\nA branch with commits that are not merged anywhere is kept.", { branches: overview!.goneBranches.join("\n") }));
  const fix: Record<CheckFix, [string, (check: Check) => unknown]> = {
    update: [tt("Update Git…"), update],
    installLfs: [tt("Get Git LFS"), () => openUrl("https://git-lfs.com").catch((e) => setError(String(e)))],
    identity: [tt("Set…"), identity],
    settings: [tt("Apply…"), (check) => setConfig(check.changes ?? [], tt("Change Git settings"))],
    openSsh: [tt("Open folder"), () => overview?.sshFolder && openPath(overview.sshFolder)],
    editGlobal: [tt("Edit global Git config"), () => overview?.globalConfig && A.editPaths([overview.globalConfig])],
    editHooks: [tt("Edit…"), () => overview && A.editPaths([overview.settings["core.hookspath"]?.scope === "global" && overview.globalConfig ? overview.globalConfig : overview.config])],
    deleteLocks: [tt("Delete…"), () => deleteLocks(stale.map((lock) => lock.path))],
    clearGcLog: [tt("Clear…"), clearGcLog],
    goneBranches: [tt("Delete…"), goneBranches],
    pruneWorktrees: [tt("Prune…"), () => run({ action: "pruneWorktrees" }, tt("Prune worktrees"), tt("Forget worktrees whose folder no longer exists, so their branches can be checked out again."))],
    compress: [tt("Compress…"), () => compress(false)],
    commitGraph: [tt("Speed up…"), commitGraph],
    background: [tt("Enable…"), () => background(true)],
  };
  const counts = { error: 0, warn: 0, tip: 0, ok: 0 };
  for (const check of checks) counts[check.level]++;

  if (!overview) return error ? <p className="ga-error" role="alert">{error}</p> : <p className="ga-notice">{tt("Checking the repository…")}</p>;
  const { objects, git } = overview;
  return <>
    <p className="ga-description">{tt("Keep the repository fast and healthy, and Git itself up to date. Every action asks first and runs one Git command you can cancel.")}</p>
    {error && <p className="ga-error" role="alert">{error}</p>}
    <div className="ga-form"><h3>{tt("Health check")}</h3>
      <p className="ga-preview">{counts.error + counts.warn + counts.tip === 0 ? tt("Everything looks good. Nothing to do.") : tt("Problems: {errors}, warnings: {warnings}, suggestions: {tips}. Fine: {ok}.", { errors: counts.error, warnings: counts.warn, tips: counts.tip, ok: counts.ok })}</p>
      {GROUPS.map(([group, title]) => { const rows = checks.filter((check) => check.group === group); return rows.length > 0 && <div key={group} className="gm-group"><h4>{tt(title)}</h4><div className="ga-list gm-advice">{rows.map((check) => <div className={`ga-item gm-${check.level}`} key={check.id}><div><span className="gm-dot" aria-label={tt(check.level === "ok" ? "OK" : check.level === "error" ? "Problem" : check.level === "warn" ? "Warning" : "Suggestion")} />{tt(check.text, check.params)}</div>{check.fix && check.level !== "ok" && <button disabled={disabled || (check.fix === "update" && !git.update)} onClick={() => void fix[check.fix!][1](check)}>{fix[check.fix][0]}</button>}</div>)}</div></div>; })}
      {recommended.length > 1 && <div className="ga-buttons"><button disabled={disabled} onClick={() => void setConfig(recommended, tt("Apply recommended settings"))}>{tt("Apply all recommended settings ({count})…", { count: recommended.length })}</button></div>}
    </div>
    <div className="ga-form"><h3>{tt("Git version")}</h3>
      <div className="gm-version"><span>{tt("Installed")}</span><code>{git.version}</code><span>{tt("Latest")}</span><code>{checking ? tt("Checking…") : latest ? latest.version : "—"}</code>{latest && <span className={`ga-badge ${latest.newer ? "gm-new" : ""}`}>{latest.newer ? tt("Update available") : tt("Up to date")}</span>}</div>
      {latestError && <p className="ga-preview ga-preview-error">{tt("The latest version could not be checked: {error}", { error: latestError })}</p>}
      {git.hint && <p className="ga-preview">{git.hint}</p>}
      <div className="ga-buttons"><button disabled={disabled || !git.update} title={git.update ?? undefined} onClick={() => void update()}>{tt("Update Git…")}</button><button disabled={checking} onClick={() => void checkAgain(true)}>{tt("Check again")}</button>{latest?.notes && <button onClick={() => void openUrl(latest.notes).catch((e) => setError(String(e)))}>{tt("Release notes")}</button>}</div>
    </div>
    <div className="ga-form"><h3>{tt("Database")}</h3>
      <div className="gm-stats"><span>{tt("Loose objects")}</span><b>{objects.loose} · {formatBytes(objects.looseBytes)}</b><span>{tt("Packs")}</span><b>{objects.packs} · {formatBytes(objects.packBytes)}</b><span>{tt("Packed objects")}</span><b>{objects.inPack}</b>{objects.garbage > 0 && <><span>{tt("Garbage files")}</span><b>{objects.garbage} · {formatBytes(objects.garbageBytes)}</b></>}<span>{tt("Commit graph")}</span><b>{overview.commitGraph ? tt("Yes") : tt("No")}</b><span>{tt("Background maintenance")}</span><b>{overview.background ? tt("On") : tt("Off")}</b></div>
      <div className="ga-buttons"><button disabled={disabled} onClick={() => void compress(false)}>{tt("Compress Git database…")}</button><button disabled={disabled} onClick={() => void compress(true)}>{tt("Compress thoroughly…")}</button><button disabled={disabled} onClick={() => void commitGraph()}>{tt("Speed up history…")}</button><button disabled={disabled} onClick={() => void background(!overview.background)}>{overview.background ? tt("Disable background maintenance…") : tt("Enable background maintenance…")}</button><button disabled={disabled} onClick={() => void run({ action: "verifyRepository" }, tt("Verify repository"), tt("Check every object and reference with git fsck --full. Nothing is changed."))}>{tt("Verify repository…")}</button></div>
    </div>
    <div className="ga-form"><h3>{tt("Lock files")}</h3>
      {overview.locks.length === 0 ? <p className="ga-preview">{tt("No lock files: no Git command holds the repository.")}</p> : <>
        <div className="ga-list">{overview.locks.map((lock) => <div className="ga-item" key={lock.path}><div><b>{lock.name}</b><span className="ga-badge">{formatAge(lock.ageSeconds)}</span><span className="ga-path">{lock.path}</span></div><button disabled={disabled} onClick={() => void deleteLocks([lock.path])}>{tt("Delete…")}</button></div>)}</div>
        {overview.gitProcesses ? <p className="ga-preview ga-preview-error">{tt("Git programs running now: {count}. A lock may still be in use.", { count: overview.gitProcesses })}</p> : null}
        {overview.locks.length > 1 && <button disabled={disabled} onClick={() => void deleteLocks(overview.locks.map((lock) => lock.path))}>{tt("Delete index.lock and other locks…")}</button>}
      </>}
      {overview.gcLog && <><p className="ga-preview ga-preview-error">{tt("gc.log: {log}", { log: overview.gcLog })}</p><button disabled={disabled} onClick={() => void clearGcLog()}>{tt("Clear gc.log…")}</button></>}
    </div>
    <div className="ga-form"><h3>{tt("Recover lost objects")}</h3>
      <p className="ga-preview">{tt("Finds dropped stashes, commits lost by a reset or rebase and file contents that were staged but never committed.")}</p>
      <div className="ga-buttons"><button disabled={disabled} onClick={() => void recover()}>{tt("Recover lost objects…")}</button>{lost && <button onClick={() => openPath(lost.folder)}>{tt("Open lost-found folder")}</button>}</div>
      {lost && (lost.commits.length === 0 ? <p className="ga-preview">{tt("No lost commits.")}</p> : <div className="ga-list">{lost.commits.map((commit) => <div className="ga-item" key={commit.id}><div><b>{commit.subject || commit.id.slice(0, 12)}</b><code>{commit.id.slice(0, 12)}</code>{commit.stash && <span className="ga-badge">{tt("Dropped stash")}</span>}<small>{commit.author} · {new Date(commit.time * 1000).toLocaleString()}</small></div><button disabled={disabled} onClick={() => void recoverCommit(commit.id, commit.stash)}>{tt("Create branch…")}</button></div>)}{lost.more > 0 && <p className="ga-preview">{tt("And {count} more in the lost-found folder.", { count: lost.more })}</p>}</div>)}
    </div>
    <div className="ga-form"><h3>{tt("Repository hooks")}</h3>
      <p className="ga-preview">{hooksMode === "none" ? tt("This repository has no hooks.") : tt("Hooks are programs that Git runs at a commit, merge, push and similar steps. Allow them only in a repository you trust. Its worktrees share the choice; a submodule has its own.")}</p>
      {hooksMode !== "none" && hooks && <><small className="ga-preview">{hooks.events.join(", ")}</small><label className="ga-check"><input type="checkbox" checked={hooksMode === "on"} disabled={disabled} onChange={(e) => void setGitHooks(hooks, e.target.checked).catch((error) => setError(String(error)))} />{tt("Run repository hooks")}</label></>}
    </div>
    <div className="ga-form"><h3>{tt("Configuration")}</h3>
      <div className="ga-buttons"><button onClick={() => A.editPaths([overview.config])}>{tt("Edit .git/config")}</button><button onClick={() => A.editPaths([overview.exclude])}>{tt("Edit local ignore rules")}</button>{overview.globalConfig && <button onClick={() => A.editPaths([overview.globalConfig!])}>{tt("Edit global Git config")}</button>}<button onClick={() => openPath(overview.gitDir)}>{tt("Open Git folder")}</button></div>
      <small className="ga-preview">{overview.gitDir}</small>
    </div>
  </>;
}
