// Keyboard shortcuts (see docs/01-feature-inventory.md, M:shortcutkeys).
// Users can override any action via settings.shortcuts (C-04).
import type { Settings } from "../api/types";

export type KeyboardProfile = NonNullable<Settings["keyboardProfile"]>;
export const KEYBOARD_PROFILES: Record<KeyboardProfile, string> = {
  explorer: "Windows Explorer", totalCommander: "Total Commander", vim: "Vim",
};

/** Older settings only recorded whether Vim keys were enabled. */
export function keyboardProfile(s?: Pick<Settings, "keyboardProfile" | "vimKeys"> | null): KeyboardProfile {
  return s?.keyboardProfile ?? (s?.vimKeys ? "vim" : "explorer");
}

export function keyboardSettings(s: Settings, patch: Partial<Settings> = {}): Settings {
  const profile = patch.keyboardProfile ?? (patch.vimKeys === undefined
    ? keyboardProfile(s) : patch.vimKeys ? "vim" : "explorer");
  return { ...s, ...patch, keyboardProfile: profile, vimKeys: profile === "vim" };
}

export type Action =
  | "open" | "openWith" | "parent" | "back" | "forward" | "editPath" | "copyPath" | "copyFolderPath"
  | "rename" | "copyToOther" | "moveToOther" | "duplicate" | "delete" | "deletePermanent" | "properties"
  | "tag" | "longNames" | "newFile" | "newFolder" | "newNote" | "newWindow" | "newTab" | "reopenTab" | "closeTab"
  | "nextTab" | "prevTab" | "focusOther" | "copy" | "cut" | "paste" | "pasteAsLinks" | "preview"
  | "selectAll" | "toggleSelect" | "refresh" | "toggleHidden" | "toggleHiddenAll" | "toggleColumns" | "toggleSidebar"
  | "togglePreviewPane" | "swapBrowsers" | "notifications" | "search" | "terminal" | "terminalWith" | "edit" | "editWith" | "openWithSettings" | "undo" | "reloadTheme"
  | "settings" | "layoutNext" | "tabFromClipboard" | "contextMenu"
  | "quickOpen" | "commandPalette" | "grepFolder" | "grepRoot" | "keyHelp" | "togglePin"
  // List motions (used by vim keys; not bound to chords by default)
  | "cursorDown" | "cursorUp" | "cursorTop" | "cursorBottom" | "halfPageDown" | "halfPageUp"
  | "enter" | "filter" | "selectDown" | "goHome" | "goRoot"
  | "tab1" | "tab2" | "tab3" | "tab4" | "tab5" | "tab6" | "tab7" | "tab8" | "tab9"
  | "workspace1" | "workspace2" | "workspace3" | "workspace4" | "workspace5"
  | "workspace6" | "workspace7" | "workspace8" | "workspace9"
  | "workspaceNew" | "workspaceNext" | "workspacePrev" | "workspaceClose" | "workspaceRename"
  | "pairToggle" | "pairCycleMode" | "pairFlowSend" | "pairFlowFlip" | "gravityAccept" | "gravityDismiss"
  | "focusLeft" | "focusRight"
  | "sortName" | "sortNameDesc" | "sortSize" | "sortSizeDesc" | "sortModified" | "sortModifiedDesc"
  | "sortExt" | "sortExtDesc" | "sortCreated" | "sortCreatedDesc"
  | "gitGraph" | "gitFileHistory" | "worktrees" | "compare" | "compareClipboard" | "compareGitHead" | "compareGitLastChange" | "compareGitCommit" | "compareFolders" | "mergeFiles" | "applyPatch" | "favoritesImport" | "openArchiveUrl"
  // Archives and the rest of the context menu (vim / leader keys; no chords by default)
  | "extractHere" | "extractToFolder" | "extractToOther" | "compressZip" | "compressAs"
  | "reveal" | "viewNext" | "toggleFoldersOnTop" | "visualMode" | "folderSizes"
  // Grouping of the list by type
  | "groupNext" | "groupOrderNext" | "groupToggle" | "groupCollapseAll" | "groupExpandAll";

