import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import * as A from "../state/actions";
import { tt } from "../i18n";
import type { GitReference, Repository } from "../core/gitRepository";
import { formatAge } from "../core/gitMaintenance";
import { canCreate, canMerge, filterRequests, mergeReadiness, numberOfUrl, pinBranch, pullRequestBlockedText, requestNumber, secondsSince, type PullRequestAction, type PullRequestDetail, type PullRequestDraft, type PullRequestFilter, type PullRequestMethod, type PullRequestSummary } from "../core/gitPullRequests";
import { GitProgressBar, useGitProgress, type GitProgressSeed } from "./GitProgressBar";
import "./GitPullRequests.css";

type Props = {
  path: string;
  repository?: Repository;
  /** `new` opens the create form; a number selects that request. */
  initial?: string;
  onBusy: (busy: boolean) => void;
  onChanged: () => void;
  /** Shows the request's changes, from where it left its base to its head, in the commit details. */
  onCompare?: (base: string, head: string, number: number) => void;
  /** Runs a workspace action (push, pull, checkout, deleteBranch), on `ref` or the current branch. */
  onRun?: (action: string, ref?: GitReference) => Promise<void>;
};
type Form = { draft: PullRequestDraft; branch: string; base: string; title: string; body: string; isDraft: boolean };

const FILTERS: [PullRequestFilter, string][] = [["open", "All open"], ["review", "Needs my review"], ["mine", "Mine"], ["closed", "Closed"]];
const METHODS: [PullRequestMethod, string][] = [["merge", "Merge commit"], ["squash", "Squash"], ["rebase", "Rebase"]];
const INSTALL = { github: "https://cli.github.com/", gitlab: "https://gitlab.com/gitlab-org/cli#installation" };
const openUrl = (url: string) => import("@tauri-apps/plugin-opener").then(({ openUrl }) => openUrl(url)).catch((e) => A.notify(String(e), "error"));
const newId = () => `pr-${Date.now()}-${Math.random().toString(36).slice(2)}`;
const ago = (iso: string) => { const seconds = secondsSince(iso); return seconds === null ? "" : tt("{age} ago", { age: formatAge(seconds) }); };
const CHECK_ICON: Record<string, string> = { pass: "✓", fail: "✗", pending: "●", skipped: "–" };
const NOTE_KIND: Record<string, string> = { approved: "approved", changesRequested: "requested changes", reviewed: "reviewed" };

