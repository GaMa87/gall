import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { describeUpdates, incomingState } from "./useGitAutoFetch";

const id = (c: string) => c.repeat(40);

describe("background fetch", () => {
  it("keeps downloaded updates even when another remote could not be reached", () => {
    const updates = [{ name: "refs/remotes/origin/main", old: id("a"), new: id("b") }];
    expect(incomingState({ updates, failed: [["backup", "timed out"]], skipped: false })).toEqual({ kind: "ready", updates });
    expect(incomingState({ updates: [], failed: [["origin", "denied"], ["backup", "timed out"]], skipped: false }))
      .toEqual({ kind: "failed", message: "origin: denied\nbackup: timed out" });
    expect(incomingState({ updates: [], failed: [], skipped: true })).toEqual({ kind: "idle" });
    expect(incomingState({ updates: [], failed: [], skipped: false })).toEqual({ kind: "done", updates: [] });
  });

  it("lists new, moved and deleted remote branches, shortening a long list", () => {
    expect(describeUpdates([
      { name: "refs/remotes/origin/feature", old: null, new: id("c") },
      { name: "refs/remotes/origin/main", old: id("a"), new: id("b") },
      { name: "refs/remotes/origin/old", old: id("d"), new: null },
    ])).toBe("+ origin/feature\n↻ origin/main\n− origin/old");
    const many = Array.from({ length: 14 }, (_, i) => ({ name: `refs/remotes/origin/b${i}`, old: null, new: id("e") }));
    expect(describeUpdates(many).split("\n")).toHaveLength(13);
  });
});
