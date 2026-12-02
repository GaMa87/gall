/**
 * Pull requests through `gh` or `glab` (WN-50): the editable message of a new request and the
 * labels of listed ones. The backend (`gall-core` `fs::gitpr`) runs the tools.
 */
export type PullRequestDraft = {
  provider: "github" | "gitlab" | null;
  program: string | null;
  available: boolean;
  remote: string | null;
  branch: string | null;
  base: string | null;
  title: string;
  body: string;
  blocked: "detached" | "defaultBranch" | "notPushed" | "unpushedCommits" | null;
  ahead: number;
};
export type PullRequest = { number: number; title: string; state: string; url: string };

/** The text of the editor: the title on the first line, a blank line, then the description. */
export function joinPullRequestMessage(title: string, body: string): string {
  return body.trim() ? `${title.trim()}\n\n${body.trim()}` : title.trim();
}

/** Title and description from the editor's text, as Git splits a commit message. */
export function splitPullRequestMessage(text: string): { title: string; body: string } {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const first = lines.findIndex((line) => line.trim() !== "");
  if (first < 0) return { title: "", body: "" };
  return { title: lines[first].trim(), body: lines.slice(first + 1).join("\n").trim() };
}

/** `#12 Title · open` (GitLab numbers its merge requests with `!`). */
export function pullRequestLabel(item: PullRequest, provider: PullRequestDraft["provider"]): string {
  return `${provider === "gitlab" ? "!" : "#"}${item.number} ${item.title} · ${item.state}`;
}

/** Where the open requests come first, newest first within each group. */
export function sortPullRequests(items: PullRequest[]): PullRequest[] {
  const rank = (state: string) => (state === "open" ? 0 : state === "draft" ? 1 : 2);
  return [...items].sort((a, b) => rank(a.state) - rank(b.state) || b.number - a.number);
}

/** The English wording of why a request cannot be created; the caller translates it with the values. */
export function pullRequestBlockedText(blocked: NonNullable<PullRequestDraft["blocked"]>): string {
  switch (blocked) {
    case "detached": return "Switch to a branch first: a detached HEAD has no pull request.";
    case "defaultBranch": return "{branch} is the default branch. Create a pull request from another branch.";
    case "notPushed": return "Push the branch first: the remote does not have it yet.";
    case "unpushedCommits": return "Push the branch first: {count} local commits are not on the remote.";
  }
}