/** Repository tools › Pull requests: the requests of the repository on GitHub or GitLab, each one readable, reviewable and mergeable without a browser. */
export function GitPullRequests({ path, repository, initial, onBusy, onChanged, onCompare, onRun }: Props) {
  const [draft, setDraft] = useState<PullRequestDraft | null>(null);
  const [draftError, setDraftError] = useState("");
  const [filter, setFilter] = useState<PullRequestFilter>("open");
  const [items, setItems] = useState<PullRequestSummary[] | null>(null);
  const [listing, setListing] = useState(false);
  const [listError, setListError] = useState("");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<number | null>(initial && /^\d+$/.test(initial) ? Number(initial) : null);
  const [detail, setDetail] = useState<PullRequestDetail | null>(null);
  const [detailError, setDetailError] = useState("");
  const [creating, setCreating] = useState(initial === "new");
  const [form, setForm] = useState<Form | null>(null);
  const [formError, setFormError] = useState("");
  const [working, setWorking] = useState("");
  const [run, setRun] = useState<{ id: string; seed: GitProgressSeed } | null>(null);
  const [comment, setComment] = useState("");
  const [method, setMethod] = useState<PullRequestMethod>("merge");
  const [deleteBranch, setDeleteBranch] = useState(true);
  const [merged, setMerged] = useState<{ head: string; base: string } | null>(null);
  const progress = useGitProgress(run?.id ?? null, run?.seed);
  const listTicket = useRef(0);
  const detailTicket = useRef(0);
  const listRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const commentRef = useRef<HTMLTextAreaElement>(null);
  const provider = draft?.provider ?? null;
  const gitlab = provider === "gitlab";
  const ready = !!provider && !!draft?.available;
  const busy = !!working;
  const number = (value: number) => requestNumber(value, provider);
  const pick = (github: string, gitlabText: string, values?: Record<string, string | number>) => tt(gitlab ? gitlabText : github, values);

  const loadDraft = useCallback(async () => {
    try { setDraft(await invoke<PullRequestDraft>("git_pr_draft", { path, branch: null })); setDraftError(""); }
    catch (e) { setDraftError(String(e)); }
  }, [path]);
  useEffect(() => { void loadDraft(); }, [loadDraft, repository?.token]);

  const loadList = useCallback(async (fresh: boolean) => {
    const ticket = ++listTicket.current;
    setListing(true);
    try {
      const value = await invoke<PullRequestSummary[]>("git_pr_requests", { path, filter, fresh });
      if (ticket === listTicket.current) { setItems(value); setListError(""); }
    } catch (e) { if (ticket === listTicket.current) { setItems([]); setListError(String(e)); } }
    finally { if (ticket === listTicket.current) setListing(false); }
  }, [path, filter]);
  useEffect(() => { if (ready) void loadList(false); }, [ready, loadList]);

  const loadDetail = useCallback(async (value: number) => {
    const ticket = ++detailTicket.current;
    setDetailError("");
    try { const next = await invoke<PullRequestDetail>("git_pr_detail", { path, number: value }); if (ticket === detailTicket.current) setDetail(next); }
    catch (e) { if (ticket === detailTicket.current) { setDetail(null); setDetailError(String(e)); } }
  }, [path]);
  useEffect(() => { setDetail(null); setComment(""); if (ready && selected !== null) void loadDetail(selected); }, [ready, selected, loadDetail]);

  const shown = useMemo(() => pinBranch(filterRequests(items ?? [], query), draft?.branch ?? null), [items, query, draft?.branch]);
  useEffect(() => { if (!creating && selected === null && shown.length) setSelected(shown[0].number); }, [creating, selected, shown]);
  const own = items?.find((item) => item.head === draft?.branch && (item.state === "open" || item.state === "draft"));

  const prepare = useCallback(async (branch: string | null, keep?: Form) => {
    setFormError("");
    try {
      const value = await invoke<PullRequestDraft>("git_pr_draft", { path, branch });
      setForm(keep ? { ...keep, draft: value } : { draft: value, branch: value.branch ?? "", base: value.base ?? value.bases[0] ?? "", title: value.title, body: value.body, isDraft: false });
    } catch (e) { setFormError(String(e)); }
  }, [path]);
  useEffect(() => { if (creating && ready && !form) void prepare(null); }, [creating, ready, form, prepare]);
  const startCreate = () => { setCreating(true); setForm(null); setMerged(null); };

  /** Runs `work` with the tools' progress bar; the error stays next to what failed. */
  const busyWith = async <T,>(label: string, work: (id: string) => Promise<T>, onError: (text: string) => void, cancellable = true): Promise<T | undefined> => {
    if (busy) return undefined;
    const id = newId();
    setWorking(label); onBusy(true);
    setRun({ id, seed: { operation: "custom", phase: label, cancellable } });
    try { return await work(id); }
    catch (e) { onError(String(e)); return undefined; }
    finally { setRun(null); setWorking(""); onBusy(false); }
  };

  const act = async (item: PullRequestSummary, action: PullRequestAction, label: string): Promise<boolean> => {
    setDetailError("");
    const done = await busyWith(label, async (id) => { await invoke<string>("git_pr_action", { path, id, number: item.number, action }); return true; }, setDetailError);
    if (done) A.notify(tt("{label} {number}: done", { label, number: number(item.number) }), "success");
    void loadList(true);
    if (selected === item.number) void loadDetail(item.number);
    onChanged();
    return !!done;
  };

  const merge = async (auto: boolean) => {
    if (!detail) return;
    const how = method === "squash" ? tt("All its commits become one commit on {base}.", { base: detail.base })
      : method === "rebase" ? tt("Its commits are replayed onto {base}, without a merge commit.", { base: detail.base })
      : tt("A merge commit joins it into {base}.", { base: detail.base });
    const lines = [
      how,
      deleteBranch ? tt("{branch} is deleted on the remote afterwards.", { branch: detail.head }) : "",
      auto ? tt("The service merges it by itself once the required checks pass.") : "",
    ].filter(Boolean).join("\n\n");
    const title = auto ? tt("Merge {number} when checks pass?", { number: number(detail.number) }) : tt("Merge {number} into {base}?", { number: number(detail.number), base: detail.base });
    if (!await A.confirm(title, `${detail.title}\n\n${lines}`, auto ? tt("Merge when checks pass") : tt("Merge"))) return;
    const done = await act(detail, { action: "merge", method, deleteBranch, auto, head: detail.headSha || null }, auto ? tt("Enable auto-merge") : tt("Merge"));
    if (done && !auto && detail.head === repository?.branch) setMerged({ head: detail.head, base: detail.base });
  };
  const confirmAndAct = async (item: PullRequestSummary, action: PullRequestAction, label: string, question: string, danger = false) => {
    if (await A.confirm(question, item.title, label, danger)) await act(item, action, label);
  };
  const send = async (kind: "comment" | "requestChanges") => {
    if (!detail || !comment.trim()) return;
    if (await act(detail, { action: kind, body: comment }, kind === "comment" ? tt("Comment") : tt("Request changes"))) setComment("");
  };
  const review = async (item: PullRequestSummary) => {
    if (!onCompare) return;
    const fetched = await busyWith(tt("Fetching {number}", { number: number(item.number) }), () => invoke<{ base: string; head: string }>("git_pr_fetch", { path, number: item.number, base: item.base }), setDetailError, false);
    if (fetched) onCompare(fetched.base, fetched.head, item.number);
  };
  const copy = (text: string) => void invoke("clip_set_text", { text }).then(() => A.notify(tt("Copied {text}", { text }), "success")).catch((e) => setDetailError(String(e)));
  const branchRef = (name: string) => repository?.refs.find((ref) => ref.kind === "branch" && ref.name === name);
  const runWorkspace = async (action: string, ref?: GitReference) => { if (onRun) { await onRun(action, ref); await loadDraft(); } };

  const submit = async () => {
    if (!form) return;
    setFormError("");
    const request = { branch: form.branch, base: form.base, title: form.title, body: form.body, draft: form.isDraft };
    const url = await busyWith(pick("Creating pull request", "Creating merge request"), (id) => invoke<string>("git_pr_create", { path, id, request }), setFormError);
    if (!url) return;
    A.notify(tt("Created {url}", { url }), "success", { label: tt("Open in browser"), run: () => void openUrl(url) });
    setCreating(false); setForm(null); setFilter("open");
    const created = numberOfUrl(url);
    if (created !== null) setSelected(created);
    void loadList(true); void loadDraft();
  };

  const move = (step: number) => {
    if (!shown.length) return;
    const at = shown.findIndex((item) => item.number === selected);
    const next = shown[Math.max(0, Math.min(shown.length - 1, (at < 0 ? -1 : at) + step))];
    setCreating(false); setSelected(next.number);
    listRef.current?.querySelector(`[data-number="${next.number}"]`)?.scrollIntoView({ block: "nearest" });
  };
  const onListKey = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const item = shown.find((value) => value.number === selected);
    const handled = (() => {
      switch (e.key) {
        case "j": case "ArrowDown": move(1); return true;
        case "k": case "ArrowUp": move(-1); return true;
        case "Enter": case "o": if (item) void openUrl(item.url); return true;
        case "d": if (item && !busy) void review(item); return true;
        case "m": if (detail && !busy && canMerge(detail)) void merge(false); return true;
        case "a": if (detail && !busy && detail.state === "open") void confirmAndAct(detail, { action: "approve" }, tt("Approve"), tt("Approve {number}?", { number: number(detail.number) })); return true;
        case "c": commentRef.current?.focus(); return true;
        case "N": startCreate(); return true;
        case "/": searchRef.current?.focus(); return true;
        case "f": setFilter(FILTERS[(FILTERS.findIndex(([value]) => value === filter) + 1) % FILTERS.length][0]); setSelected(null); return true;
        default: return false;
      }
    })();
    if (handled) { e.preventDefault(); e.stopPropagation(); }
  };

  if (draftError) return <p className="ga-error" role="alert">{draftError}</p>;
  if (!draft) return <p className="ga-notice">{tt("Loading…")}</p>;
  if (!provider) return <p className="ga-notice">{tt("The remote of this branch is not on GitHub or GitLab, so Gall has no tool for its pull requests.")}</p>;
  if (!draft.available) return <div className="ga-form">
    <p className="ga-preview">{gitlab ? tt("Install the GitLab CLI (glab) and sign in with `glab auth login` to use merge requests.") : tt("Install the GitHub CLI (gh) and sign in with `gh auth login` to use pull requests.")}</p>
    <div className="ga-buttons"><button onClick={() => void openUrl(INSTALL[provider])}>{tt("How to install")}</button><button onClick={() => void loadDraft()}>{tt("Check again")}</button></div>
  </div>;

  const blockedText = (value: PullRequestDraft) => value.blocked ? tt(pullRequestBlockedText(value.blocked), { branch: value.branch ?? "", count: value.ahead }) : "";
  const pushable = (value: PullRequestDraft) => (value.blocked === "notPushed" || value.blocked === "unpushedCommits") && value.branch === repository?.branch && !!onRun;
  const readiness = detail ? mergeReadiness(detail) : null;
  const open = detail?.state === "open" || detail?.state === "draft";
  const waitable = !!detail && detail.state === "open" && !detail.autoMerge && (detail.checks === "pending" || detail.mergeState === "checking" || detail.mergeState === "blocked" || detail.mergeState === "behind" || detail.review === "required");
  const branches = repository?.refs.filter((ref) => ref.kind === "branch").map((ref) => ref.name) ?? [];

  return <div className="gpr">
    <div className="gpr-bar">
      <strong>{pick("Pull requests", "Merge requests")}{draft.repository && <span className="gpr-dim"> · {draft.repository}</span>}</strong>
      <div className="gpr-filters" role="group" aria-label={tt("Show")}>{FILTERS.map(([value, label]) => <button key={value} className={value === filter ? "on" : ""} aria-pressed={value === filter} disabled={busy} onClick={() => { setFilter(value); setSelected(null); setCreating(false); }}>{tt(label)}</button>)}</div>
      <input ref={searchRef} className="gpr-search" aria-label={tt("Filter requests")} placeholder={tt("Filter: title, author, branch, label…")} value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape" && query) { e.preventDefault(); e.stopPropagation(); setQuery(""); } if (e.key === "Enter" || e.key === "ArrowDown") { e.preventDefault(); listRef.current?.focus(); } }} spellCheck={false} />
      <button disabled={busy || listing} onClick={() => { void loadList(true); if (selected !== null) void loadDetail(selected); }}>{listing ? tt("Loading…") : tt("Refresh")}</button>
      <button className="primary" disabled={busy} onClick={startCreate}>{pick("New pull request", "New merge request")}</button>
    </div>
    {!own && !creating && draft.branch && (filter === "open" || filter === "mine") && items && draft.blocked !== "detached" && draft.blocked !== "defaultBranch" && <div className="gpr-suggest">
      <span>{pick("{branch} has no open pull request yet.", "{branch} has no open merge request yet.", { branch: draft.branch })}</span>
      {draft.blocked && pushable(draft) ? <button disabled={busy} onClick={() => void runWorkspace("push").then(startCreate)}>{tt("Push and create…")}</button> : <button disabled={busy || !!draft.blocked} onClick={startCreate}>{tt("Create…")}</button>}
    </div>}
    {merged && <div className="gpr-suggest gpr-ok">
      <span>{tt("Merged. {branch} is done; continue on {base}:", { branch: merged.head, base: merged.base })}</span>
      <button disabled={busy || !branchRef(merged.base) || !onRun} onClick={() => void (async () => { await runWorkspace("checkout", branchRef(merged.base)); await runWorkspace("pull"); })()}>{tt("Switch to {base} and pull", { base: merged.base })}</button>
      <button disabled={busy || !branchRef(merged.head) || !onRun || repository?.branch === merged.head} onClick={() => void runWorkspace("deleteBranch", branchRef(merged.head)).then(() => setMerged(null))}>{tt("Delete local {branch}…", { branch: merged.head })}</button>
      <button onClick={() => setMerged(null)}>{tt("Dismiss")}</button>
    </div>}
    {listError && <p className="ga-error" role="alert">{listError}</p>}
    {run && progress && <GitProgressBar progress={progress} onCancel={run.seed.cancellable ? () => void invoke("git_custom_cancel", { id: run.id }) : undefined} cancelLabel={tt("Cancel operation")} />}
    <div className="gpr-main">
      <div className="gpr-list" ref={listRef} tabIndex={0} role="listbox" aria-label={pick("Pull requests", "Merge requests")} onKeyDown={onListKey}>
        {items === null ? <p className="ga-notice">{tt("Loading…")}</p> : !shown.length ? <p className="ga-notice">{query ? tt("No request matches the filter.") : filter === "review" ? tt("Nothing waits for your review.") : tt("No requests here.")}</p>
          : shown.map((item) => <div key={item.number} data-number={item.number} role="option" aria-selected={!creating && item.number === selected} className={`gpr-row${!creating && item.number === selected ? " on" : ""}`} onClick={() => { setCreating(false); setSelected(item.number); listRef.current?.focus(); }}>
            <div className="gpr-row-title"><code>{number(item.number)}</code><b title={item.title}>{item.title}</b></div>
            <div className="gpr-row-meta">
              {item.head === draft.branch && <span className="ga-badge gpr-accent">{tt("This branch")}</span>}
              {item.state !== "open" && <span className={`ga-badge gpr-state-${item.state}`}>{tt(item.state === "draft" ? "Draft" : item.state === "merged" ? "Merged" : item.state === "closed" ? "Closed" : item.state)}</span>}
              {item.checks && <span className={`gpr-check gpr-${item.checks}`} title={tt(item.checks === "pass" ? "Checks pass" : item.checks === "fail" ? "Checks fail" : "Checks running")}>{CHECK_ICON[item.checks]}</span>}
              {item.review === "approved" && <span className="ga-badge gpr-pass">{tt("Approved")}</span>}
              {item.review === "changesRequested" && <span className="ga-badge gpr-fail">{tt("Changes requested")}</span>}
              {item.conflicts && <span className="ga-badge gpr-fail">{tt("Conflicts")}</span>}
              <span className="gpr-dim">{item.author} · {item.head} → {item.base}{item.updated && ` · ${ago(item.updated)}`}</span>
              {item.additions !== null && <span className="gpr-diffstat"><i className="gpr-add">+{item.additions}</i> <i className="gpr-del">−{item.deletions ?? 0}</i></span>}
            </div>
          </div>)}
      </div>
      <div className="gpr-detail">
        {creating ? <div className="ga-form gpr-create">
          <h3>{pick("New pull request", "New merge request")}</h3>
          {formError && <p className="ga-error" role="alert">{formError}</p>}
          {!form ? <p className="ga-notice">{tt("Loading…")}</p> : <>
            <div className="gpr-row-fields">
              <label>{tt("From branch")}<select value={form.branch} disabled={busy} onChange={(e) => void prepare(e.target.value)}>{(branches.includes(form.branch) ? branches : [form.branch, ...branches]).filter(Boolean).map((name) => <option key={name} value={name}>{name}</option>)}</select></label>
              <span className="gpr-arrow">→</span>
              <label>{tt("Into")}<select value={form.base} disabled={busy} onChange={(e) => setForm({ ...form, base: e.target.value })}>{(form.draft.bases.includes(form.base) || !form.base ? form.draft.bases : [form.base, ...form.draft.bases]).map((name) => <option key={name} value={name}>{name}</option>)}</select></label>
            </div>
            {form.draft.blocked && !canCreate(form.draft, form.branch, form.base, form.title || "x") && <p className="ga-preview ga-preview-error">{blockedText(form.draft)}{pushable(form.draft) && <> <button disabled={busy} onClick={() => void runWorkspace("push").then(() => prepare(form.branch, form))}>{tt("Push {branch}", { branch: form.branch })}</button></>}</p>}
            {form.base === form.branch && <p className="ga-preview ga-preview-error">{tt("{branch} cannot go into itself. Choose another base branch.", { branch: form.branch })}</p>}
            <label>{tt("Title")}<input value={form.title} disabled={busy} onChange={(e) => setForm({ ...form, title: e.target.value })} spellCheck /></label>
            <label>{tt("Description")}<textarea className="gpr-body" value={form.body} disabled={busy} onChange={(e) => setForm({ ...form, body: e.target.value })} spellCheck /></label>
            <small className="ga-preview">{[
              form.draft.template && tt("Starts from the repository's template {file}.", { file: form.draft.template }),
              form.draft.issue !== null && tt("Closes #{issue} when merged: the branch name refers to it.", { issue: form.draft.issue }),
              tt("{program} creates it with your account on {remote}.", { program: form.draft.program ?? "", remote: form.draft.repository ?? form.draft.remote ?? "" }),
            ].filter(Boolean).join(" ")}</small>
            <label className="ga-check"><input type="checkbox" checked={form.isDraft} disabled={busy} onChange={(e) => setForm({ ...form, isDraft: e.target.checked })} />{tt("Create as draft (not ready for review yet)")}</label>
            <div className="ga-buttons">
              <button className="primary" disabled={busy || !canCreate(form.draft, form.branch, form.base, form.title)} onClick={() => void submit()}>{form.isDraft ? tt("Create draft") : tt("Create")}</button>
              <button disabled={busy} onClick={() => { setCreating(false); setForm(null); }}>{tt("Cancel")}</button>
            </div>
          </>}
        </div>
        : detailError && !detail ? <p className="ga-error" role="alert">{detailError}</p>
        : !detail ? <p className="ga-notice">{selected === null ? tt("Select a request.") : tt("Loading…")}</p>
        : <div className="gpr-view">
          <h3><code>{number(detail.number)}</code> {detail.title}</h3>
          <p className="gpr-dim">{[detail.author, `${detail.head} → ${detail.base}`, detail.changedFiles !== null && tt("{count} files changed", { count: detail.changedFiles }), detail.additions !== null && `+${detail.additions} −${detail.deletions ?? 0}`, detail.updated && tt("updated {age}", { age: ago(detail.updated) })].filter(Boolean).join(" · ")}</p>
          {!!detail.labels.length && <p className="gpr-labels">{detail.labels.map((label) => <span key={label} className="ga-badge">{label}</span>)}</p>}
          {readiness && <p className={`gpr-ready gpr-tone-${readiness.tone}`} role="status">{tt(readiness.text)}{detail.mergeDetail && readiness.tone !== "ok" && <span className="gpr-dim"> ({detail.mergeDetail})</span>}</p>}
          {detailError && <p className="ga-error" role="alert">{detailError}</p>}
          {detail.state === "open" && <div className="gpr-merge">
            <select aria-label={tt("Merge method")} value={method} disabled={busy} onChange={(e) => setMethod(e.target.value as PullRequestMethod)}>{METHODS.map(([value, label]) => <option key={value} value={value}>{tt(label)}</option>)}</select>
            <label className="ga-check"><input type="checkbox" checked={deleteBranch} disabled={busy} onChange={(e) => setDeleteBranch(e.target.checked)} />{tt("Delete branch")}</label>
            <button className="primary" disabled={busy || !canMerge(detail)} onClick={() => void merge(false)}>{tt("Merge…")}</button>
            {waitable && <button disabled={busy} onClick={() => void merge(true)}>{tt("Merge when checks pass…")}</button>}
          </div>}
          <div className="ga-buttons gpr-actions">
            {onCompare && <button disabled={busy} onClick={() => void review(detail)} title={tt("Fetch the request and show its changes in Gall")}>{tt("Review changes")}</button>}
            {detail.state === "open" && <button disabled={busy} onClick={() => void confirmAndAct(detail, { action: "approve" }, tt("Approve"), tt("Approve {number}?", { number: number(detail.number) }))}>{tt("Approve…")}</button>}
            {open && <button disabled={busy} onClick={() => void act(detail, { action: "checkout" }, tt("Check out"))} title={tt("Switch to the request's branch, fetching it when needed")}>{tt("Check out")}</button>}
            {detail.state === "draft" && <button disabled={busy} onClick={() => void act(detail, { action: "ready" }, tt("Ready for review"))}>{tt("Ready for review")}</button>}
            {detail.state === "open" && <button disabled={busy} onClick={() => void act(detail, { action: "draft" }, tt("Convert to draft"))}>{tt("Convert to draft")}</button>}
            {open && <button className="danger" disabled={busy} onClick={() => void confirmAndAct(detail, { action: "close" }, tt("Close"), tt("Close {number} without merging?", { number: number(detail.number) }), true)}>{tt("Close…")}</button>}
            {detail.state === "closed" && <button disabled={busy} onClick={() => void act(detail, { action: "reopen" }, tt("Reopen"))}>{tt("Reopen")}</button>}
            <button onClick={() => void openUrl(detail.url)}>{tt("Open in browser")}</button>
            <button onClick={() => copy(detail.url)}>{tt("Copy link")}</button>
          </div>
          {!!detail.checksList.length && <section className="gpr-section"><h4>{tt("Checks")}</h4>{detail.checksList.map((check, index) => <div key={`${check.name}-${index}`} className="gpr-check-row"><span className={`gpr-check gpr-${check.state}`}>{CHECK_ICON[check.state] ?? "•"}</span>{check.url ? <a href={check.url} onClick={(e) => { e.preventDefault(); void openUrl(check.url); }}>{check.name}</a> : <span>{check.name}</span>}</div>)}</section>}
          <section className="gpr-section"><h4>{tt("Description")}</h4>{detail.body.trim() ? <pre className="gpr-text">{detail.body.trim()}</pre> : <p className="gpr-dim">{tt("No description.")}</p>}</section>
          {!!detail.notes.length && <section className="gpr-section"><h4>{tt("Conversation")}</h4>{detail.notes.map((note, index) => <div key={index} className="gpr-note"><div><b>{note.author}</b>{NOTE_KIND[note.kind] && <span className={`ga-badge gpr-${note.kind === "approved" ? "pass" : note.kind === "changesRequested" ? "fail" : "dim"}`}>{tt(NOTE_KIND[note.kind])}</span>}<span className="gpr-dim">{ago(note.at)}</span></div>{note.body.trim() && <pre className="gpr-text">{note.body.trim()}</pre>}</div>)}</section>}
          <section className="gpr-section gpr-reply">
            <textarea ref={commentRef} aria-label={tt("Comment")} placeholder={tt("Write a comment…")} value={comment} disabled={busy} onChange={(e) => setComment(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); void send("comment"); } else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); listRef.current?.focus(); } }} />
            <div className="ga-buttons">
              <button disabled={busy || !comment.trim()} onClick={() => void send("comment")}>{tt("Comment")}</button>
              {!gitlab && detail.state === "open" && <button disabled={busy || !comment.trim()} onClick={() => void send("requestChanges")}>{tt("Request changes")}</button>}
            </div>
          </section>
        </div>}
      </div>
    </div>
    <p className="gpr-keys">{tt("j/k move · Enter open in browser · d review changes · m merge · a approve · c comment · N new · / filter · f next list")}</p>
  </div>;
}
