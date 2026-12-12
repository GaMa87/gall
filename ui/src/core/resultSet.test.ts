import { describe, expect, it } from "vitest";
import { combine, isSetPath, setIdOf, setPath, symmetricDifference, toPathList, toScript } from "./resultSet";

describe("result set paths", () => {
  it("round-trips ids", () => {
    expect(isSetPath(setPath("a1"))).toBe(true);
    expect(setIdOf(setPath("a1"))).toBe("a1");
    expect(isSetPath("/home/x")).toBe(false);
    expect(setIdOf("/home/x")).toBeNull();
  });
});

describe("set algebra", () => {
  const a = ["/x/1", "/x/2", "/x/3"];
  const b = ["/x/3", "/y/1"];
  it("combines by path", () => {
    expect(combine("union", a, b)).toEqual(["/x/1", "/x/2", "/x/3", "/y/1"]);
    expect(combine("intersection", a, b)).toEqual(["/x/3"]);
    expect(combine("difference", a, b)).toEqual(["/x/1", "/x/2"]);
    expect(symmetricDifference(a, b)).toEqual(["/x/1", "/x/2", "/y/1"]);
  });
  it("never confuses equal names in different folders", () => {
    expect(combine("intersection", ["/a/n.txt"], ["/b/n.txt"])).toEqual([]);
  });
});

describe("export", () => {
  it("lists and quotes", () => {
    expect(toPathList(["/a", "/b"])).toBe("/a\n/b\n");
    expect(toPathList([])).toBe("");
    expect(toScript(["/a$&b"], "rm {}")).toContain("rm '/a$&b'");
    expect(toScript(["/it's"], "rm {}")).toContain(`rm '/it'\\''s'`);
  });
});
