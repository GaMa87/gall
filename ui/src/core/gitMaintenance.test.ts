import { describe, expect, it } from "vitest";
import { formatAge, formatBytes, maintenanceChecks, recommendedChanges, type MaintenanceOverview } from "./gitMaintenance";

const on = (value: string, scope = "global") => ({ value, scope });
const healthy: MaintenanceOverview = {
  repository: "/r", gitDir: "/r/.git", config: "/r/.git/config", exclude: "/r/.git/info/exclude", globalConfig: "/home/u/.gitconfig",
  git: { version: "2.47.1", kind: "linux", update: null, hint: "" },
  objects: { loose: 10, looseBytes: 4096, packs: 1, packBytes: 1 << 20, inPack: 500, prunePackable: 0, garbage: 0, garbageBytes: 0 },
  locks: [], gitProcesses: null, gcLog: null, commitGraph: true, background: true,
  settings: { "user.name": on("Ann"), "user.email": on("a@e"), "credential.helper": on("cache"), "rerere.enabled": on("true"), "fetch.prune": on("yes") },
  httpsRemotes: true, sshRemotes: true, sshKey: true, sshFolder: "/home/u/.ssh", goneBranches: [], shallow: false, lfs: null, hooksMissing: null, indexBytes: 1000, stashes: 0,
};
const problems = (overview: MaintenanceOverview, prunable = 0) => maintenanceChecks(overview, null, prunable).filter((check) => check.level !== "ok");

describe("maintenanceChecks", () => {
  it("only confirms a healthy repository", () => {
    expect(problems(healthy)).toEqual([]);
    expect(maintenanceChecks(healthy, { version: "2.47.1", newer: false, notes: "" }, 0).map((check) => check.id)).toEqual(["version", "identity", "credentials", "ssh", "compress", "commitGraph", "background", "rerere", "prune"]);
  });
  it("reports what blocks work as errors with their fixes", () => {
    const overview = { ...healthy, settings: {}, lfs: false, locks: [{ path: "/r/.git/index.lock", name: "index.lock", ageSeconds: 5, bytes: 0 }, { path: "/r/.git/HEAD.lock", name: "HEAD.lock", ageSeconds: 600, bytes: 0 }] };
    const errors = maintenanceChecks(overview, null, 0).filter((check) => check.level === "error");
    expect(errors.map((check) => [check.id, check.fix])).toEqual([["lfs", "installLfs"], ["identity", "identity"], ["locks", "deleteLocks"]]);
    expect(errors[2].params).toEqual({ count: 1 });
  });
  it("suggests the credential helper that comes with the installed Git", () => {
    const settings = Object.fromEntries(Object.entries(healthy.settings).filter(([key]) => key !== "credential.helper"));
    const overview = { ...healthy, git: { ...healthy.git, kind: "gitForWindows" as const }, settings };
    expect(problems(overview).find((check) => check.id === "credentials")?.changes).toEqual([{ key: "credential.helper", value: "manager", global: true }]);
    expect(problems({ ...overview, httpsRemotes: false }).find((check) => check.id === "credentials")).toBeUndefined();
  });
  it("collects every recommended setting for one action", () => {
    const overview = { ...healthy, git: { ...healthy.git, kind: "gitForWindows" as const }, indexBytes: 4 << 20, settings: { "user.name": on("Ann"), "user.email": on("a@e"), "credential.helper": on("manager") } };
    expect(recommendedChanges(maintenanceChecks(overview, null, 0))).toEqual([
      { key: "core.longpaths", value: "true", global: true },
      { key: "core.untrackedcache", value: "true", global: false },
      { key: "rerere.enabled", value: "true", global: true },
      { key: "fetch.prune", value: "true", global: true },
    ]);
  });
  it("lists repository leftovers and warns about a missing SSH key", () => {
    const overview = { ...healthy, sshKey: false, goneBranches: ["old"], hooksMissing: "/r/hooks", gcLog: "too many loose objects", objects: { ...healthy.objects, garbage: 2 } };
    expect(problems(overview, 1).map((check) => `${check.id}:${check.level}`)).toEqual(["ssh:warn", "gcLog:warn", "hooks:warn", "gone:tip", "worktrees:tip", "compress:warn"]);
    expect(problems({ ...overview, settings: { ...healthy.settings, "core.sshcommand": on("ssh -i k") } }, 0).some((check) => check.id === "ssh")).toBe(false);
  });
  it("offers the update when a newer Git is out", () => {
    expect(maintenanceChecks(healthy, { version: "2.48.0", newer: true, notes: "" }, 0)[0]).toMatchObject({ id: "version", level: "warn", fix: "update", params: { latest: "2.48.0" } });
  });
});

it("formats sizes and ages compactly", () => {
  expect([formatBytes(512), formatBytes(1536), formatBytes(50 * 1024 * 1024)]).toEqual(["512 B", "1.5 KB", "50 MB"]);
  expect([formatAge(5), formatAge(125), formatAge(7200), formatAge(200000)]).toEqual(["5 s", "2 min", "2 h", "2 d"]);
});