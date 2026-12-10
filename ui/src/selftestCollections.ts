import type { gitSelftest } from "./selftest";
import { api } from "./api/ipc";
import { isSetPath, setIdOf } from "./core/resultSet";
import * as A from "./state/actions";
import { getState } from "./state/store";
import { controller } from "./state/controllers";
import { allSets, getSet } from "./state/resultSets";
import { collectIdentical } from "./state/resultSetActions";

/** Collections: Alt+A in Quick Open, the set tab, delete, remove from set, identical content, paste refused. */
export async function runCollectionsSelfTest(t: typeof gitSelftest) {
  const { $, $$, until, sleep, shot, log, updateSettings, focusPane, key, finish } = t;
  const errors: string[] = [];
  window.addEventListener("error", (e) => errors.push(e.message));
  window.addEventListener("unhandledrejection", (e) => errors.push(String(e.reason)));
  try {
    const root = A.activePath(0);
    await updateSettings({ indexRoots: [root], shortcuts: {} });
    const a = await api.createDir(root, "col-a");
    const b = await api.createDir(root, "col-b");
    const f1 = await api.createFile(a, "col-one.txt");
    const f2 = await api.createFile(b, "col-two.txt");
    const f3 = await api.createFile(b, "col-three.txt");
    await api.saveText(f1, "same content");
    await api.saveText(f2, "same content");
    await api.saveText(f3, "other");
    await api.indexRefresh(true);
    for (let i = 0; i < 200 && (await api.indexStatus()).building; i++) await sleep(60);

    const rows = () => $$(".browser")[0].querySelectorAll<HTMLElement>("[data-path]");
    // Quick Open matched the two folders as well: only the files count here.
    const rowPaths = () => Array.from(rows()).map((r) => r.dataset.path!).filter((p) => p.endsWith(".txt"));
    const tabPath = () => A.activePath(0);

    // Alt+A in Quick Open collects every match into a tab.
    await focusPane(0);
    A.openOverlay({ type: "quickOpen", initial: "col-" });
    const input = () => $<HTMLInputElement>(".qo-input input");
    log(!!await until(input), "Quick Open opens");
    log(!!await until(() => $$(".qo-row").length >= 3), "Quick Open lists the three files");
    key("a", { altKey: true }, input()!);
    log(!!await until(() => isSetPath(tabPath())), "Alt+A opens a collection tab", tabPath());
    const id = setIdOf(tabPath())!;
    log(!!await until(() => [f1, f2, f3].every((p) => rowPaths().includes(p))), "the collection lists files of both folders", rowPaths().join(" "));
    log(!!await until(() => !!$(".set-bar")), "the collection bar is shown");
    await shot("collection-opened");

    // Deleting from the collection trashes the real file, and the list follows.
    await api.trash([f3]);
    log(!!await until(() => !rowPaths().includes(f3) && rowPaths().length === 2), "a trashed file leaves the collection list", rowPaths().join(" "));
    await api.undo();
    log(!!await until(() => rowPaths().includes(f3)), "undo brings it back in the collection");

    // Remove from set keeps the file.
    controller(0)?.select([f3], f3);
    await sleep(200);
    const removeBtn = Array.from($$("button.btn")).find((x) => x.textContent === "Remove from set");
    removeBtn?.click();
    log(!!await until(() => !rowPaths().includes(f3) && !getSet(id)?.paths.includes(f3)), "Remove from set takes it out of the list");
    log((await api.findExisting([f3])).length === 1, "the file itself is untouched");

    // Identical content.
    const all = allSets().find((s) => s.id === id)!;
    await collectIdentical(id, "extras");
    log(!!await until(() => isSetPath(tabPath()) && setIdOf(tabPath()) !== id && rowPaths().length === 1), "identical extras form a collection of one", rowPaths().join(" "));
    log(all.paths.length === getSet(id)!.paths.length && !getSet(id)!.paths.includes(f3), "the first collection is unchanged");
    await shot("collection-extras");

    // Paste into a collection is refused.
    await focusPane(0);
    const before = getState().notificationLog.length;
    await A.paste(0);
    log(!!await until(() => getState().notificationLog.slice(0, Math.max(1, getState().notificationLog.length - before + 1)).some((n) => /in a collection/.test(n.text) && n.kind === "warn")), "paste into a collection is refused", getState().notificationLog[0]?.text);

    // Move: the collection follows a renamed file.
    const target = rowPaths()[0];
    const renamed = await api.rename(target, "col-renamed.txt");
    log(!!await until(() => rowPaths().includes(renamed)), "the collection follows a renamed file", rowPaths().join(" "));
    log(!errors.length, "no errors", errors.join("; "));
  } catch (e) {
    log(false, "the self-test ran to its end", String(e));
  }
  await finish();
}
