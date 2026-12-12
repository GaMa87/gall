import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getState, type MenuItem } from "../state/store";
import * as A from "../state/actions";
import { tt } from "../i18n";
import { api } from "../api/ipc";
import { gitPanelKey } from "../core/gitCommands";
import { defaultRemote, type GitSubmodule, type Repository } from "../core/gitRepository";
import { checkoutName, hasSubmodules, isOpenable, parentRepository, treeLines, visibleRepositories, type RepositoryCheckout, type SubmoduleEntry } from "../core/gitSubmodules";
import { createProgressId } from "../core/gitProgress";
import { elementAnchor, eventAnchor, type Anchor } from "../core/anchor";
import { useCheckouts, worktreeMenu } from "../state/gitWorktree";
import { useGitKeys } from "../state/gitKeys";
import { WorktreeBadges } from "./GitWorktrees";
import { RepoMark } from "./RepoPicker";
import { Icon } from "./Icon";

type Props = {
  /** The opened repository, which records the top-level submodules. */
  mainPath: string; entries: SubmoduleEntry[];
  /** The repository the workspace shows. */
  shown: string;
  reloadKey: unknown; busy: boolean; onBusy: (busy: boolean) => void; onChanged: () => void; onShow: (path: string) => void; onTools: () => void;
};
type Row = { path: string; name: string; label: string; depth: number; entry: SubmoduleEntry | null };

