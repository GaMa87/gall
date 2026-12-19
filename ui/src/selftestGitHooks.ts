// Graphical self-test of repository hooks (scripts/selftest.sh --git-hooks, or scripts/selftest-git.ps1
// -Scenario git-hooks) on a repository whose commit-msg hook completes the message and refuses "bad".
import { invoke } from "@tauri-apps/api/core";
import * as A from "./state/actions";
import type { GitHooks } from "./core/gitHooks";

export async function runGitHooksSelfTest(h: typeof import("./selftest").gitSelftest) {
  const { $, $$, key, click, until, sleep, shot, typeInto, log } = h;
  const path = h.activePath(0);
  const message = () => $<HTMLTextAreaElement>(".gc-commit textarea");
  const toggle = () => $<HTMLInputElement>(".gc-hooks input");
  const note = () => $(".gc-commit small")?.textContent ?? "";
  const asked = () => $(".modal h3")?.textContent?.trim() === "Run the hooks of this repository?";
  const subjects = async () => (await invoke<{ subject: string }>("git_workspace", { path })).subject;
  const ready = () => until(() => !$<HTMLTextAreaElement>(".gc-commit textarea")?.disabled && !$(".gc-commit button:disabled"), 12000);
  const commit = async (text: string) => {
    await until(() => message() && !message()!.disabled, 12000);
    typeInto(message()!, text); await ready();
    key("Enter", { ctrlKey: true }, message()!);
  };
  const answer = async (id: string) => { const button = await until(() => $<HTMLButtonElement>(`.modal button[data-id="${id}"]`)); if (!button) throw new Error(`Missing button ${id}`); click(button); await until(() => !$(".modal")); };
  const committed = async () => { await until(() => message()?.value === "" && !message()!.disabled, 12000); await sleep(200); };
  /** The next staged change comes from the list: one file per commit. */
  const stage = async () => { await until(() => $$(".gc-file").length > 0, 8000); key("ArrowDown", {}, $(".git-changes")!); $<HTMLElement>(".git-changes")!.focus(); key(" ", {}, $(".git-changes")!); await until(() => $(".gc-state.staged"), 8000); await sleep(200); };
  try {
    await h.updateSettings({ theme: "dark", language: "en", shortcuts: {}, gitHooks: {} });
    await h.setWindowSize(1320, 900);
    A.openOverlay({ type: "gitGraph", path });
    const working = await until(() => $<HTMLButtonElement>(".gg-working"), 12000); click(working!);
    await until(() => toggle(), 12000);
    log(toggle()?.checked === false && note().includes("hooks disabled"), "hooks are off until the user allows them", note());
    await shot("git-hooks-off");

    await stage(); await commit("ABC-1");
    log(!!await until(asked, 6000), "the first commit asks whether to run the hooks");
    log(!!$(".modal")?.textContent?.includes("commit-msg"), "the question names the hooks");
    await shot("git-hooks-question");
    const before = await subjects();
    await answer("cancel"); await sleep(400);
    log(await subjects() === before && message()?.value === "ABC-1", "Cancel makes no commit and keeps the message");
    log(Object.keys(h.getState().settings?.gitHooks ?? {}).length === 0, "Cancel remembers nothing");

    key("Enter", { ctrlKey: true }, message()!); await until(asked, 6000); await answer("off"); await committed();
    log(await subjects() === "ABC-1", "a commit without hooks keeps the typed message", await subjects());

    await stage(); await commit("ABC-2"); await sleep(300);
    log(!asked(), "the answer is remembered"); await committed();
    log(await subjects() === "ABC-2", "the hook still does not run", await subjects());

    click(toggle()!); await until(() => toggle()?.checked, 4000);
    log(note().includes("hooks run"), "the switch allows the hooks", note());
    await stage(); await commit("ABC-3"); await committed();
    log(await subjects() === "ABC-3: Summary from Jira", "the hook completes the message", await subjects());
    await shot("git-hooks-on");

    await stage(); await commit("bad message");
    const error = await until(() => $(".gc-error"), 12000);
    log(!!error?.textContent?.includes("no issue key"), "a refusing hook shows its output", error?.textContent ?? "");
    log(await subjects() === "ABC-3: Summary from Jira" && message()?.value === "bad message", "a refused commit keeps the message and the history");
    await shot("git-hooks-refused");

    const hooks = await invoke<GitHooks>("git_hooks", { path });
    log(h.getState().settings?.gitHooks[hooks.repository] === true, "the choice is stored for this repository");

    A.openOverlay(null); await sleep(200); A.openOverlay({ type: "gitGraph", path });
    const row = await until(() => $<HTMLElement>(".git-graph-lines [data-commit]"), 12000);
    click(row!); await sleep(300); key("b", {}, document.activeElement);
    const tab = await until(() => $$<HTMLButtonElement>(".ga-tabs button").find((item) => item.textContent?.includes("Maintenance")), 8000); click(tab!);
    const section = await until(() => $$<HTMLElement>(".ga-form").find((form) => $("h3", form)?.textContent === "Repository hooks"), 12000);
    const inTools = () => $<HTMLInputElement>(".ga-check input", section!);
    await until(inTools, 6000); section?.scrollIntoView({ block: "center" });
    log(inTools()?.checked === true && !!section?.textContent?.includes("commit-msg"), "Maintenance shows the hooks and the choice");
    await shot("git-hooks-maintenance");
    click(inTools()!); await until(() => !inTools()?.checked, 4000);
    log(h.getState().settings?.gitHooks[hooks.repository] === false, "Maintenance switches the hooks off");

    // Every action that runs hooks asks, not only the commit; the message of a reword and a squash passes the hook.
    await h.updateSettings({ gitHooks: {} });
    A.openOverlay(null); await sleep(200); A.openOverlay({ type: "gitGraph", path });
    await until(() => $(".git-graph-lines [data-commit]"), 12000);
    const commits = () => $$<HTMLElement>(".git-graph-lines [data-commit]");
    const has = (text: string) => commits().some((item) => item.textContent?.includes(text));
    const idle = async () => { await sleep(200); await until(() => !$<HTMLButtonElement>(".gg-actions")?.disabled, 12000); };
    const press = async (name: string, at: number, shiftTo?: number) => {
      await idle(); click(commits()[at]); await idle();
      if (shiftTo !== undefined) { commits()[shiftTo].dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, shiftKey: true })); await sleep(200); }
      commits()[shiftTo ?? at].focus(); key(name, {}, document.activeElement);
    };
    const write = async (text: string, button: string) => { const box = await until(() => $<HTMLTextAreaElement>(".modal textarea"), 6000); if (!box) throw new Error("Missing message dialog"); typeInto(box, text); await sleep(150); await answer(button); };
    await press("r", 0);
    log(!!await until(asked, 6000), "a reword asks whether to run the hooks"); await shot("git-hooks-question-reword");
    await answer("cancel"); await sleep(300);
    log(!$(".modal") && has("ABC-3: Summary from Jira"), "Cancel rewords nothing");
    await press("r", 0); await until(asked, 6000); await answer("on"); await write("ABC-4", "save");
    log(!!await until(() => has("ABC-4: Summary from Jira"), 12000), "the hook completes a reworded latest commit");
    await press("r", 1); await sleep(300); log(!asked(), "the answer holds for the next reword"); await write("ABC-5", "save");
    log(!!await until(() => has("ABC-5: Summary from Jira"), 12000), "the hook completes a reworded older commit");
    await press("s", 1, 0); await write("ABC-6", "squash");
    log(!!await until(() => has("ABC-6: Summary from Jira"), 15000) && !has("ABC-5"), "the hook completes the message of a squash"); await idle();
    await shot("git-hooks-rewritten");
  } catch (e) { log(false, "git hooks scenario", String(e)); await shot("git-hooks-error"); }
  await h.finish();
}