export const DEFAULT_KEYMAP: Record<Action, string[]> = {
  open: ["Enter"],
  openWith: ["Ctrl+Enter"],
  parent: ["Backspace", "Alt+ArrowUp"],
  back: ["Alt+ArrowLeft"],
  forward: ["Alt+ArrowRight"],
  editPath: ["\\", "Alt+D", "Ctrl+L"],
  copyPath: ["Ctrl+Shift+C"],
  copyFolderPath: ["Ctrl+Shift+Alt+C"],
  rename: ["F2", "Shift+F6"],
  copyToOther: ["Alt+C"],
  moveToOther: ["Alt+M", "F6"],
  duplicate: ["Ctrl+D"],
  delete: ["Delete", "F8"],
  deletePermanent: ["Shift+Delete"],
  properties: ["Ctrl+I", "Alt+Enter"],
  tag: ["Ctrl+Alt+T"],
  longNames: ["F7", "Ctrl+Alt+L"],
  newFile: ["Ctrl+N"],
  newFolder: ["Ctrl+Shift+N"],
  newNote: ["Alt+N"],
  // Ctrl+Shift+N stays "New folder" in every profile (Nautilus / Explorer habit).
  newWindow: ["Ctrl+Alt+N"],
  newTab: ["Ctrl+T"],
  reopenTab: ["Ctrl+Shift+T"],
  tabFromClipboard: ["Ctrl+Shift+Alt+T"],
  closeTab: ["Ctrl+W"],
  nextTab: ["Ctrl+Tab"],
  prevTab: ["Ctrl+Shift+Tab"],
  focusOther: ["Alt+F", "Tab"],
  copy: ["Ctrl+C", "Ctrl+Insert"],
  cut: ["Ctrl+X"],
  paste: ["Ctrl+V", "Shift+Insert"],
  pasteAsLinks: ["Ctrl+Shift+V"],
  preview: ["Space"],
  selectAll: ["Ctrl+A"],
  toggleSelect: ["Ctrl+Space"],
  refresh: ["F5", "Ctrl+R"],
  toggleHidden: ["Ctrl+H"],
  toggleHiddenAll: ["Ctrl+.", "Ctrl+Shift+H"],
  toggleColumns: ["`"],
  toggleSidebar: ["Alt+S"],
  togglePreviewPane: ["Alt+P"],
  // Total Commander's "swap panels".
  swapBrowsers: ["Ctrl+U"],
  notifications: ["Shift+~"],
  search: ["F3", "Alt+F7"],
  quickOpen: ["Ctrl+P", "Ctrl+E"],
  commandPalette: ["Ctrl+Shift+P", "F1"],
  grepFolder: ["Ctrl+F"],
  grepRoot: ["Ctrl+Shift+F"],
  keyHelp: ["?", "Ctrl+/", "Shift+F1"],
  togglePin: ["Ctrl+B"],
  cursorDown: [],
  cursorUp: [],
  cursorTop: [],
  cursorBottom: [],
  halfPageDown: [],
  halfPageUp: [],
  enter: [],
  filter: [],
  selectDown: ["Insert"],
  goHome: [],
  goRoot: [],
  tab1: [], tab2: [], tab3: [], tab4: [], tab5: [], tab6: [], tab7: [], tab8: [], tab9: [],
  workspace1: ["Alt+1"], workspace2: ["Alt+2"], workspace3: ["Alt+3"], workspace4: ["Alt+4"],
  workspace5: ["Alt+5"], workspace6: ["Alt+6"], workspace7: ["Alt+7"], workspace8: ["Alt+8"], workspace9: ["Alt+9"],
  workspaceNew: ["Ctrl+Shift+Alt+N"], workspaceNext: ["Ctrl+Alt+PageDown"], workspacePrev: ["Ctrl+Alt+PageUp"],
  workspaceClose: ["Ctrl+Shift+Alt+W"], workspaceRename: [],
  pairToggle: ["Ctrl+Alt+P"], pairCycleMode: ["Ctrl+Alt+M"], pairFlowSend: ["Ctrl+Shift+Enter"], pairFlowFlip: [],
  gravityAccept: ["Alt+G"], gravityDismiss: [],
  focusLeft: [], focusRight: [],
  sortName: ["Ctrl+F3"], sortNameDesc: [], sortSize: ["Ctrl+F6"], sortSizeDesc: [], sortModified: ["Ctrl+F5"], sortModifiedDesc: [],
  sortExt: ["Ctrl+F4"], sortExtDesc: [], sortCreated: [], sortCreatedDesc: [],
  gitGraph: [], gitFileHistory: [], worktrees: ["Ctrl+Alt+W"], compare: ["Ctrl+Shift+D"], compareClipboard: [], compareGitHead: [], compareGitLastChange: [], compareGitCommit: [], applyPatch: [], mergeFiles: [], compareFolders: ["Ctrl+Alt+D"], favoritesImport: [], openArchiveUrl: [],
  extractHere: [], extractToFolder: [], extractToOther: [], compressZip: [], compressAs: [],
  reveal: [], viewNext: [], toggleFoldersOnTop: [], visualMode: [],
  folderSizes: ["Ctrl+Alt+S"],
  groupNext: ["Ctrl+F7"], groupOrderNext: [], groupToggle: [], groupCollapseAll: [], groupExpandAll: [],
  terminal: ["F10"],
  terminalWith: ["Ctrl+F10"],
  edit: ["F4", "Ctrl+Alt+E"],
  editWith: ["Shift+F4"],
  openWithSettings: [],
  undo: ["Ctrl+Z"],
  reloadTheme: ["Ctrl+Shift+F5"],
  settings: ["Ctrl+,"],
  layoutNext: ["Ctrl+Shift+L"],
  contextMenu: ["Shift+F10", "ContextMenu"],
};

