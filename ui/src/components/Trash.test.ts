import { describe, expect, it, vi } from "vitest";
import { api } from "../api/ipc";
import type { TrashEntry } from "../api/types";
import { loadTrash } from "./Trash";

const item = (id: string): TrashEntry => ({ id, name: id, originalParent: "/home/u", deleted: 1, isDir: false, size: 1 });

describe("loadTrash", () => {
  it("shows the local items first and the full list when the other drives answer", async () => {
    let answer: (all: TrashEntry[]) => void = () => {};
    vi.spyOn(api, "trashListLocal").mockResolvedValue([item("local")]);
    vi.spyOn(api, "trashList").mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    const show = vi.fn();
    const done = loadTrash(show, () => {});
    await vi.waitFor(() => expect(show).toHaveBeenCalledWith([item("local")], false));
    answer([item("local"), item("remote")]);
    await done;
    expect(show).toHaveBeenLastCalledWith([item("local"), item("remote")], true);
    vi.restoreAllMocks();
  });

  it("never lets a late local answer replace the full list", async () => {
    let local: (items: TrashEntry[]) => void = () => {};
    vi.spyOn(api, "trashListLocal").mockImplementation(() => new Promise((resolve) => (local = resolve)));
    vi.spyOn(api, "trashList").mockResolvedValue([item("all")]);
    const show = vi.fn();
    await loadTrash(show, () => {});
    local([item("local")]);
    await Promise.resolve();
    expect(show).toHaveBeenCalledTimes(1);
    expect(show).toHaveBeenCalledWith([item("all")], true);
    vi.restoreAllMocks();
  });
});
