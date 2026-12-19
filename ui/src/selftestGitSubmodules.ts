// Graphical self-test of the Submodules tab of the Git sidebar (scripts/selftest.sh --git-submodules, or
// scripts/selftest-git.ps1 -Scenario git-submodules) on a repository with nested, moved, tagged, changed and missing submodules.
import { invoke } from "@tauri-apps/api/core";
import * as A from "./state/actions";
import type { Repository } from "./core/gitRepository";

export async function runGitSubmodulesSelfTest(h: typeof import("./selftest").gitSelftest) {
  const { $, $$, click, until, sleep, shot, setWindowSize, log } = h;
  const path = h.activePath(0), sep = path.includes("\\") ? "\\" : "/";
  const folder = (...parts: string[]) => [path, ...parts].join(sep);
  // The backend joins the paths of .gitmodules; compare them whatever the separator is.
  const same = (a: string, b: string) => a.replace(/\\/g, "/") === b.replace(/\\/g, "/");
  const row = (...parts: string[]) => $$<HTMLButtonElement>(".gg-repo-row").find((item) => same(item.title, folder(...parts)));
  const at = (...parts: string[]) => $(".gg-repo-at", row(...parts))?.textContent ?? "";
  const names = () => $$(".gg-repo-row .gg-name").map((item) => item.textContent).join(" ");
  const tab = () => $$<HTMLButtonElement>(".gg-side-tabs button").find((item) => item.title === "Submodules");
  const press = (key: string, ...parts: string[]) => { const item = row(...parts)!; item.focus(); item.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); };
  const confirm = async (label: string) => { const button = await until(() => $$<HTMLButtonElement>(".modal .buttons button").find((item) => item.textContent?.includes(label))); if (!button) throw new Error(`Missing button ${label}`); click(button); await until(() => !$(".modal")); };
  const settle = async () => { await sleep(200); await until(() => !$<HTMLButtonElement>(".gg-actions")?.disabled, 12000); };
  try {
    await h.updateSettings({ theme: "dark", shortcuts: {} });
    await setWindowSize(1320, 900);
    A.openOverlay({ type: "gitGraph", path });
    await until(() => $(".git-graph-lines .gg-row"));
    if (!$(".gg-sidebar")) { click($("[aria-label='Toggle repository panels']")!); await until(() => $(".gg-sidebar")); }
    log(!!await until(tab), "the Submodules tab is shown in a repository with submodules");
    click(tab()!);
    await until(() => at("unused") && at("tools") === "main");
    log(names().endsWith("Application CommonMessages Oven CgiStudio tools unused"), "the tree lists nested submodules under their parent", names());
    const moved = (await invoke<Repository>("git_repository", { path: folder("Application", "Oven") })).head.slice(0, 8);
    log(!row(), "the opened repository is not listed among its submodules");
    log(at("Application", "CommonMessages") === "main", "a checked-out branch is shown", at("Application", "CommonMessages"));
    log(at("CgiStudio") === "3.16.0.5", "a detached HEAD shows its tag", at("CgiStudio"));
    log(at("Application", "Oven") === `≠${moved}`, "a moved submodule shows its commit and the mark", at("Application", "Oven"));
    log(at("unused") === "not initialized", "a missing checkout is named", at("unused"));
    log(!!$(".wt-badges .dirty", row("tools")), "changed files are counted");
    const cut = $$<HTMLElement>(".gg-repo-row > span:first-child").filter((item) => item.scrollWidth > item.clientWidth + 1).map((item) => item.textContent);
    log(!cut.length, "no row of the tree is cut", cut.join(" | "));
    await shot("submodules-tree");
    $<HTMLButtonElement>("button[aria-label='Fetch Application']")!.parentElement!.classList.add("running"); await shot("submodules-row-buttons");
    $("button[aria-label='Fetch Application']")!.parentElement!.classList.remove("running");
    press("ArrowLeft", "Application");
    log(!!await until(() => !row("Application", "Oven")), "the left arrow collapses a submodule"); await shot("submodules-collapsed");
    press("ArrowRight", "Application"); await until(() => row("Application", "Oven"));
    click($("button[aria-label='Fetch tools']")!);
    log(!!await until(() => $$(".toast").some((item) => item.textContent?.includes("Fetched tools from origin")), 12000), "a submodule is fetched from its row"); await settle();
    press("u", "unused"); await confirm("Initialize submodule");
    log(!!await until(() => at("unused") === "3.16.0.5" || at("unused") === "main", 15000), "u initializes a missing submodule", at("unused")); await settle();
    press("u", "Application", "Oven"); await confirm("Update submodule");
    log(!!await until(() => at("Application", "Oven") === "3.16.0.5", 15000), "u checks out the commit the parent records", at("Application", "Oven")); await settle();
    row("CgiStudio")!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 420 }));
    log(!!await until(() => $$(".mi").some((item) => item.textContent?.includes("Show in the Git workspace"))), "a row has a menu"); await shot("submodules-menu");
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); await sleep(150);
    press("Enter", "Application"); await confirm("Switch");
    log(!!await until(() => row("Application")?.classList.contains("current") && row("tools")), "Enter shows a submodule and keeps the whole tree"); await settle();
    await shot("submodules-shown");
    // The references of the opened repository must not stay beside a submodule that still loads (or cannot be loaded).
    A.openOverlay(null); await sleep(200); A.openOverlay({ type: "gitGraph", path }); await until(() => $(".git-graph-lines .gg-row"));
    const parentBranch = () => $$(".gg-side-list .gg-side-row").some((item) => item.textContent?.includes("only-in-parent"));
    const branchesTab = () => $$<HTMLButtonElement>(".gg-side-tabs button").find((item) => item.title === "Branches")!;
    log(!!await until(parentBranch), "the sidebar lists the branches of the opened repository");
    await until(tab); click(tab()!); await until(() => row("tools")); await settle();
    press("Enter", "tools"); await until(() => $(".modal")); click(branchesTab()); await until(parentBranch);
    let empty = false, stale = false;
    const watch = new MutationObserver(() => { if ($(".git-graph-lines")) return; empty = true; stale ||= parentBranch(); });
    watch.observe(document.body, { childList: true, subtree: true });
    await confirm("Switch"); await until(() => empty && $(".git-graph-lines .gg-row")); await settle(); watch.disconnect();
    log(empty && !stale && !parentBranch(), "switching to a submodule clears the branches of the repository before", `empty=${empty} stale=${stale}`);
    await shot("submodules-branches-after-switch");
    await h.updateSettings({ theme: "light" }); await setWindowSize(760, 680); await sleep(400); await shot("submodules-narrow-light");
  } catch (e) { log(false, "Git submodules scenario", String(e)); await shot("submodules-failure"); }
  await h.finish();
}