export function defaultKeymap(profile: KeyboardProfile): Record<Action, string[]> {
  const help = { commandPalette: ["Ctrl+Shift+P"], keyHelp: ["?", "F1", "Ctrl+/", "Shift+F1"] };
  if (profile === "explorer") return {
    ...DEFAULT_KEYMAP, ...help,
    editPath: ["Alt+D", "Ctrl+L", "F4", "\\"],
    edit: ["Ctrl+Alt+E"],
    focusOther: ["F6", "Tab", "Alt+F"],
    moveToOther: ["Alt+M"],
  };
  if (profile === "totalCommander") return {
    ...DEFAULT_KEYMAP, ...help,
    rename: ["Shift+F6"],
    refresh: ["F2", "Ctrl+R"],
    preview: ["F3", "Space"],
    search: ["Alt+F7"],
    copyToOther: ["F5", "Alt+C"],
    moveToOther: ["F6", "Alt+M"],
    newFolder: ["F7", "Ctrl+Shift+N"],
    longNames: ["Ctrl+Alt+L"],
  };
  return DEFAULT_KEYMAP;
}

export const ACTION_LABELS: Record<Action, string> = {
  open: "Open", openWith: "Open with…", parent: "Parent folder", back: "Back", forward: "Forward",
  editPath: "Edit path", copyPath: "Copy path of selection", copyFolderPath: "Copy current folder path",
  rename: "Rename", copyToOther: "Copy to other browser", moveToOther: "Move to other browser",
  duplicate: "Duplicate", delete: "Move to trash", deletePermanent: "Delete permanently",
  properties: "Properties", tag: "Colour tag", longNames: "Show long names", newFile: "New file from template",
  newFolder: "New folder", newNote: "New note", newWindow: "New window (this folder)", newTab: "New tab", reopenTab: "Reopen closed tab",
  tabFromClipboard: "New tab from clipboard path", closeTab: "Close tab", nextTab: "Next tab",
  prevTab: "Previous tab", focusOther: "Focus other browser", copy: "Copy", cut: "Cut", paste: "Paste",
  pasteAsLinks: "Paste as links", preview: "Preview window", selectAll: "Select all",
  toggleSelect: "Toggle selection", refresh: "Refresh", toggleHidden: "Show hidden files",
  toggleHiddenAll: "Show hidden files (both browsers)",
  toggleColumns: "Toggle columns / breadcrumbs", toggleSidebar: "Toggle sidebar",
  togglePreviewPane: "Toggle details pane (this browser)", swapBrowsers: "Swap folders of the two browsers", notifications: "Notifications",
  terminal: "Terminal here", terminalWith: "Terminal here with…", edit: "Edit in editor", editWith: "Edit with…", openWithSettings: "Default programs (Settings › Open with)", undo: "Undo", reloadTheme: "Reload theme", settings: "Settings",
  layoutNext: "Next layout", contextMenu: "Context menu",
  search: "Search names (wildcards, tags)",
  quickOpen: "Go to file… (Quick Open)", commandPalette: "Command palette",
  grepFolder: "Find in files: this folder", grepRoot: "Find in files: whole system",
  keyHelp: "Keyboard shortcuts", togglePin: "Pin / unpin current folder in the sidebar", cursorDown: "Cursor down", cursorUp: "Cursor up",
  cursorTop: "First item", cursorBottom: "Last item", halfPageDown: "Half page down",
  halfPageUp: "Half page up", enter: "Enter folder / open", filter: "Filter this folder",
  selectDown: "Toggle selection and move down", goHome: "Go to home folder", goRoot: "Go to file system root",
  tab1: "Go to tab 1", tab2: "Go to tab 2", tab3: "Go to tab 3", tab4: "Go to tab 4", tab5: "Go to tab 5",
  tab6: "Go to tab 6", tab7: "Go to tab 7", tab8: "Go to tab 8", tab9: "Go to tab 9",
  workspace1: "Switch to workspace 1", workspace2: "Switch to workspace 2", workspace3: "Switch to workspace 3",
  workspace4: "Switch to workspace 4", workspace5: "Switch to workspace 5", workspace6: "Switch to workspace 6",
  workspace7: "Switch to workspace 7", workspace8: "Switch to workspace 8", workspace9: "Switch to workspace 9",
  workspaceNew: "New workspace", workspaceNext: "Next workspace", workspacePrev: "Previous workspace",
  workspaceClose: "Close workspace", workspaceRename: "Rename workspace",
  pairToggle: "Pair / unpair active tabs", pairCycleMode: "Cycle tab pair mode (Linked / Tandem / Flow)",
  pairFlowSend: "Send selection across Flow bridge", pairFlowFlip: "Reverse Flow bridge direction",
  gravityAccept: "Open & pair suggested ghost tab", gravityDismiss: "Dismiss ghost tab suggestion",
  focusLeft: "Focus left browser", focusRight: "Focus right browser",
  sortName: "Sort by name", sortNameDesc: "Sort by name, descending", sortSize: "Sort by size",
  sortSizeDesc: "Sort by size, largest first", sortModified: "Sort by date modified, oldest first",
  sortModifiedDesc: "Sort by date modified, newest first", sortExt: "Sort by type", sortExtDesc: "Sort by type, descending",
  sortCreated: "Sort by date created, oldest first", sortCreatedDesc: "Sort by date created, newest first",
  compare: "Compare files (two selected, or with the other panel)", compareClipboard: "Compare file with clipboard",
  compareGitHead: "Compare file with Git HEAD (my changes)",
  compareGitLastChange: "Show the last Git change to this file",
  compareGitCommit: "Compare file with a Git commit",
  gitGraph: "Open Git graph",
  gitFileHistory: "Open file history",
  worktrees: "Switch worktree…",
  compareFolders: "Compare the folders of both panels (sync)",
  mergeFiles: "Merge three files (base, local, remote) into a result",
  applyPatch: "Apply a patch (unified, context or normal) to the files of a folder",
  favoritesImport: "Import favorites…",
  openArchiveUrl: "Open archive from the web…",
  extractHere: "Extract here", extractToFolder: "Extract each archive to its own folder",
  extractToOther: "Extract to other browser", compressZip: "Compress to .zip", compressAs: "Compress: name and format…",
  reveal: "Show in system file manager", viewNext: "Next view (details, names, icons…)",
  toggleFoldersOnTop: "Folders on top", visualMode: "Visual mode (motions extend the selection)",
  folderSizes: "Calculate folder sizes (selected, else all here)",
  groupNext: "Next grouping (none, folders first, type…)", groupOrderNext: "Next order of the groups",
  groupToggle: "Collapse / expand the group", groupCollapseAll: "Collapse all groups", groupExpandAll: "Expand all groups",
};

