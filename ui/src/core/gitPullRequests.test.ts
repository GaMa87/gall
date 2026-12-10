import { describe, expect, it } from "vitest";
import { canCreate, filterRequests, mergeReadiness, numberOfUrl, pinBranch, requestNumber, type PullRequestDetail, type PullRequestDraft, type PullRequestSummary } from "./gitPullRequests";

const item = (number: number, extra: Partial<PullRequestSummary> = {}): PullRequestSummary => ({
  number, title: `Request ${number}`, state: "open", url: "", author: "ana", head: `feature/${number}`, base: "main", headSha: "", updated: "",
  checks: null, review: null, conflicts: false, additions: null, deletions: null, labels: [], ...extra,
});
const detail = (extra: Partial<PullRequestDetail> = {}): PullRequestDetail => ({
  ...item(1), body: "", created: "", checksList: [], notes: [], changedFiles: null, mergeState: null, mergeDetail: null, autoMerge: false, ...extra,
});

describe("pull requests", () => {
  it("numbers requests the way each service does", () => {
    expect(requestNumber(12, "github")).toBe("#12");
    expect(requestNumber(12, "gitlab")).toBe("!12");
  });
  it("finds requests by every typed word, with or without the number sign", () => {
    const items = [item(7, { title: "Fix login", labels: ["bug"] }), item(8, { title: "Add login page", author: "bor" }), item(9)];
    expect(filterRequests(items, "login").map((i) => i.number)).toEqual([7, 8]);
    expect(filterRequests(items, "LOGIN bug").map((i) => i.number)).toEqual([7]);
    expect(filterRequests(items, "!9").map((i) => i.number)).toEqual([9]);
    expect(filterRequests(items, "  ")).toBe(items);
  });
  it("puts the open request of the current branch first", () => {
    const items = [item(1), item(2, { head: "mine" }), item(3, { head: "mine", state: "merged" })];
    expect(pinBranch(items, "mine").map((i) => i.number)).toEqual([2, 1, 3]);
    expect(pinBranch(items, null)).toBe(items);
  });
  it("says first what blocks a merge most", () => {
    expect(mergeReadiness(detail({ conflicts: true, checks: "fail" })).tone).toBe("bad");
    expect(mergeReadiness(detail({ conflicts: true })).text).toMatch(/Conflicts/);
    expect(mergeReadiness(detail({ checks: "pending" })).tone).toBe("warn");
    expect(mergeReadiness(detail({ state: "draft", checks: "fail" })).text).toMatch(/draft/);
    expect(mergeReadiness(detail({ autoMerge: true, checks: "pending" })).tone).toBe("info");
    expect(mergeReadiness(detail({ checks: "pass", review: "approved", mergeState: "clean" }))).toEqual({ tone: "ok", text: "Ready to merge." });
  });
  it("reads the number from the address the tool prints", () => {
    expect(numberOfUrl("https://github.com/o/r/pull/42\n")).toBe(42);
    expect(numberOfUrl("https://gitlab.com/g/s/p/-/merge_requests/7")).toBe(7);
    expect(numberOfUrl("https://example.com/")).toBeNull();
  });
  it("creates from the default branch only into another base", () => {
    const draft = { blocked: "defaultBranch", base: "main" } as PullRequestDraft;
    expect(canCreate(draft, "main", "main", "Title")).toBe(false);
    expect(canCreate(draft, "main", "release", "Title")).toBe(true);
    expect(canCreate({ ...draft, blocked: "notPushed" }, "x", "main", "Title")).toBe(false);
    expect(canCreate({ ...draft, blocked: null }, "x", "main", " ")).toBe(false);
  });
});
