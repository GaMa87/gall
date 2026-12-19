import { describe, expect, it } from "vitest";
import { rescansWhileSyncing } from "./DirCompare";

describe("rescansWhileSyncing", () => {
  it("blocks every key that starts a new scan, including Shift+C", () => {
    for (const key of ["s", "r", "c", "C", "."]) expect(rescansWhileSyncing(key)).toBe(true);
  });

  it("keeps navigation keys working during a sync", () => {
    for (const key of ["j", "k", "ArrowDown", "Enter", "Escape", "/"]) expect(rescansWhileSyncing(key)).toBe(false);
  });
});
