/**
 * Pull requests (GitHub) and merge requests (GitLab) through `gh` or `glab` (WN-50): the shapes the
 * backend (`gall-core` `fs::gitpr`) returns and the wording the request view derives from them.
 */
export type PullRequestProvider = "github" | "gitlab";
export type PullRequestBlocked = "detached" | "defaultBranch" | "notPushed" | "unpushedCommits";
export type PullRequestDraft = {
  provider: PullRequestProvider | null;
  program: string | null;
  available: boolean;
  remote: string | null;
  /** `owner/repo` of the repository that receives the request. */
  repository: string | null;
  branch: string | null;
  base: string | null;
  /** Branches of the receiving remote, the possible bases. */
  bases: string[];
  title: string;
  body: string;
  /** The repository's request template the description starts from. */
  template: string | null;
  /** The issue the branch name refers to; the description closes it. */
  issue: number | null;
  blocked: PullRequestBlocked | null;
  ahead: number;
};
export type PullRequestFilter = "review" | "mine" | "open" | "closed";
export type PullRequestSummary = {
  number: number;
  title: string;
  state: "open" | "draft" | "closed" | "merged" | string;
  url: string;
  author: string;
  head: string;
  base: string;
  headSha: string;
  updated: string;
  checks: "pass" | "fail" | "pending" | null;
  review: "approved" | "changesRequested" | "required" | null;
  conflicts: boolean;
  additions: number | null;
  deletions: number | null;
  labels: string[];
};
export type PullRequestCheck = { name: string; state: "pass" | "fail" | "pending" | "skipped" | string; url: string };
export type PullRequestNote = { author: string; kind: "comment" | "approved" | "changesRequested" | "reviewed" | string; body: string; at: string };
export type PullRequestDetail = PullRequestSummary & {
  body: string;
  created: string;
  checksList: PullRequestCheck[];
  notes: PullRequestNote[];
  changedFiles: number | null;
  mergeState: "clean" | "conflicts" | "blocked" | "behind" | "unstable" | "draft" | "checking" | null;
  mergeDetail: string | null;
  autoMerge: boolean;
};
export type PullRequestMethod = "merge" | "squash" | "rebase";
export type PullRequestAction =
  | { action: "merge"; method: PullRequestMethod; deleteBranch: boolean; auto: boolean; head: string | null }
  | { action: "close" | "reopen" | "ready" | "draft" | "approve" | "checkout" }
  | { action: "requestChanges" | "comment"; body: string };

/** `#12` on GitHub, `!12` on GitLab. */
export function requestNumber(number: number, provider: PullRequestProvider | null): string {
  return `${provider === "gitlab" ? "!" : "#"}${number}`;
}

/** The requests whose number, title, author, branches or labels contain every word of `query`. */
export function filterRequests(items: PullRequestSummary[], query: string): PullRequestSummary[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean).map((word) => word.replace(/^[#!]/, ""));
  if (!words.length) return items;
  return items.filter((item) => {
    const text = [String(item.number), item.title, item.author, item.head, item.base, ...item.labels].join(" ").toLowerCase();
    return words.every((word) => text.includes(word));
  });
}

/** The request of `branch` first (it is what the user works on), the rest in the given order. */
export function pinBranch(items: PullRequestSummary[], branch: string | null): PullRequestSummary[] {
  if (!branch) return items;
  const own = items.filter((item) => item.head === branch && (item.state === "open" || item.state === "draft"));
  return own.length ? [...own, ...items.filter((item) => !own.includes(item))] : items;
}

/** Seconds since an ISO 8601 time, or null when it is not one. */
export function secondsSince(iso: string, now = Date.now()): number | null {
  const at = Date.parse(iso);
  return Number.isNaN(at) ? null : Math.max(0, Math.floor((now - at) / 1000));
}

export type Readiness = { tone: "ok" | "warn" | "bad" | "info"; text: string };

/** Whether the request can be merged now and, when not, what is in the way. English wording the caller translates. */
export function mergeReadiness(detail: PullRequestDetail): Readiness {
  if (detail.state === "merged") return { tone: "info", text: "Merged." };
  if (detail.state === "closed") return { tone: "info", text: "Closed without merging." };
  if (detail.autoMerge) return { tone: "info", text: "Merges by itself once the checks pass." };
  if (detail.state === "draft" || detail.mergeState === "draft") return { tone: "warn", text: "A draft: mark it ready for review before merging." };
  if (detail.conflicts || detail.mergeState === "conflicts") return { tone: "bad", text: "Conflicts with the base branch: update the branch first." };
  if (detail.checks === "fail") return { tone: "bad", text: "Some checks fail." };
  if (detail.review === "changesRequested") return { tone: "bad", text: "A reviewer asked for changes." };
  if (detail.checks === "pending" || detail.mergeState === "checking") return { tone: "warn", text: "Checks are still running." };
  if (detail.mergeState === "behind") return { tone: "warn", text: "The branch is behind its base; the service requires it to be up to date." };
  if (detail.review === "required") return { tone: "warn", text: "Waiting for an approving review." };
  if (detail.mergeState === "blocked") return { tone: "warn", text: "The service blocks the merge (branch protection or required approvals)." };
  if (detail.mergeState === "unstable") return { tone: "warn", text: "Can be merged, but some optional checks did not pass." };
  return { tone: "ok", text: "Ready to merge." };
}

/** Whether a merge can be asked for at all; the service still decides. */
export function canMerge(detail: PullRequestDetail): boolean {
  return detail.state === "open" && !detail.conflicts && detail.mergeState !== "conflicts";
}

/** The number at the end of a request's web address, which the tools print after creating it. */
export function numberOfUrl(url: string): number | null {
  const match = /\/(?:pull|merge_requests)\/(\d+)\/?(?:[?#].*)?$/.exec(url.trim());
  return match ? Number(match[1]) : null;
}

/** The English wording of why a request cannot be created; the caller translates it with the values. */
export function pullRequestBlockedText(blocked: PullRequestBlocked): string {
  switch (blocked) {
    case "detached": return "Switch to a branch first: a detached HEAD has no pull request.";
    case "defaultBranch": return "{branch} is the default branch. Create a pull request from another branch.";
    case "notPushed": return "Push the branch first: the remote does not have it yet.";
    case "unpushedCommits": return "Push the branch first: {count} local commits are not on the remote.";
  }
}

/** Whether the create form may send the request despite `blocked`: only a base other than the branch lifts the default-branch rule. */
export function canCreate(draft: PullRequestDraft, branch: string, base: string, title: string): boolean {
  if (!title.trim() || !branch || !base || base === branch) return false;
  return !draft.blocked || (draft.blocked === "defaultBranch" && base !== draft.base);
}
