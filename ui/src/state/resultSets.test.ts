import { describe, expect, it } from "vitest";
import { addToSet, allSets, combineSets, createSet, deleteSet, getSet, removeFromSet, renamePaths } from "./resultSets";

describe("result set registry", () => {
  it("keeps unique paths and follows renames", () => {
    const s = createSet("t", ["/a/x", "/a/x", "/b/x"]);
    expect(getSet(s.id)?.paths).toEqual(["/a/x", "/b/x"]);
    addToSet(s.id, ["/b/x", "/c/y"]);
    expect(getSet(s.id)?.paths).toEqual(["/a/x", "/b/x", "/c/y"]);
    renamePaths(new Map([["/a/x", "/a/z"]]));
    expect(getSet(s.id)?.paths[0]).toBe("/a/z");
    removeFromSet(s.id, ["/c/y"]);
    expect(getSet(s.id)?.paths).toEqual(["/a/z", "/b/x"]);
    deleteSet(s.id);
    expect(getSet(s.id)).toBeUndefined();
  });

  it("follows a moved folder to the items inside it", () => {
    const s = createSet("m", ["/a/dir/f.txt", "/a/other.txt"]);
    renamePaths(new Map([["/a/dir", "/b/dir2"]]));
    expect(getSet(s.id)?.paths).toEqual(["/b/dir2/f.txt", "/a/other.txt"]);
  });

  it("combines two sets into a third", () => {
    const a = createSet("a", ["/1", "/2"]);
    const b = createSet("b", ["/2", "/3"]);
    const both = combineSets("intersection", a.id, b.id, "a ∩ b");
    expect(both?.paths).toEqual(["/2"]);
    expect(allSets().some((s) => s.id === both?.id)).toBe(true);
  });
});