/** The Submodules tab of the Git sidebar: the submodules of the opened repository at every depth, each with what it is at. */
export function GitSubmoduleList({ mainPath, entries, shown, reloadKey, busy, onBusy, onChanged, onShow, onTools }: Props) {
  const [selected, setSelected] = useState(shown);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [error, setError] = useState("");
  // The network job of a row; its ↻ stops it.
  const [job, setJob] = useState<{ path: string; id: string } | null>(null);
  const activeJob = useRef<string | null>(null);
  const keyCaps = useGitKeys();
  useEffect(() => () => { if (activeJob.current) void invoke("git_network_cancel", { id: activeJob.current }); }, []);
  const rows = useMemo<Row[]>(() => visibleRepositories(entries, collapsed).map((entry) => ({ path: entry.path, name: entry.name, label: entry.label, depth: entry.depth + 1, entry })), [entries, collapsed]);
  // Asked after the tree is on screen, one row after the other.
  const checkouts = useCheckouts(useMemo(() => rows.filter((row) => !row.entry || isOpenable(row.entry)).map((row) => row.path), [rows]), reloadKey);

  const usable = (row: Row) => !row.entry || isOpenable(row.entry);
  const toggle = (row: Row, close?: boolean) => {
    if (!row.entry || !hasSubmodules(entries, row.entry)) return;
    setCollapsed((old) => { const next = new Set(old); if (close ?? !old.has(row.label)) next.add(row.label); else next.delete(row.label); return next; });
  };
  const show = (row: Row) => { if (!busy && usable(row) && row.path !== shown) onShow(row.path); };
  /** Runs one action of a row; a started job can be stopped with the button of the row. */
  const act = async (row: Row, work: (start: () => string) => Promise<boolean>) => {
    if (busy || activeJob.current) return;
    onBusy(true); setError("");
    let changed = false;
    try {
      changed = await work(() => { const id = createProgressId("submodule"); activeJob.current = id; setJob({ path: row.path, id }); return id; });
    } catch (e) { changed = true; setError(`${row.name}: ${String(e)}`); }
    finally { activeJob.current = null; setJob(null); onBusy(false); if (changed) onChanged(); }
  };
  const fetchRow = (row: Row) => {
    if (!usable(row)) return;
    void act(row, async (start) => {
      const repository = await invoke<Repository>("git_repository", { path: row.path });
      const remote = defaultRemote(repository);
      if (!remote) { A.notify(tt("{name} has no remote to fetch from.", { name: row.name }), "warn"); return false; }
      await invoke<string>("git_network", { path: row.path, id: start(), remote: remote.name, action: "fetch", expected: repository.token, lease: null, branchName: null });
      A.notify(tt("Fetched {name} from {remote}", { name: row.name, remote: remote.name }), "success");
      return true;
    });
  };
  /** Checks out the commit the parent repository records; a missing checkout is initialized. */
  const updateRow = (row: Row) => {
    const entry = row.entry;
    if (!entry || entry.state === "unsupportedPath" || entry.state === "current") return;
    void act(row, async (start) => {
      const path = parentRepository(entries, entry)?.path ?? mainPath;
      const parent = await invoke<{ token: string; submodules: GitSubmodule[] }>("git_advanced", { path, commit: null });
      const module = parent.submodules.find((item) => item.path === entry.name);
      if (!module) return true;
      const init = module.state === "notInitialized", title = init ? tt("Initialize submodule") : tt("Update submodule");
      if (!await A.confirm(title, tt("Update {path} to {value}.\n\nSource: {url}\n\nThis may access the network. Local edits are preserved by refusing a dirty submodule.", { path: entry.label, value: module.id.slice(0, 12), url: module.url }), title)) return false;
      await invoke<string>("git_advanced_action", { path, request: { action: init ? "initSubmodule" : "updateSubmodule", file: module.path }, expected: parent.token, id: start() });
      return true;
    });
  };
  const cap = (key: string) => keyCaps.cap("submodules", key) || undefined;
  const menu = (row: Row): MenuItem[] => [
    { label: tt("Show in the Git workspace"), keyCap: cap(" "), disabled: busy || !usable(row) || row.path === shown, run: () => show(row) },
    { label: tt("Fetch remote"), keyCap: cap("f"), disabled: busy || !usable(row), run: () => fetchRow(row) },
    ...(row.entry && row.entry.state !== "unsupportedPath" ? [{ label: row.entry.state === "notInitialized" ? tt("Initialize…") : tt("Update to the recorded commit…"), keyCap: cap("u"), disabled: busy || row.entry.state === "current", run: () => updateRow(row) }] : []),
    { label: tt("Submodules in Repository tools"), disabled: busy, run: onTools },
    ...(usable(row) ? [{ separator: true }, ...worktreeMenu(row.path)] : []),
  ];
  const openMenu = (row: Row, anchor: Anchor) => { setSelected(row.path); A.showMenuAt(anchor, menu(row)); };
  const keys = (e: React.KeyboardEvent<HTMLElement>, row: Row) => {
    const handled = () => { e.preventDefault(); e.stopPropagation(); };
    if (busy) return;
    if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) { handled(); openMenu(row, elementAnchor(e.currentTarget)); return; }
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") { handled(); toggle(row, e.key === "ArrowLeft"); return; }
    const key = gitPanelKey(["submodules"], e, getState().settings?.shortcuts ?? {});
    if (key === " " || key === "Enter") { handled(); show(row); }
    else if (key === "f") { handled(); fetchRow(row); }
    else if (key === "u") { handled(); updateRow(row); }
    else if (key === "t" || key === "e") {
      handled();
      if (!usable(row)) return;
      if (key === "t") api.openTerminal(row.path).catch(A.fail); else A.openOverlay({ type: "openWith", paths: [row.path], mode: "editor" });
    }
  };
  /** What the repository is at: its branch, else a tag at its commit, else the commit. */
  const at = (row: Row, checkout: RepositoryCheckout | null | undefined) => {
    if (row.entry && !isOpenable(row.entry)) return <span className="gg-repo-at gg-repo-missing">{row.entry.state === "notInitialized" ? tt("not initialized") : tt("unsupported path")}</span>;
    if (!checkout) return null;
    const { kind, text } = checkoutName(checkout), moved = row.entry?.state === "differentCommit";
    return <span className={`gg-repo-at gg-ref-${kind} ${moved ? "gg-repo-moved" : ""}`} title={[kind === "branch" ? tt("On branch {name}", { name: text }) : kind === "tag" ? tt("At tag {name}", { name: text }) : tt("Detached HEAD"), checkout.head.slice(0, 12), moved ? tt("Not at the commit its repository records") : ""].filter(Boolean).join("\n")}>
      {moved && <b aria-hidden="true">≠</b>}<Icon name={kind === "branch" ? "gitBranch" : kind === "tag" ? "tag" : "gitCommit"} size={12} /><span>{text || tt("No commits yet")}</span>
    </span>;
  };
  const indent = (depth: number) => 12 + depth * 16;
  const item = (row: Row, label: string, prefix: string) => {
    const nested = !!row.entry && hasSubmodules(entries, row.entry), open = nested && !collapsed.has(row.label), running = job?.path === row.path;
    const checkout = checkouts.get(row.path);
    return <div key={row.path} className="gg-side-item gg-repo-item" onContextMenu={(e) => { e.preventDefault(); e.stopPropagation(); openMenu(row, eventAnchor(e)); }}>
      <button className={`gg-side-row gg-repo-row ${row.path === shown ? "current" : ""} ${selected === row.path ? "selected" : ""}`} style={{ paddingInlineStart: indent(Math.max(0, row.depth - 1)) }} disabled={busy} title={row.path}
        aria-current={row.path === shown ? "true" : undefined} aria-expanded={nested ? open : undefined}
        onFocus={() => setSelected(row.path)} onClick={() => setSelected(row.path)} onDoubleClick={() => show(row)} onKeyDown={(e) => keys(e, row)}>
        <span className="gg-repo-name">
          <RepoMark depth={row.depth} />
          <span className="gg-name">{prefix && <span className="gg-repo-dir">{prefix}</span>}{label}</span>
          {nested && <i className={`gg-repo-caret ${open ? "open" : ""}`} aria-hidden="true" onDoubleClick={(e) => e.stopPropagation()} onClick={(e) => { e.stopPropagation(); toggle(row); }}><Icon name="chevronRight" size={11} /></i>}
        </span>
        <small className="gg-repo-meta">
          {!row.entry || isOpenable(row.entry) ? <WorktreeBadges state={checkout} /> : <span />}
          {at(row, checkout)}
        </small>
      </button>
      <span className={`gg-repo-actions ${running ? "running" : ""}`}>
        {running
          ? <button aria-label={tt("Cancel remote operation")} title={tt("Cancel remote operation")} onClick={() => void invoke("git_network_cancel", { id: job.id })}><span className="spinner" /></button>
          : usable(row)
            ? <button disabled={busy} aria-label={tt("Fetch {name}", { name: row.name })} title={tt("Fetch {name}", { name: row.name })} onClick={() => fetchRow(row)}><Icon name="refresh" size={13} /></button>
            : row.entry?.state === "notInitialized" && <button disabled={busy} aria-label={tt("Initialize submodule")} title={tt("Initialize submodule")} onClick={() => updateRow(row)}><Icon name="download" size={13} /></button>}
        <button disabled={busy} aria-haspopup="menu" aria-label={tt("Actions for {name}", { name: row.name })} title={tt("Actions (right-click or Shift+F10)")} onClick={(e) => openMenu(row, elementAnchor(e.currentTarget))}>⋯</button>
      </span>
    </div>;
  };
  const rowOf = new Map(rows.map((row) => [row.path, row]));
  return <>
    {error && <p className="gg-empty gg-worktree-error" role="alert">{error}</p>}
    {treeLines(rows.map((row) => row.entry!)).map((line) => line.kind === "dir"
      ? <h3 key={line.key} className="gg-repo-folder" style={{ paddingInlineStart: indent(line.depth) + 6 }}><Icon name="folder" size={11} />{line.dir}</h3>
      : item(rowOf.get(line.entry.path)!, line.base, line.grouped ? "" : line.dir))}
  </>;
}
