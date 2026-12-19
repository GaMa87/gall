import { describe, expect, it } from "vitest";
import { checkoutName, hasSubmodules, isOpenable, parentRepository, repositoryOf, treeLines, visibleRepositories, type RepositoryCheckout, type SubmoduleEntry } from "./gitSubmodules";
import { defaultRemote, type GitReference, type Repository } from "./gitRepository";

const entry = (label: string, name: string, depth: number, state = "current"): SubmoduleEntry => ({ label, name, depth, state, path: `/repo/${label}` });
// A submodule path may contain slashes, and one path may begin like another.
const entries = [entry("libs/app", "libs/app", 0), entry("libs/app/oven", "oven", 1), entry("libs/app/oven/frames", "frames", 2), entry("libs/app/z", "z", 1), entry("libs/app-two", "libs/app-two", 0)];
const labels = (collapsed: string[]) => visibleRepositories(entries, new Set(collapsed)).map((item) => item.label);

describe("the repository the workspace shows", () => {
  it("is gone as soon as another path is selected, also when that one never loads", () => {
    const repository = { root: "/repo" } as Repository;
    expect(repositoryOf(null, "/repo")).toBeNull();
    expect(repositoryOf({ path: "/repo", repository }, "/repo")).toBe(repository);
    expect(repositoryOf({ path: "/repo", repository }, "/repo/libs/app")).toBeNull();
  });
});

describe("submodule tree", () => {
  it("names the folder that sibling submodules share once, above them", () => {
    const tree = [entry("components/a", "components/a", 0), entry("components/a/x", "x", 1), entry("components/b", "components/b", 0), entry("docs", "docs", 0), entry("tools/one", "tools/one", 0)];
    const lines = treeLines(tree).map((line) => line.kind === "dir" ? `${line.depth} [${line.dir}]` : `${line.depth} ${line.grouped ? "" : line.dir}${line.base}`);
    // A folder of one submodule stays in its name.
    expect(lines).toEqual(["0 [components/]", "0 a", "1 x", "0 b", "0 docs", "0 tools/one"]);
  });
  it("hides everything below a collapsed submodule and nothing beside it", () => {
    expect(labels([])).toHaveLength(5);
    expect(labels(["libs/app"])).toEqual(["libs/app", "libs/app-two"]);
    expect(labels(["libs/app/oven"])).toEqual(["libs/app", "libs/app/oven", "libs/app/z", "libs/app-two"]);
    // The inner choice is kept while the outer one hides it.
    expect(labels(["libs/app", "libs/app/oven"])).toEqual(["libs/app", "libs/app-two"]);
  });
  it("finds the repository that records a submodule", () => {
    expect(parentRepository(entries, entries[0])).toBeUndefined();
    expect(parentRepository(entries, entries[2])?.label).toBe("libs/app/oven");
    expect(parentRepository(entries, entries[3])?.label).toBe("libs/app");
  });
  it("knows which submodules have their own", () => {
    expect(entries.filter((item) => hasSubmodules(entries, item)).map((item) => item.label)).toEqual(["libs/app", "libs/app/oven"]);
  });
  it("opens only checked-out submodules", () => {
    expect(["current", "differentCommit", "notInitialized", "unsupportedPath"].map((state) => isOpenable({ state }))).toEqual([true, true, false, false]);
  });
});

describe("what a repository is at", () => {
  const checkout: RepositoryCheckout = { branch: null, dirty: 0, conflicts: 0, ahead: 0, behind: 0, upstream: false, head: "33a5088a".padEnd(40, "0"), tag: null };
  it("prefers the branch, then a tag, then the short commit", () => {
    expect(checkoutName({ ...checkout, branch: "main", tag: "v1" })).toEqual({ kind: "branch", text: "main" });
    expect(checkoutName({ ...checkout, tag: "3.16.0.5" })).toEqual({ kind: "tag", text: "3.16.0.5" });
    expect(checkoutName(checkout)).toEqual({ kind: "commit", text: "33a5088a" });
  });
});

describe("the remote to fetch from", () => {
  const remotes = ["origin", "fork"].map((name) => ({ name, fetchUrl: name, pushUrl: name }));
  const ref = (upstream: string | null): GitReference => ({ name: "main", fullName: "refs/heads/main", kind: "branch", id: "a", upstream, ahead: 0, behind: 0, upstreamGone: false });
  it("is the one of the upstream, else the first", () => {
    expect(defaultRemote({ branch: "main", refs: [ref("fork/main")], remotes })?.name).toBe("fork");
    expect(defaultRemote({ branch: "main", refs: [ref(null)], remotes })?.name).toBe("origin");
    expect(defaultRemote({ branch: null, refs: [ref("fork/main")], remotes })?.name).toBe("origin");
    expect(defaultRemote({ branch: "main", refs: [], remotes: [] })).toBeUndefined();
  });
});
