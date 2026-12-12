import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isValidElement, type KeyboardEvent, type ReactElement } from "react";
import type { SubmoduleEntry } from "../core/gitSubmodules";

const hooks = vi.hoisted(() => ({ cursor: 0, values: [] as unknown[], deps: new Map<number, readonly unknown[]>(), cleanups: new Map<number, () => void>(), pending: [] as (() => void)[] }));
function memo<T>(make: () => T, deps: readonly unknown[]): T {
  const i = hooks.cursor++, previous = hooks.deps.get(i);
  if (!previous || previous.length !== deps.length || previous.some((v, j) => !Object.is(v, deps[j]))) {
    hooks.values[i] = make();
    hooks.deps.set(i, deps);
  }
  return hooks.values[i] as T;
}
vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useState: <T,>(initial: T) => {
    const i = hooks.cursor++;
    if (!(i in hooks.values)) hooks.values[i] = initial;
    return [hooks.values[i] as T, (value: T | ((old: T) => T)) => {
      hooks.values[i] = typeof value === "function" ? (value as (old: T) => T)(hooks.values[i] as T) : value;
    }];
  },
  useRef: <T,>(value: T) => { const i = hooks.cursor++; return hooks.values[i] ??= { current: value }; },
  useMemo: memo,
  useCallback: <T,>(callback: T, deps: readonly unknown[]) => memo(() => callback, deps),
  useEffect: (effect: () => void | (() => void), deps: readonly unknown[]) => {
    const i = hooks.cursor++, previous = hooks.deps.get(i);
    if (previous && previous.length === deps.length && previous.every((v, j) => Object.is(v, deps[j]))) return;
    hooks.deps.set(i, deps);
    hooks.pending.push(() => { hooks.cleanups.get(i)?.(); const cleanup = effect(); if (cleanup) hooks.cleanups.set(i, cleanup); });
  },
}));
const mocks = vi.hoisted(() => ({ invoke: vi.fn(), confirm: vi.fn(), notify: vi.fn(), openOverlay: vi.fn(), showMenuAt: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("../state/store", () => ({ getState: () => ({}) }));
vi.mock("../state/gitKeys", () => ({ useGitKeys: () => ({ cap: (_scope: string, key: string) => key }) }));
vi.mock("../state/actions", () => ({ confirm: mocks.confirm, notify: mocks.notify, openOverlay: mocks.openOverlay, showMenuAt: mocks.showMenuAt }));
import { GitSubmoduleList } from "./GitSubmoduleList";

type Props = { children?: unknown; className?: string; title?: string; onKeyDown?: (e: KeyboardEvent) => void };
function elements(node: unknown): ReactElement<Props>[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<Props>(node)) return [];
  return [node, ...elements(node.props.children)];
}
let entries: SubmoduleEntry[] = [
  { label: "app", name: "app", path: "/repo/app", state: "differentCommit", depth: 0 },
  { label: "app/oven", name: "oven", path: "/repo/app/oven", state: "differentCommit", depth: 1 },
  { label: "tools", name: "tools", path: "/repo/tools", state: "notInitialized", depth: 0 },
];
let shown = "/repo";
const callbacks = { onBusy: vi.fn(), onChanged: vi.fn(), onShow: vi.fn(), onTools: vi.fn() };
function render() {
  hooks.cursor = 0;
  const tree = GitSubmoduleList({ mainPath: "/repo", entries, shown, reloadKey: 0, busy: false, ...callbacks });
  hooks.pending.splice(0).forEach((effect) => effect());
  return tree;
}
const rows = () => elements(render()).filter((n) => n.props.className?.includes("gg-repo-row"));
const flush = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const press = async (path: string, key: string) => {
  const event = { key, ctrlKey: false, metaKey: false, altKey: false, preventDefault: vi.fn(), stopPropagation: vi.fn() };
  rows().find((row) => row.props.title === path)!.props.onKeyDown!(event as unknown as KeyboardEvent);
  await flush();
  return event;
};
const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
beforeEach(() => {
  vi.clearAllMocks(); hooks.cursor = 0; hooks.values = []; hooks.deps.clear(); hooks.cleanups.clear(); hooks.pending = [];
  mocks.confirm.mockResolvedValue(true);
  mocks.invoke.mockImplementation((command: string, args: { path: string }) => {
    if (command === "git_repository_checkout") return Promise.resolve({ branch: "main", dirty: 0, conflicts: 0, ahead: 0, behind: 0, upstream: true, head: "a".repeat(40), tag: null });
    if (command === "git_repository") return Promise.resolve({ token: "t", branch: "main", refs: [], remotes: [{ name: "origin", fetchUrl: "", pushUrl: "" }] });
    if (command === "git_advanced") return Promise.resolve({ token: `parent ${args.path}`, submodules: ["oven", "tools", "app"].map((name) => ({ name, path: name, url: "u", id: "b".repeat(40), state: name === "tools" ? "notInitialized" : "differentCommit" })) });
    return Promise.resolve("");
  });
});
afterEach(() => hooks.cleanups.forEach((cleanup) => cleanup()));

describe("submodule tree of the sidebar", () => {
  it("asks for the checkouts of the repositories Git can open only", async () => {
    render(); await flush();
    expect(calls("git_repository_checkout")).toEqual([{ path: "/repo/app" }, { path: "/repo/app/oven" }]);
    // The opened repository is not one of its submodules.
    expect(rows().map((row) => row.props.title)).toEqual(["/repo/app", "/repo/app/oven", "/repo/tools"]);
  });
  it("asks again for a checkout whose answer was still on the way when the list was replaced", async () => {
    const answer = mocks.invoke.getMockImplementation()!, late: ((value: unknown) => void)[] = [];
    mocks.invoke.mockImplementation((command: string, args: { path: string }) => command === "git_repository_checkout" && !late.length ? new Promise((resolve) => late.push(resolve)) : answer(command, args));
    render();
    entries = [...entries]; render();
    late[0]({ branch: "stale" }); await flush();
    expect(calls("git_repository_checkout").filter((args) => args.path === "/repo/app")).toHaveLength(2);
    expect(calls("git_repository_checkout").map((args) => args.path).slice(1)).toEqual(["/repo/app", "/repo/app/oven"]);
  });
  it("shows a repository with Enter, but not the shown one or one that is not initialized", async () => {
    shown = "/repo/app";
    await press("/repo/app", "Enter"); await press("/repo/tools", "Enter");
    shown = "/repo";
    expect(callbacks.onShow).not.toHaveBeenCalled();
    expect((await press("/repo/app/oven", "Enter")).stopPropagation).toHaveBeenCalled();
    expect(callbacks.onShow).toHaveBeenCalledWith("/repo/app/oven");
  });
  it("collapses and expands with the arrow keys", async () => {
    await press("/repo/app", "ArrowLeft");
    expect(rows().map((row) => row.props.title)).toEqual(["/repo/app", "/repo/tools"]);
    await press("/repo/app", "ArrowRight");
    expect(rows()).toHaveLength(3);
  });
  it("fetches the repository of the row", async () => {
    await press("/repo/app", "f");
    expect(calls("git_network")).toEqual([expect.objectContaining({ path: "/repo/app", remote: "origin", action: "fetch", expected: "t" })]);
    expect(callbacks.onBusy.mock.calls).toEqual([[true], [false]]);
    expect(callbacks.onChanged).toHaveBeenCalledOnce();
  });
  it("updates a nested submodule through the repository that records it", async () => {
    await press("/repo/app/oven", "u");
    expect(calls("git_advanced_action")).toEqual([expect.objectContaining({ path: "/repo/app", request: { action: "updateSubmodule", file: "oven" }, expected: "parent /repo/app" })]);
  });
  it("initializes a missing one, and changes nothing without the confirmation", async () => {
    mocks.confirm.mockResolvedValueOnce(false);
    await press("/repo/tools", "u");
    expect(calls("git_advanced_action")).toEqual([]);
    expect(callbacks.onChanged).not.toHaveBeenCalled();
    await press("/repo/tools", "u");
    expect(calls("git_advanced_action")).toEqual([expect.objectContaining({ path: "/repo", request: { action: "initSubmodule", file: "tools" } })]);
  });
  it("reports a failed fetch and frees the workspace", async () => {
    const answer = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((command: string, args: { path: string }) => command === "git_network" ? Promise.reject(new Error("host unreachable")) : answer(command, args));
    await press("/repo/app", "f");
    expect(elements(render()).some((n) => JSON.stringify(n.props.children)?.includes("host unreachable"))).toBe(true);
    expect(callbacks.onBusy).toHaveBeenLastCalledWith(false);
  });
});
