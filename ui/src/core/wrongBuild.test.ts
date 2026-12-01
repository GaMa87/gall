import { describe, expect, it } from "vitest";
import type { BuildMismatch } from "../api/types";
import { dismissWrongBuild, shouldShowWrongBuild } from "./wrongBuild";

const rosetta: BuildMismatch = { os: "macos", buildArch: "x86_64", hostArch: "aarch64", asset: "Gall_1.0.0_aarch64.dmg", assetUrl: "u", releaseUrl: "r", managed: false, updateSwitches: true };

function memory() {
  const data = new Map<string, string>();
  return { getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => { data.set(k, v); } };
}

describe("wrong build notice", () => {
  it("opens for a mismatch until it is dismissed for that pair of processors", () => {
    const store = memory();
    expect(shouldShowWrongBuild(null, store)).toBe(false);
    expect(shouldShowWrongBuild(rosetta, store)).toBe(true);
    dismissWrongBuild(rosetta, store);
    expect(shouldShowWrongBuild(rosetta, store)).toBe(false);
    expect(shouldShowWrongBuild({ ...rosetta, os: "linux" }, store)).toBe(true);
  });
});
