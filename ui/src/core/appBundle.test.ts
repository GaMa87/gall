import { describe, expect, it } from "vitest";
import { displayName, isAppBundle } from "./appBundle";

describe("isAppBundle", () => {
  it("is a .app folder on macOS only", () => {
    expect(isAppBundle({ name: "Gall.app", isDir: true }, "macos")).toBe(true);
    expect(isAppBundle({ name: "Safari.APP", isDir: true }, "macos")).toBe(true);
    expect(isAppBundle({ name: "Gall.app", isDir: false }, "macos")).toBe(false);
    expect(isAppBundle({ name: ".app", isDir: true }, "macos")).toBe(false);
    expect(isAppBundle({ name: "Utilities", isDir: true }, "macos")).toBe(false);
    expect(isAppBundle({ name: "Gall.app", isDir: true }, "linux")).toBe(false);
    expect(isAppBundle({ name: "Gall.app", isDir: true }, undefined)).toBe(false);
  });

  it("shows an application without .app, like Finder", () => {
    expect(displayName({ name: "Microsoft OneNote.app", isDir: true }, "macos")).toBe("Microsoft OneNote");
    expect(displayName({ name: "notes.app", isDir: false }, "macos")).toBe("notes.app");
    expect(displayName({ name: "Gall.app", isDir: true }, "windows")).toBe("Gall.app");
  });
});
