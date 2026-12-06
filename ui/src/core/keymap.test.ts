import { describe, expect, it } from "vitest";
import { buildKeymap, DEFAULT_KEYMAP, KEYBOARD_PROFILES, type KeyboardProfile } from "./keymap";

describe("new folder vs new window", () => {
  const profiles = Object.keys(KEYBOARD_PROFILES) as KeyboardProfile[];

  it("keeps Ctrl+Shift+N as New folder in every profile", () => {
    for (const profile of profiles) {
      const km = buildKeymap({}, profile);
      expect(km.get("Ctrl+Shift+N"), profile).toBe("newFolder");
    }
  });

  it("opens a new window with Ctrl+Alt+N, which no other action uses", () => {
    for (const profile of profiles) {
      const km = buildKeymap({}, profile);
      expect(km.get("Ctrl+Alt+N"), profile).toBe("newWindow");
    }
    const users = Object.entries(DEFAULT_KEYMAP).filter(([, chords]) => chords.includes("Ctrl+Alt+N")).map(([a]) => a);
    expect(users).toEqual(["newWindow"]);
  });

  it("lets the user rebind the new-window chord", () => {
    const km = buildKeymap({ newWindow: "Ctrl+Shift+W" }, "explorer");
    expect(km.get("Ctrl+Shift+W")).toBe("newWindow");
    expect(km.has("Ctrl+Alt+N")).toBe(false);
  });
});

import { normalizeChord as normalizeChordAlias } from "./keymap";
describe("normalizeChord on macOS spellings", () => {
  it("reads Cmd as Ctrl and Option as Alt, as the shortcut fields show them", () => {
    expect(normalizeChordAlias("Cmd+R")).toBe("Ctrl+R");
    expect(normalizeChordAlias("Cmd+Shift+Option+c")).toBe("Ctrl+Shift+Alt+C");
    expect(normalizeChordAlias("option+ArrowUp")).toBe("Alt+ArrowUp");
  });
});

import { platformLabel as platformLabelMac } from "./keymap";
describe("platformLabel on macOS", () => {
  it("writes Cmd and Option, but keeps Control where Cmd belongs to the system", () => {
    expect(platformLabelMac("Ctrl+Shift+C", true)).toBe("Cmd+Shift+C");
    expect(platformLabelMac("Alt+N", true)).toBe("Option+N");
    expect(platformLabelMac("Ctrl+Tab / Ctrl+Shift+Tab", true)).toBe("Control+Tab / Control+Shift+Tab");
    expect(platformLabelMac("Ctrl+Space", true)).toBe("Control+Space");
    expect(platformLabelMac("Ctrl+Tab", false)).toBe("Ctrl+Tab");
    expect(platformLabelMac("Ctrl/Cmd+Shift+Enter: stop", true)).toBe("Cmd+Shift+Enter: stop");
  });
});
