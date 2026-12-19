import { describe, expect, it } from "vitest";
import { commitNote, hooksFor, hooksMode, hookUse } from "./gitHooks";

const hooks = { repository: "/r/.git", events: ["commit-msg"] };

describe("repository hooks", () => {
  it("asks until the user chose for this repository", () => {
    expect(hooksMode(hooks, {})).toBe("ask");
    expect(hooksMode(hooks, undefined)).toBe("ask");
    expect(hooksMode(hooks, { "/other/.git": true })).toBe("ask");
    expect(hooksMode(hooks, { "/r/.git": true })).toBe("on");
    expect(hooksMode(hooks, { "/r/.git": false })).toBe("off");
  });
  it("has nothing to ask without hooks", () => {
    expect(hooksMode(null, { "/r/.git": true })).toBe("none");
    expect(hooksMode({ ...hooks, events: [] }, { "/r/.git": true })).toBe("none");
  });
  it("asks only before an action that runs a hook of the repository", () => {
    const events = (found: string[], ...uses: Parameters<typeof hooksFor>[1]) => hooksFor({ ...hooks, events: found }, uses).events;
    expect(events(["commit-msg", "pre-push"], "commit")).toEqual(["commit-msg"]);
    expect(events(["commit-msg", "pre-push"], "push")).toEqual(["pre-push"]);
    expect(events(["commit-msg"], "checkout")).toEqual([]);
    expect(events(["commit-msg", "post-checkout"], "checkout", "commit")).toEqual(["commit-msg", "post-checkout"]);
    // Git runs no commit-msg hook for a cherry-pick or a revert.
    expect(events(["commit-msg", "prepare-commit-msg"], "pick")).toEqual(["prepare-commit-msg"]);
  });
  it("knows which actions run hooks", () => {
    for (const action of ["reword", "amendSelected"]) expect(hookUse(action)).toBe("commit");
    for (const action of ["quick:squash", "quick:drop", "rebase"]) expect(hookUse(action)).toBe("rebase");
    expect([hookUse("revert"), hookUse("merge"), hookUse("pull"), hookUse("continue"), hookUse("skip")]).toEqual(["pick", "merge", "pull", "continue", "continue"]);
    for (const action of ["push", "forcePush", "pushTag", "deleteRemoteTag"]) expect(hookUse(action)).toBe("push");
    expect([hookUse("deleteBranch", true), hookUse("deleteBranch")]).toEqual(["push", null]);
    for (const action of ["fetch", "abort", "reset", "stashSave", "createBranch", "undo"]) expect(hookUse(action)).toBeNull();
  });
  it("says that hooks run only when they do", () => {
    expect(commitNote("on")).toContain("hooks run");
    expect(commitNote("ask")).toContain("hooks disabled");
    expect(commitNote("off")).toContain("hooks disabled");
    expect(commitNote("none")).not.toContain("hooks");
  });
});