type KeyLike = { key: string; code?: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey?: boolean; getModifierState?: (k: "AltGraph") => boolean };

/** True when AltGr typed a character: on Windows AltGr arrives as Ctrl+Alt, so "\" (AltGr+Q,
 *  Slovenian), "@" (AltGr+Q, German) or "ś" (AltGr+S, Polish) would otherwise look like the
 *  shortcuts Ctrl+Alt+Q / Ctrl+Alt+S. A real Ctrl+Alt+T gives the key's own letter "t". */
export function altGrChar(e: KeyLike): boolean {
  if (e.key.length !== 1 || e.metaKey) return false;
  if (!((e.ctrlKey && e.altKey) || e.getModifierState?.("AltGraph"))) return false;
  const m = /^(?:Key|Digit)(.)$/.exec(e.code ?? "");
  return !m || e.key.toLowerCase() !== m[1].toLowerCase();
}

export const IS_MAC = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent || "");

/** The name of the tapped Ctrl key (the leader "Ctrl Ctrl"). The tap is the Control key on every
 *  system (App.tsx listens for "Control"), so macOS writes it as Control: `platformLabel` would
 *  turn "Ctrl" into Cmd, a key that does not open the menu. */
export function ctrlTapName(mac = IS_MAC): string {
  return mac ? "Control" : "Ctrl";
}

