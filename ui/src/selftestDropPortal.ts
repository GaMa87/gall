import { basename, join } from "./core/path";
import { controller } from "./state/controllers";
import type { gitSelftest } from "./selftest";

export async function runDropPortalSelfTest(t: typeof gitSelftest, root: string) {
  const panel = "dialog.device-transfers";
  const codeField = () => t.$<HTMLInputElement>(panel + " input[readonly]");
  const text = "Drop Portal fixture\n";
  const target = join(root, "received.txt");

  try {
    await t.updateSettings({ theme: "dark", keyboardProfile: "explorer", vimKeys: false });
    const project = join(root, "project");
    const markdown = join(root, "mixed-selection.md");
    const offered = join(root, "offered.txt");
    const otherPaneFile = join(join(root, "Projects"), "other-pane.txt");
    const hasVideo = (await t.api.pathResolve(join(project, "clip.mp4"))).exists;
    const previewText = "A".repeat(64 * 1024);
    await t.api.saveText(join(project, "preview.txt"), previewText + "B", undefined, true);
    await t.api.saveText(markdown, "# Mixed transfer fixture\n", undefined, true);
    await t.api.saveText(otherPaneFile, "Other pane selection\n", undefined, true);
    const launcherSelector = 'button[aria-label="Device transfers"]';
    const launcher = t.$(".main-toolbar " + launcherSelector);
    const sidebar = t.$<HTMLElement>(".sidebar");
    const toolbar = t.$(".main-toolbar");
    if (!launcher || !sidebar || !toolbar) throw new Error("Missing device transfer launcher in the sidebar toolbar");
    t.log(t.$$(launcherSelector).length === 1, "The sidebar has the only Device transfers button");
    await t.shot("drop-portal-sidebar");
    const originalWidth = sidebar.style.width;
    sidebar.style.width = "150px";
    const bounds = toolbar.getBoundingClientRect();
    t.log([...toolbar.querySelectorAll("button")].every((button) => {
      const row = button.getBoundingClientRect();
      return row.width > 0 && row.left >= bounds.left && row.right <= bounds.right
        && row.top >= bounds.top && row.bottom <= bounds.bottom;
    }), "The minimum sidebar width fits every toolbar button");
    await t.shot("drop-portal-sidebar-narrow");
    sidebar.style.width = originalWidth;
    t.click(launcher);
    await t.until(() => codeField()?.value.startsWith("gall1-"), 5000);
    const code = codeField()?.value;
    if (!code) throw new Error("Missing device code");
    t.log(!!t.$(panel + "[open]"), "Device transfer dialog opens and loads its identity");
    await t.shot("drop-portal-empty");

    const button = (label: string) => {
      const match = t.$$(panel + " button").find((candidate) =>
        candidate.textContent?.trim() === label || candidate.getAttribute("aria-label") === label);
      if (!match) throw new Error(`Missing button: ${label}`);
      return match as HTMLButtonElement;
    };
    const openDetails = (label: string) => {
      const summary = t.$$(panel + " summary").find((item) => item.textContent?.trim() === label);
      const details = summary?.closest("details");
      if (!details) throw new Error(`Missing details: ${label}`);
      if (!details.open) (summary as HTMLElement).click();
      if (!details.open) throw new Error(`Details did not open: ${label}`);
    };
    const close = () => button("Close").click();
    const openPairingSettings = () => {
      const settings = t.$<HTMLDetailsElement>(panel + " .dt-connection-settings");
      if (settings) openDetails("Connection settings");
    };
    const closeControl = button("Close");
    const closeBounds = closeControl.getBoundingClientRect();
    t.log(closeControl.classList.contains("icon-btn") && closeBounds.height <= 27
      && closeControl.querySelector("svg")?.getAttribute("width") === "14",
    "Device transfers uses a compact window close control");
    const sendMode = button("Send files");
    const receiveMode = button("Receive files");
    const checkSelectedMode = async (selected: HTMLButtonElement, other: HTMLButtonElement, theme: "dark" | "light") => {
      const themeApplied = await t.until(() => document.documentElement.dataset.theme === theme);
      const active = getComputedStyle(selected);
      const inactive = getComputedStyle(other);
      t.log(!!themeApplied && selected.getAttribute("aria-pressed") === "true" && other.getAttribute("aria-pressed") === "false"
        && active.backgroundColor !== inactive.backgroundColor && active.color !== inactive.color
        && active.boxShadow !== "none" && Number(active.fontWeight) > Number(inactive.fontWeight),
      `The ${theme} theme gives ${selected.textContent?.trim()} an accent fill, outline and heavier label`);
    };
    await checkSelectedMode(receiveMode, sendMode, "dark");
    sendMode.focus();
    t.key("ArrowRight");
    t.log(document.activeElement === receiveMode && receiveMode.getAttribute("aria-pressed") === "true",
      "Arrow keys switch between Send and Receive in the standard profile");
    t.key("ArrowUp");
    t.log(document.activeElement === sendMode, "Arrow Up moves between visible controls in the standard profile");
    t.key("q");
    t.log(!!t.$(panel + "[open]"), "Vim's q binding is inactive in the standard profile");
    t.key("?");
    const keyHelp = t.$<HTMLElement>(panel + " .dt-shortcuts");
    const focusedHelp = await t.until(() => keyHelp && !keyHelp.hidden && document.activeElement === keyHelp);
    t.log(!!focusedHelp && !keyHelp?.textContent?.includes("First or last control"),
      "The shortcut list shows the bindings for the active keyboard profile",
      focusedHelp ? "" : `hidden=${keyHelp?.hidden}; focus=${(document.activeElement as HTMLElement | null)?.outerHTML.slice(0, 180)}`);
    await t.shot("drop-portal-keyboard-shortcuts");
    t.key("Escape");
    t.log(!!await t.until(() => keyHelp?.hidden && document.activeElement === sendMode && t.$(panel + "[open]")),
      "Escape dismisses shortcut help and restores focus before closing the dialog");

    await t.updateSettings({ keyboardProfile: "vim", vimKeys: true });
    t.key("h");
    await t.until(() => sendMode.getAttribute("aria-pressed") === "true");
    t.key("j");
    const movedDown = document.activeElement === receiveMode && sendMode.getAttribute("aria-pressed") === "true";
    t.key("k");
    const movedUp = document.activeElement === sendMode;
    t.key("l");
    t.log(movedDown && movedUp && !!await t.until(() => document.activeElement === receiveMode
      && receiveMode.getAttribute("aria-pressed") === "true"),
    "Vim h/l switch modes and j/k move focus without activating a control");
    t.key("G");
    const endControl = document.activeElement;
    t.key("g");
    t.key("g");
    t.log(endControl !== document.activeElement && document.activeElement === button("Keyboard shortcuts"),
      "Vim G and gg reach the last and first controls");
    t.key("q", { isComposing: true });
    t.log(!!t.$(panel + "[open]"), "Vim ignores keys from an active input method");
    t.key("q");
    const closedWithVim = !t.$(panel + "[open]");
    t.click(launcher);
    t.log(closedWithVim && !!await t.until(() => t.$(panel + "[open]")), "Vim q closes Device transfers");
    await t.until(() => !button("Receive files").disabled);
    openPairingSettings();
    openDetails("Manual connection");
    const keyboardInput = t.$<HTMLInputElement>(panel + ' input[name="sender-address"]');
    if (!keyboardInput) throw new Error("Missing address field for keyboard check");
    t.typeInto(keyboardInput, "hjklaq");
    keyboardInput.focus();
    for (const key of "hjklaq") t.key(key);
    t.log(keyboardInput.value === "hjklaq" && document.activeElement === keyboardInput
      && receiveMode.getAttribute("aria-pressed") === "true" && !!t.$(panel + "[open]"),
    "Vim shortcuts leave typing in the address field alone");
    t.typeInto(keyboardInput, "");
    t.key("Escape", {}, keyboardInput);
    t.log(!!t.$(panel + "[open]") && !!document.activeElement?.matches(".dt-heading h2"),
      "Vim Escape leaves the address field before closing the dialog");
    t.key("Escape");
    t.log(!t.$(panel + "[open]"), "A second Escape closes the transfer dialog");
    t.click(launcher);
    await t.until(() => !button("Receive files").disabled);
    await t.updateSettings({ keyboardProfile: "explorer", vimKeys: false });
    t.log(button("Receive files").getAttribute("aria-pressed") === "true",
      "Opening device transfers without a selection is ready to receive");
    button("Send files").click();
    await t.until(() => button("Send files").getAttribute("aria-pressed") === "true");
    await checkSelectedMode(sendMode, receiveMode, "dark");
    await t.shot("drop-portal-send-tab-dark");
    await t.updateSettings({ theme: "light" });
    await checkSelectedMode(sendMode, receiveMode, "light");
    await t.shot("drop-portal-send-tab-light");
    t.log(button("Send files").getAttribute("aria-pressed") === "true"
      && !t.$(panel + ' input[name="device-code"]'), "Send opens with file choices and defers the recipient step");
    openPairingSettings();
    button("Copy code").click();
    const copied = await t.until(() => t.$(panel + ' [role="status"]')?.textContent === "Device code copied.");
    const clipboard = await t.api.clipInspect();
    t.log(!!copied && clipboard?.kind === "text" && clipboard.text === code, "Copy code puts the full device code on the clipboard");
    button("Receive files").click();
    const manual = await t.until(() => t.$<HTMLInputElement>(panel + ' input[name="sender-address"]'));
    t.log(!!manual && !manual.closest("details")?.open, "Receive keeps the manual address collapsed");
    await checkSelectedMode(receiveMode, sendMode, "light");
    await t.shot("drop-portal-receive-tab-light");
    await t.updateSettings({ theme: "dark" });
    await t.shot("drop-portal-receive");

    const stagedRows = () => t.$$(panel + "[open] .dt-staged-list li");
    const sourceName = (row: HTMLElement) => t.$(".dt-file-name", row)?.textContent?.trim();
    const stages = (...names: string[]) => {
      const actual = stagedRows().map(sourceName);
      return actual.length === names.length && names.every((name) => actual.includes(name));
    };
    const stagedRow = (name: string) => stagedRows().find((row) => sourceName(row) === name);
    const stagedFileIcon = (name: string) => stagedRow(name)?.querySelector(".ficon img")?.getAttribute("src");
    const stagedFolderIcon = (name: string) => stagedRow(name)?.querySelector(".ficon .ficon-folder");
    const readyToReview = () => !button("Send files").disabled;
    const pickerAction = (picker: HTMLElement, label: string) => {
      const action = t.$$<HTMLButtonElement>("button", picker).find((candidate) => candidate.textContent?.trim() === label);
      if (!action) throw new Error(`Missing picker action: ${label}`);
      return action;
    };
    const pickRows = (picker: HTMLElement) => t.$$(".pick-transfer-selection li", picker);
    const pickerShows = (picker: HTMLElement, ...names: string[]) => {
      const rows = pickRows(picker);
      return picker.textContent?.includes(`Selected (${names.length})`) && rows.length === names.length
        && names.every((name) => rows.some((row) => row.textContent?.trim() === name));
    };
    const listRow = (path: string) => t.$$(".fp-list [data-path]").find((row) => row.getAttribute("data-path") === path);
    const openPicker = async (shortcut = false) => {
      const add = await t.until(() => !button("Add items…").disabled && button("Add items…"));
      if (!add) throw new Error("Missing enabled Add items… button");
      if (shortcut) t.key("a", {}, add);
      else t.click(add);
      const picker = await t.until(() => !t.$(panel + "[open]") && t.$<HTMLElement>(".workspace > .pick-bar.pick-transfer"));
      if (!picker) throw new Error("Missing in-window picker for Add items…");
      t.log(t.$(".pick-ask", picker)?.textContent === "Choose files and folders to offer…", "Add items opens one picker for files and folders");
      return picker;
    };
    const choose = async (picker: HTMLElement, paths: string[], useShortcut = false) => {
      const browser = controller(0);
      if (!browser) throw new Error("Missing picker browser");
      await t.until(() => paths.every((path) => browser.entries().some((entry) => entry.path === path)));
      browser.select(paths);
      const selected = await t.until(() => {
        const entries = browser.explicitSelection?.() ?? [];
        return entries.length === paths.length && paths.every((path) => entries.some((entry) => entry.path === path));
      });
      if (!selected) throw new Error(`Picker could not select ${paths.join(", ")}`);
      const action = pickerAction(picker, "Add items");
      if (useShortcut) t.key("Enter", { ctrlKey: true }, action);
      else t.click(action);
    };

    const vimKeys = t.getState().settings?.vimKeys ?? false;
    const singleClickOpen = t.getState().settings?.singleClickOpen ?? false;
    await t.updateSettings({ vimKeys: false, singleClickOpen: true });
    button("Send files").click();
    const picker = await openPicker();
    const filePane = t.$(".browser.active .folder-pane");
    t.log(!!filePane && picker.getBoundingClientRect().top >= filePane.getBoundingClientRect().bottom - 1,
      "The transfer picker is below the file panes");
    const markdownRow = await t.until(() => listRow(markdown));
    const projectRow = await t.until(() => listRow(project));
    if (!markdownRow || !projectRow) throw new Error("Missing mixed picker fixtures");
    const addItems = pickerAction(picker, "Add items");
    t.click(markdownRow);
    t.log(!!await t.until(() => pickerShows(picker, "mixed-selection.md") && !addItems.disabled),
      "Clicking the Markdown file selects it in the picker with single-click open enabled");
    t.click(projectRow, { ctrlKey: true });
    t.log(!!await t.until(() => pickerShows(picker, "mixed-selection.md", "project")),
      "Ctrl-click adds the folder alongside the Markdown file in the live list");
    t.click(markdownRow, { ctrlKey: true });
    t.log(!!await t.until(() => pickerShows(picker, "project")), "Ctrl-click removes the Markdown file from the live list");
    t.click(projectRow, { ctrlKey: true });
    t.log(!!await t.until(() => pickRows(picker).length === 0 && addItems.disabled
      && t.$(".pick-transfer-count", picker)?.textContent === "Select files or folders"
      && controller(0)?.focused()?.path === project),
      "Deselecting the final row disables Add items while the folder stays focused");

    t.click(markdownRow);
    await t.until(() => pickerShows(picker, "mixed-selection.md"));
    t.click(projectRow, { ctrlKey: true });
    t.log(!!await t.until(() => pickerShows(picker, "mixed-selection.md", "project")
      && pickRows(picker).some((row) => row.textContent?.trim() === "mixed-selection.md" && !!t.$(".ficon img", row))
      && pickRows(picker).some((row) => row.textContent?.trim() === "project" && !!t.$(".ficon-folder", row))),
      "The live selection shows the Markdown file and folder icons");
    await t.shot("drop-portal-mixed-picker");

    if (t.getState().shownBrowsers.includes(1)) {
      const otherRow = await t.until(() => listRow(otherPaneFile));
      if (!otherRow) throw new Error("Missing selection fixture in the second pane");
      t.click(otherRow);
      t.log(!!await t.until(() => pickerShows(picker, "other-pane.txt")),
        "Switching panes updates the live list to the other pane's selection");
      await t.focusPane(0);
      t.log(!!await t.until(() => pickerShows(picker, "mixed-selection.md", "project")),
        "Switching back restores the mixed selection in the live list");
    } else {
      t.note("Active-pane switching check skipped because the fixture's second pane is hidden.");
    }
    t.click(addItems);
    t.log(!!await t.until(() => !t.$(".pick-bar") && stages("mixed-selection.md", "project") && readyToReview()),
      "One picker selection stages a Markdown file and a folder together");
    const listedMarkdownIcon = t.$('.fp-list [data-path$="mixed-selection.md"] .ficon img')?.getAttribute("src");
    t.log(!!listedMarkdownIcon && stagedFileIcon("mixed-selection.md") === listedMarkdownIcon
      && !!t.$('.fp-list [data-path$="project"] .ficon-folder') && !!stagedFolderIcon("project"),
      "Staged Markdown and folder entries use their file list icons");
    await t.shot("drop-portal-mixed-staged");

    await t.updateSettings({ keyboardProfile: "vim", vimKeys: true });
    const cancelledPicker = await openPicker(true);
    t.key("Escape", {}, cancelledPicker);
    t.log(!!await t.until(() => !t.$(".pick-bar") && stages("mixed-selection.md", "project")),
      "Vim a opens Add items and Escape restores the transfer dialog and its staged items");

    const keyboardPicker = await openPicker();
    await choose(keyboardPicker, [offered, project], true);
    t.log(!!await t.until(() => !t.$(".pick-bar") && stages("mixed-selection.md", "project", "offered.txt") && readyToReview()),
      "Ctrl+Enter stages a mixed selection without duplicating an existing folder in Vim mode");
    button("Remove mixed-selection.md").click();
    button("Remove offered.txt").click();
    button("Remove project").click();
    close();
    await t.updateSettings({ vimKeys, singleClickOpen });

    const file = t.$('.fp-list [data-path$="offered.txt"]');
    const second = t.$('.fp-list [data-path$="project"]');
    if (!file || !second) throw new Error("Missing fixture file rows");
    const pane = controller(0);
    if (!pane) throw new Error("Missing file pane");
    pane.select([offered]);
    if (!await t.until(() => pane.explicitSelection?.().map((entry) => entry.path).join() === offered)) {
      throw new Error("Could not select only the file for its context menu");
    }
    const listedFileIcon = t.$(".ficon img", file)?.getAttribute("src");

    const chooseMenu = async (label: string, screenshot?: string) => {
      const item = await t.until(() => t.$$(".menu .mi:not(.disabled)")
        .find((candidate) => t.$(".lbl", candidate)?.textContent === label));
      if (!item) throw new Error(`Missing transfer menu action: ${label}`);
      if (screenshot) await t.shot(screenshot);
      t.click(item);
    };
    t.mouse(file, "contextmenu", { button: 2 });
    await chooseMenu("Send to a nearby device", "drop-portal-file-menu");
    t.log(!!await t.until(() => stages("offered.txt") && readyToReview() && button("Offer files").disabled)
      && !!listedFileIcon && stagedFileIcon("offered.txt") === listedFileIcon,
      "The file menu stages the selected file with its icon and waits for a recipient");
    button("Remove offered.txt").click();
    close();

    t.mouse(second, "contextmenu", { button: 2 });
    await chooseMenu("Send to a nearby device");
    t.log(!!await t.until(() => stages("project") && readyToReview()) && !!stagedFolderIcon("project"),
      "The same context action stages a selected folder with its icon");
    button("Remove project").click();
    close();

    const more = t.$(".fp-more");
    if (!more) throw new Error("Missing folder actions button");
    t.click(more);
    await chooseMenu("Send this folder to a nearby device", "drop-portal-folder-menu");
    const folderName = basename(root);
    t.log(!!await t.until(() => stages(folderName) && readyToReview() && button("Offer files").disabled) && !!stagedFolderIcon(folderName),
      "The folder menu stages the current folder with its icon and waits for a recipient");
    button(`Remove ${folderName}`).click();
    close();

    pane.select([file.getAttribute("data-path")!, second.getAttribute("data-path")!]);
    await t.sleep(60);
    const sidebarLauncher = t.$(".sidebar .main-toolbar " + launcherSelector);
    if (!sidebarLauncher) throw new Error("Missing device transfer launcher for drag and drop");
    (await t.drag(file, sidebarLauncher)).drop();
    const staged = await t.until(() => stages("offered.txt", "project"), 5000);
    t.log(!!staged && !!listedFileIcon && stagedFileIcon("offered.txt") === listedFileIcon && !!stagedFolderIcon("project"),
      "Dragging a mixed selection stages both items with their file list icons");
    openPairingSettings();
    const confirm = button("Offer files");
    t.log(confirm.disabled && button("Send files").getAttribute("aria-pressed") === "true",
      "Dragging opens Send and requires a recipient before sharing");
    const peerField = () => t.$<HTMLInputElement>(panel + ' input[name="device-code"]');
    const addressField = () => t.$<HTMLInputElement>(panel + ' input[name="sender-address"]');
    const entry = peerField();
    if (!entry) throw new Error("Missing device code field");
    t.typeInto(entry, code);
    await t.until(() => t.$$(panel + " summary").some((item) => item.textContent === "Remember device"));
    openDetails("Remember device");
    const name = t.$<HTMLInputElement>(panel + ' input[name="device-name"]');
    if (!name) throw new Error("Missing device name field");
    t.typeInto(name, "Test device");
    const remember = button("Remember device");
    await t.until(() => !remember.disabled, 3000);
    remember.click();
    const remembered = await t.until(() => t.$<HTMLSelectElement>(panel + " select")?.value === code, 3000);
    t.log(!!remembered, "Confirmed device can be saved and selected");
    await t.shot("drop-portal-send-staged");
    const savedRecipient = await t.until(() => t.$<HTMLButtonElement>(
      panel + ' section[aria-label="Saved devices"] button:not(:disabled)'));
    if (!savedRecipient) throw new Error("Missing ready saved recipient");
    t.click(savedRecipient);
    t.log(!!await t.until(() => t.$(panel + " .dt-active-offer")),
      "Selecting a saved recipient starts the offer in one click");
    close();
    const collapse = t.$(".main-toolbar > button:last-child");
    if (!collapse) throw new Error("Missing sidebar collapse button");
    t.click(collapse);
    const expand = await t.until(() => t.$(".sidebar-rail > button"));
    if (!expand) throw new Error("Missing sidebar expand button");
    t.click(expand);
    const reopenedLauncher = await t.until(() => t.$(".sidebar .main-toolbar " + launcherSelector));
    if (!reopenedLauncher) throw new Error("Missing device transfer launcher after expanding the sidebar");
    t.click(reopenedLauncher);
    await t.shot("drop-portal-sending");
    const activeOffer = await t.until(() => !button("Receive files").disabled
      && t.$(panel + "[open] .dt-active-offer"));
    t.log(!!activeOffer, "Collapsing the sidebar preserves the active offer");
    openDetails("Manual connection");
    const port = t.$(panel + " .dt-active-offer details p")?.textContent?.match(/port (\d+)/)?.[1];
    if (!port) throw new Error("Missing active offer port");
    const address = `127.0.0.1:${port}`;
    button("Receive files").click();
    const resolved = await t.until(() => t.$(panel + " .dt-offered-title")?.textContent?.includes("Test device")
      && addressField()?.value.endsWith(`:${port}`), 10000);
    t.log(!!resolved, "Receive automatically finds and authenticates a saved device’s offer");
    const headingFocused = await t.until(() => document.activeElement === t.$(panel + " .dt-offered-title"));
    t.log(!!headingFocused, "Discovery moves keyboard focus to the offered files");
    openDetails("Connection settings");
    openDetails("Manual connection");
    const manualAddress = await t.until(() => {
      const field = addressField();
      return field?.getBoundingClientRect().width ? field : null;
    });
    if (!manualAddress) throw new Error("Missing visible manual address field");
    manualAddress.focus();
    t.typeInto(manualAddress, "127.0.0.1:0");
    const cleared = await t.until(() => !t.$(panel + " .dt-offered-title"));
    t.log(!!cleared && document.activeElement === addressField(), "Editing a verified address retains keyboard focus");
    button("View offered files").click();
    const error = await t.until(() => t.$(panel + ' [role="alert"]'), 5000);
    t.log(!!error, "A failed manual connection shows an error");
    await t.shot("drop-portal-error");
    const newAddress = addressField();
    if (!newAddress) throw new Error("Missing address after failed connection");
    t.typeInto(newAddress, address);
    const view = t.$$<HTMLButtonElement>(panel + " button").find((button) => button.textContent === "View offered files");
    if (!view) throw new Error("Missing view offer button");
    t.click(view);
    const rows = await t.until(() => t.$$(panel + " li").some((row) => row.textContent?.includes("project/second.txt")), 5000);
    t.log(!!rows && !!t.$(panel + ' input[aria-label="Select project/empty"]'),
      "Modal displays the nested file and the empty folder");
    await t.shot("drop-portal-offer");

    const previewButton = t.$(panel + ' button[aria-label="Preview project/preview.txt"]');
    if (!previewButton) throw new Error("Missing text preview button");
    t.click(previewButton);
    const sample = await t.until(() => t.$(panel + " figure pre")?.textContent === previewText, 5000);
    t.log(!!sample && (t.$(panel + " figure")?.textContent?.includes("64 KiB") ?? false), "Remote preview displays exactly the first 64 KiB");
    const compareButton = t.$$<HTMLButtonElement>(panel + " figure button")
      .find((button) => button.textContent === "Compare with local file…");
    t.log(!!compareButton && !compareButton.disabled, "Text preview offers comparison with a local file");
    const localComparison = join(root, "local-comparison.txt");
    await t.api.saveText(localComparison, previewText + "C", undefined, true);
    const comparisonOffer = await t.api.dropPortalManifest(address, code);
    const remoteEntry = comparisonOffer.entries.find((entry) => entry.name === "preview.txt");
    if (!remoteEntry) throw new Error("Missing remote comparison fixture");
    const { value: comparison } = await t.api.dropPortalCompare(address, code, comparisonOffer.offerId, remoteEntry.entry_id, localComparison);
    t.log(!comparison.identical && (comparison.diff.leftLines.at(-1)?.endsWith("C") ?? false)
      && (comparison.diff.rightLines.at(-1)?.endsWith("B") ?? false), "Comparison sees the change beyond the preview limit");
    const preview = t.$(panel + " figure");
    const previewBounds = preview?.getBoundingClientRect();
    const actionsBounds = t.$(panel + " .dt-preview-actions")?.getBoundingClientRect();
    const fits = !!preview && preview.scrollWidth <= preview.clientWidth + 2 && !!previewBounds && !!actionsBounds
      && actionsBounds.left >= previewBounds.left - 2 && actionsBounds.right <= previewBounds.right + 2;
    t.log(fits, "A long preview line keeps its actions in view",
      fits ? "" : `preview=${preview?.scrollWidth}/${preview?.clientWidth}, actions=${actionsBounds?.right}, edge=${previewBounds?.right}`);
    await t.shot("drop-portal-preview");
    const closePreview = t.$$<HTMLButtonElement>(panel + " figure button").find((button) => button.textContent === "Close preview");
    if (!closePreview) throw new Error("Missing close preview button");
    t.key("Escape", {}, closePreview);
    t.log(!!await t.until(() => document.activeElement === t.$(panel + ' button[aria-label="Preview project/preview.txt"]')),
      "Closing preview returns focus to the file");

    const destinationPicker = async (action: Element): Promise<HTMLElement> => {
      t.click(action);
      const picker = await t.until(() => !t.$(panel + "[open]") && t.$<HTMLElement>(".workspace > .pick-bar.pick-transfer"));
      if (!picker) throw new Error("Missing in-window transfer destination picker");
      t.log(t.$(".pick-ask", picker)?.textContent === "Choose save location", "Saving opens the destination picker in Gall");
      return picker;
    };
    const folderShown = (picker: HTMLElement, path: string) => t.$(".pick-transfer-destination", picker)?.textContent?.includes(path);
    const chooseDestinationFolder = async (picker: HTMLElement, path: string) => {
      const browser = t.getState().session?.activeBrowser ?? 0;
      if (t.activePath(browser) !== root) {
        const parent = t.$('.browser.active .fp-nav-name button[title^="Parent folder"]');
        if (!parent) throw new Error("Missing parent folder button while choosing a destination");
        t.click(parent);
        if (!await t.until(() => t.activePath(browser) === root)) throw new Error("Could not return to the transfer fixture folder");
      }
      const row = await t.until(() => listRow(path));
      if (!row) throw new Error(`Missing destination folder: ${path}`);
      t.mouse(row, "dblclick", { detail: 2 });
      t.log(!!await t.until(() => t.activePath(browser) === path && folderShown(picker, path)),
        "The displayed destination follows the active Gall folder");
    };
    const transferReady = () => !t.$(".pick-bar") && !!t.$(panel + "[open]") && !button("Receive files").disabled;

    const imageButton = t.$(panel + ' button[aria-label="Preview project/photo.png"]');
    if (!imageButton) throw new Error("Missing image preview button");
    t.click(imageButton);
    const thumbnail = await t.until(() => {
      const image = t.$<HTMLImageElement>(panel + " figure img");
      return image?.naturalWidth === 384 && image.naturalHeight === 192;
    }, 5000);
    t.log(!!thumbnail, "Image preview renders a reduced 384 × 192 thumbnail");
    await t.shot("drop-portal-image-preview");
    const savePreview = t.$$(panel + " figure button").find((candidate) => candidate.textContent === "Save");
    if (!savePreview) throw new Error("Missing Save action in the image preview");
    const cancelledSave = await destinationPicker(savePreview);
    t.log(t.$<HTMLInputElement>(".pick-name", cancelledSave)?.value === "photo.png", "Saving from a preview suggests its file name");
    t.click(pickerAction(cancelledSave, "Cancel"));
    t.log(!!await t.until(transferReady) && !(await t.api.pathResolve(join(root, "photo.png"))).exists,
      "Cancelling the destination returns to Device transfers without downloading the preview");
    const dismissImage = t.$$(panel + " figure button").find((candidate) => candidate.textContent === "Close preview");
    if (dismissImage) t.click(dismissImage);

    if (hasVideo) {
      const videoButton = await t.until(() => t.$(panel + ' button[aria-label="Preview project/clip.mp4"]'));
      if (!videoButton) throw new Error("Missing video preview button");
      t.click(videoButton);
      const video = await t.until(() => {
        const element = t.$<HTMLVideoElement>(panel + " figure video");
        return element && element.readyState >= HTMLMediaElement.HAVE_METADATA ? element : null;
      }, 8000);
      t.log(!!video && Number.isFinite(video.duration) && video.duration > 0, "Video preview reads duration from the remote file");
      if (video) {
        video.muted = true;
        await video.play();
        const playing = await t.until(() => video.currentTime > 0.1, 5000);
        t.log(!!playing, "Video preview plays remote media");
        video.pause();
        video.currentTime = video.duration / 2;
        const seeked = await t.until(() => !video.seeking && video.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA
          && Math.abs(video.currentTime - video.duration / 2) < 0.1, 5000);
        t.log(!!seeked, "Video preview seeks to a different position");
        await t.shot("drop-portal-video-preview");
      }
      const cancel = new Event("cancel", { cancelable: true });
      t.$(panel)?.dispatchEvent(cancel);
      t.log(cancel.defaultPrevented && !!await t.until(() => t.$(panel + "[open]") && !t.$(panel + " figure")),
        "A native dialog cancellation closes the video preview before the transfer window");
    }


    const singleDestination = await t.api.createDir(root, "receive-one");
    const destination = await t.api.createDir(root, "receive-selection");
    const allDestination = await t.api.createDir(root, "receive-all");
    const saveOffered = await t.until(() => t.$(panel + ' button[aria-label="Save offered.txt"]'));
    if (!saveOffered) throw new Error("Missing Save action for the offered file");
    const singlePicker = await destinationPicker(saveOffered);
    const pickName = t.$<HTMLInputElement>(".pick-name", singlePicker);
    if (!pickName) throw new Error("Missing name input for saving an offered file");
    t.log(pickName.value === "offered.txt" && !!folderShown(singlePicker, root),
      "Saving one item suggests its file name and the current folder");
    await chooseDestinationFolder(singlePicker, singleDestination);
    pickName.focus();
    t.typeInto(pickName, "renamed.txt");
    await t.shot("drop-portal-save-location");
    t.click(pickerAction(singlePicker, "Save"));
    if (!await t.until(transferReady, 7000)) throw new Error("The single-file transfer did not return to Device transfers");
    t.log((await t.api.readTextFile(join(singleDestination, "renamed.txt"))).text === text
      && !(await t.api.pathResolve(join(singleDestination, "offered.txt"))).exists,
      "Saving one item writes the correct bytes under the new name in the chosen folder");

    // Verify checkpoint progress separately from the picker and its destination.
    const offer = await t.api.dropPortalManifest(address, code);
    const offsets: number[] = [];
    const fileId = offer.entries.find((entry) => entry.name === "offered.txt")?.entry_id;
    if (fileId === undefined) throw new Error("Missing offered file");
    let pausable = false;
    const finished = await t.api.dropPortalDownload(address, code, offer.offerId, fileId, target, (offset, canPause) => {
      offsets.push(offset);
      pausable ||= canPause;
    }, crypto.randomUUID());
    await t.until(() => offsets.at(-1) === text.length, 3000);
    t.log(pausable, "The desktop receives pause availability for checkpointed transfers");
    t.log(finished.completed && finished.address === address, "The desktop receives the verified final address");
    t.log(offsets[0] === 0 && offsets.at(-1) === text.length, "Desktop progress reports the committed file size");
    t.log((await t.api.readTextFile(target)).text === text, "Desktop download saves the selected file");
    const options = t.$$<HTMLInputElement>(panel + ' input[type="checkbox"]');
    for (const option of options) {
      if (!["Select project/preview.txt", "Select project/photo.png", "Select project/clip.mp4"].includes(option.getAttribute("aria-label") ?? "")) option.click();
    }
    const saveSelection = t.$$<HTMLButtonElement>(panel + " button").find((button) => button.textContent === "Save selection…");
    t.log(options.length === (hasVideo ? 6 : 5) && !!saveSelection && !saveSelection.disabled, "Selecting files enables batch save");

    const batch = offer.entries.filter((entry) => !["preview.txt", "photo.png", "clip.mp4"].includes(entry.name));
    const batchIds = batch.map((entry) => entry.entry_id);
    const selectedPicker = await destinationPicker(button("Save selection…"));
    t.log(!t.$(".pick-name", selectedPicker), "Saving a selection chooses a folder without a file name");
    await chooseDestinationFolder(selectedPicker, destination);
    t.click(pickerAction(selectedPicker, "Save here"));
    if (!await t.until(transferReady, 7000)) throw new Error("The selected batch did not return to Device transfers");
    t.log(
      (await t.api.readTextFile(join(destination, "offered.txt"))).text === text
        && (await t.api.readTextFile(join(join(destination, "project"), "second.txt"))).text === "Second Drop Portal fixture\n",
      "Batch download preserves the nested path",
    );
    t.log(
      (await t.api.pathResolve(join(join(destination, "project"), "empty"))).isDir,
      "Batch download recreates the selected empty folder",
    );
    t.log(
      !(await t.api.pathResolve(join(join(destination, "project"), "preview.txt"))).exists
        && !(await t.api.pathResolve(join(join(destination, "project"), "photo.png"))).exists
        && !(await t.api.pathResolve(join(join(destination, "project"), "clip.mp4"))).exists,
      "A previewed file stays remote unless selected for download",
    );

    const partial = t.$<HTMLInputElement>(panel + ' input[aria-label="Select offered.txt"]');
    if (!partial) throw new Error("Missing offered file checkbox before Save all");
    if (!partial.checked) partial.click();
    t.log(!!await t.until(() => t.$$(panel + ' input[type="checkbox"]:checked').length === 1),
      "A partial selection is present before Save all");
    const allPicker = await destinationPicker(button("Save all…"));
    t.log(!t.$(".pick-name", allPicker), "Saving all offered items chooses a folder without a file name");
    await chooseDestinationFolder(allPicker, allDestination);
    await t.shot("drop-portal-save-all-location");
    t.click(pickerAction(allPicker, "Save here"));
    if (!await t.until(transferReady, 10000)) throw new Error("Saving all items did not return to Device transfers");
    const allProject = join(allDestination, "project");
    const allPhoto = await t.api.pathResolve(join(allProject, "photo.png"));
    const allVideo = await t.api.pathResolve(join(allProject, "clip.mp4"));
    t.log((await t.api.readTextFile(join(allDestination, "offered.txt"))).text === text
      && (await t.api.readTextFile(join(allProject, "second.txt"))).text === "Second Drop Portal fixture\n"
      && (await t.api.readTextFile(join(allProject, "preview.txt"))).text === previewText + "B"
      && (await t.api.pathResolve(join(allProject, "empty"))).isDir && allPhoto.exists && (!hasVideo || allVideo.exists),
      "Save all downloads checked and unchecked items, including the empty folder");

    const repeatedOffsets: number[] = [];
    const batchBytes = batch.reduce((total, entry) => total + entry.size, 0);
    await t.api.dropPortalDownloadMany(address, code, offer.offerId, batchIds, destination, (offset) => repeatedOffsets.push(offset));
    await t.until(() => repeatedOffsets.length >= 2, 3000);
    t.log(repeatedOffsets.length >= 2 && repeatedOffsets.every((offset) => offset === batchBytes), "A repeated batch verifies and skips files already saved");
    const changed = join(destination, "offered.txt");
    const changedContents = "X" + text.slice(1);
    await t.api.saveText(changed, changedContents);
    let rejected = false;
    try {
      await t.api.dropPortalDownloadMany(address, code, offer.offerId, batchIds, destination, () => {});
    } catch (error) {
      rejected = String(error).includes("Conflicting destination name");
    }
    t.log(rejected && (await t.api.readTextFile(changed)).text === changedContents, "A repeated batch preserves a modified destination");
    openDetails("Connection settings");
    openDetails("Manage saved device");
    button("Forget device").click();
    const removed = await t.until(() => !t.$(panel + " select") && peerField()?.value === "", 3000);
    t.log(!!removed && (await t.api.dropPortalDevices()).length === 0, "Forgetting removes the device and clears the active offer");

    close();
    t.log(!t.$(panel + "[open]"), "Modal closes");
  } catch (error) {
    t.log(false, "Device transfer scenario", String(error));
  } finally {
    await t.api.dropPortalCancel();
  }
}