/** English texts whose "Ctrl" is that tap, not the Cmd of a chord. */
const CTRL_TAP_TEXTS = new Set([
  "Ctrl Ctrl", "Ctrl twice", "Ctrl twice (default)", "Ctrl once",
  "All profiles keep custom shortcuts and Gall features. Explorer and Commander: tap Ctrl twice for the full command menu. Vim: press Space.",
]);

/** `platformLabel` for a (translated) text given by its English source: a text about the Ctrl tap
 *  names Control on macOS. */
export function platformText(source: string, text: string, mac = IS_MAC): string {
  return platformLabel(CTRL_TAP_TEXTS.has(source) ? text.replace(/\bCtrl\b/g, ctrlTapName(mac)) : text, mac);
}

/** A shortcut label as the platform writes it: macOS has no Ctrl key for these chords, Cmd
 *  does them ("Ctrl+P" → "Cmd+P"; Option instead of Alt). Chords are stored with Ctrl. */
export function platformLabel(label: string, mac = IS_MAC): string {
  return mac ? label.replace(/\bCtrl\/Cmd\b/g, "Cmd").replace(MAC_SYSTEM_CHORD, "Control+").replace(/\bCtrl\b/g, "Cmd").replace(/\bAlt\b/g, "Option") : label;
}

/** Ctrl+Tab and Ctrl+Space stay on Control on macOS: Cmd+Tab switches applications and Cmd+Space
 *  opens Spotlight, so those never reach Gall (Control does: Cmd and Ctrl both count as Ctrl). */
const MAC_SYSTEM_CHORD = /\bCtrl\+(?=(?:Shift\+)?(?:Tab|Space)\b)/g;
export function macSystemChord(keys: readonly string[]): boolean {
  const last = keys[keys.length - 1];
  return keys[0] === "Ctrl" && (last === "Tab" || last === "Space");
}

/** macOS: a character typed with Option, the Mac's AltGr ("@" is Option+L, "[" Option+5
 *  on German and Slovenian layouts). It is typed text unless the chord is a shortcut
 *  (`isShortcut`: Option+C stays "Copy to other browser"). */
export function optionChar(e: KeyLike & { shiftKey?: boolean }, isShortcut: (chord: string) => boolean, mac = IS_MAC): boolean {
  if (!mac || !e.altKey || e.ctrlKey || e.metaKey || e.key.length !== 1) return false;
  const m = /^(?:Key|Digit)(.)$/.exec(e.code ?? "");
  if (m && e.key.toLowerCase() === m[1].toLowerCase()) return false;
  return !isShortcut(chordOf({ ...e, shiftKey: !!e.shiftKey }));
}

/** A key that types `e.key` into a text the app keeps itself (the quick filter): no
 *  modifier, AltGr (Windows, Linux) or Option (macOS) when no shortcut has the chord. */
export function typedChar(e: KeyLike & { shiftKey?: boolean }, isShortcut: (chord: string) => boolean, mac = IS_MAC): boolean {
  if (e.key.length !== 1) return false;
  return (!e.ctrlKey && !e.altKey && !e.metaKey) || altGrChar(e) || optionChar(e, isShortcut, mac);
}

/** Ctrl, or Cmd on macOS: the key that [`chordOf`] reads as "Ctrl". For windows that read
 *  their own keys (Ctrl+Enter, Ctrl+S, Ctrl+click), so Cmd works there as in the shortcuts. */
export function primaryMod(e: { ctrlKey: boolean; metaKey: boolean }): boolean {
  return e.ctrlKey || e.metaKey;
}

/** Normalises a keyboard event to a chord string like "Ctrl+Shift+N". */
export function chordOf(ev: KeyLike & { shiftKey: boolean }): string {
  // A character typed with AltGr is that character, without the Ctrl and Alt it came with.
  const e = altGrChar(ev) ? { ...ev, key: ev.key, code: undefined, ctrlKey: false, altKey: false } : ev;
  let key = e.key;
  if (key === " ") key = "Space";
  // With Alt held, e.key may be a composed character; fall back to the physical key.
  // For digits, preserve ASCII punctuation composed via Option on EU Mac layouts (e.g. Option+5 → "[").
  if (e.altKey && e.code && /^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  else if (e.altKey && e.code && /^Digit[0-9]$/.test(e.code) && !/^[\x20-\x7e]$/.test(key)) key = e.code.slice(5);
  if (key.length === 1) key = key.toUpperCase();
  const mods: string[] = [];
  if (e.ctrlKey || e.metaKey) mods.push("Ctrl");
  // Shift is implicit in shifted symbols like "~", except when other modifiers are present.
  if (e.shiftKey && (key.length > 1 || /[A-Z0-9]/.test(key) || mods.length || e.altKey || key === "~")) mods.push("Shift");
  if (e.altKey) mods.push("Alt");
  if (["Control", "Shift", "Alt", "Meta"].includes(key)) return mods.join("+");
  return [...mods, key].join("+");
}

/** macOS names of the stored modifiers: Cmd does what Ctrl does, Option what Alt does. */
const MOD_ALIASES: Record<string, string> = { cmd: "Ctrl", command: "Ctrl", meta: "Ctrl", "⌘": "Ctrl", option: "Alt", opt: "Alt", "⌥": "Alt" };

export function normalizeChord(c: string): string {
  const parts = c.split("+").map((p) => p.trim()).filter(Boolean).map((p) => MOD_ALIASES[p.toLowerCase()] ?? p);
  const order = ["Ctrl", "Shift", "Alt"];
  const mods = order.filter((m) => parts.some((p) => p.toLowerCase() === m.toLowerCase()));
  const key = parts.filter((p) => !order.some((m) => m.toLowerCase() === p.toLowerCase())).pop() ?? "";
  return [...mods, key.length === 1 ? key.toUpperCase() : key].join("+");
}

export type Keymap = Map<string, Action>;

/** Builds chord → action lookup. Overrides replace all default chords of that action. */
export function buildKeymap(overrides: Record<string, string>, profile: KeyboardProfile = "explorer"): Keymap {
  const m: Keymap = new Map();
  const user = new Set<string>();
  for (const [action, chords] of Object.entries(defaultKeymap(profile)) as [Action, string[]][]) {
    const o = overrides[action];
    const list = o !== undefined ? o.split(",").map((s) => s.trim()).filter(Boolean) : chords;
    for (const c of list) {
      const k = normalizeChord(c);
      // A user-chosen chord always beats a default that happens to use the same keys.
      if (o === undefined && user.has(k)) continue;
      if (o !== undefined) user.add(k);
      m.set(k, action);
    }
  }
  return m;
}
