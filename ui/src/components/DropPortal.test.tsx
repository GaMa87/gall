import { isValidElement, type ReactElement } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import type { FileEntry, FileManagerAction } from "../api/types";
import type { UiState } from "../state/store";

const hooks = vi.hoisted(() => ({ cursor: 0, values: [] as unknown[], effects: [] as (() => void | (() => void))[] }));
const pickerState = vi.hoisted((): Pick<UiState, "pick" | "pickFilter" | "pickChoices" | "dropPortalRequest" | "localPickSelection" | "session" | "info"> => ({
  pick: null, pickFilter: 0, pickChoices: {}, dropPortalRequest: null, localPickSelection: [], session: null, info: null,
}));
const mocks = vi.hoisted(() => ({
  devices: vi.fn(), findSaved: vi.fn(), offer: vi.fn(), find: vi.fn(), manifest: vi.fn(), download: vi.fn(), downloadMany: vi.fn(), pause: vi.fn(), save: vi.fn(), open: vi.fn(),
  selection: vi.fn(), focused: vi.fn(), close: vi.fn(), showModal: vi.fn(), pickFinish: vi.fn(), pathResolve: vi.fn(),
  phoneAvailable: vi.fn(), phoneReceived: vi.fn(), fileManagerAction: vi.fn(), systemShare: vi.fn(), systemReceived: vi.fn(),
  airDropStatus: vi.fn(), airDropReceived: vi.fn(), openAirDrop: vi.fn(), reveal: vi.fn(),
}));

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useState: <T,>(initial: T) => {
    const index = hooks.cursor++;
    if (!(index in hooks.values)) hooks.values[index] = initial;
    return [hooks.values[index] as T, (next: T | ((current: T) => T)) => {
      hooks.values[index] = typeof next === "function" ? (next as (current: T) => T)(hooks.values[index] as T) : next;
    }];
  },
  useEffect: (effect: () => void | (() => void)) => { hooks.effects.push(effect); },
  useRef: () => ({ current: {
    open: true, showModal: mocks.showModal, close: mocks.close, scrollTo: () => {}, querySelector: () => null,
  } }),
  useId: () => "device-transfers",
}));
vi.mock("react-dom", () => ({ createPortal: (element: unknown) => element }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: mocks.save, open: mocks.open }));
vi.mock("../state/store", () => ({
  useStore: (select: (state: typeof pickerState) => unknown) => select(pickerState),
  getState: () => pickerState,
  setState: (patch: Partial<typeof pickerState>) => Object.assign(pickerState, patch),
}));
vi.mock("../state/controllers", () => ({
  controller: () => ({ focus: () => {}, focused: mocks.focused, selection: mocks.selection, explicitSelection: mocks.selection }),
}));
vi.mock("../state/dnd", () => ({ internalFileDrag: () => [], subscribeDragEnd: () => {} }));
vi.mock("../i18n", () => ({ tt: (text: string) => text }));
vi.mock("../state/launch", () => ({ revealReceivedPaths: mocks.reveal }));
vi.mock("../api/ipc", () => ({ events: { fileManagerAction: mocks.fileManagerAction }, api: {
  dropPortalCode: async () => "receiver",
  dropPortalDevices: mocks.devices,
  dropPortalFindSaved: mocks.findSaved,
  dropPortalPhoneAvailable: mocks.phoneAvailable,
  dropPortalPhoneReceived: mocks.phoneReceived,
  dropPortalSystemShare: mocks.systemShare,
  dropPortalSystemReceived: mocks.systemReceived,
  dropPortalAirDropStatus: mocks.airDropStatus,
  dropPortalAirDropReceived: mocks.airDropReceived,
  dropPortalOpenAirDrop: mocks.openAirDrop,
  dropPortalOffer: mocks.offer,
  dropPortalFind: mocks.find,
  dropPortalManifest: mocks.manifest,
  dropPortalDownload: mocks.download,
  dropPortalDownloadMany: mocks.downloadMany,
  dropPortalPause: mocks.pause,
  pickFinish: mocks.pickFinish,
  pathResolve: mocks.pathResolve,
} }));

import * as A from "../state/actions";
import { DropPortal } from "./DropPortal";
import { FileIcon } from "./Icon";
import { PhoneTransfers } from "./PhoneTransfers";
import { accept } from "./PickerBar";

type Control = {
  children?: unknown;
  connectionSettings?: unknown;
  entry?: FileEntry;
  name?: string;
  "aria-label"?: string;
  disabled?: boolean;
  type?: string;
  value?: string;
  onClick?: () => void;
  onChange?: (event: { target: { value?: string; checked?: boolean } }) => void;
};

function elements(node: unknown): ReactElement<Control>[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<Control>(node)) return [];
  return [node, ...elements(node.props.children), ...elements(node.props.connectionSettings)];
}

function controls() {
  hooks.cursor = 0;
  hooks.effects = [];
  return elements(DropPortal());
}

function button(label: string) {
  return controls().find(({ type, props }) => type === "button" && props.children === label && !props.disabled);
}

const settle = async () => {
  for (let turn = 0; turn < 8; turn++) await new Promise<void>((resolve) => setTimeout(resolve, 0));
};

async function chooseSources(selection: FileEntry[]) {
  const modalCount = mocks.showModal.mock.calls.length;
  const closeCount = mocks.close.mock.calls.length;
  button("Add items…")!.props.onClick!();
  expect(pickerState.pick).toMatchObject({
    mode: "open", title: "Choose files and folders to offer…", accept: "Add items", multiple: true,
  });
  expect(mocks.close).toHaveBeenCalledTimes(closeCount + 1);
  pickerState.localPickSelection = selection;
  await accept("");
  await settle();
  expect(pickerState.pick).toBeNull();
  expect(mocks.showModal).toHaveBeenCalledTimes(modalCount + 1);
  expect(mocks.pickFinish).not.toHaveBeenCalled();
  expect(mocks.open).not.toHaveBeenCalled();
}

const notes: FileEntry = {
  name: "notes.txt", path: "/data/notes.txt", kind: "file", isDir: false, isHidden: false, isSymlink: false,
  size: 40, modified: null, created: null, ext: "txt", readonly: false,
};
const markdown: FileEntry = { ...notes, path: "/data/guide.md", name: "guide.md", ext: "md" };
const photos: FileEntry = { ...notes, path: "/data/photos", name: "photos", kind: "dir", isDir: true, ext: "", size: 0 };

function navigateTo(path: string) {
  pickerState.session = {
    name: null, layout: "classic", activeBrowser: 0,
    browsers: [{
      tabs: [{ id: 1, path, alias: null, keepAlias: false, history: { back: [], forward: [] }, lastUsed: 0 }],
      active: 0, closed: [], collapsed: false,
    }],
  };
}

beforeEach(async () => {
  hooks.values = [];
  pickerState.pick = null;
  pickerState.pickFilter = 0;
  pickerState.pickChoices = {};
  pickerState.dropPortalRequest = null;
  pickerState.localPickSelection = [];
  pickerState.info = null;
  navigateTo("/start");
  vi.resetAllMocks();
  mocks.phoneAvailable.mockResolvedValue(null);
  mocks.devices.mockResolvedValue([]);
  mocks.findSaved.mockResolvedValue(null);
  mocks.pathResolve.mockImplementation(async (path: string) => ({ path, exists: true, isDir: true }));
  vi.stubGlobal("document", { body: {} });
  mocks.find.mockResolvedValue({
    address: "device:1234",
    manifest: {
      offerId: "123",
      entries: [
        { entry_id: 7, name: "notes.txt", folders: [], size: 40, is_directory: false },
        { entry_id: 8, name: "empty", folders: ["photos"], size: 0, is_directory: true },
        { entry_id: 9, name: "guide.md", folders: ["photos"], size: 24, is_directory: false },
      ],
    },
  });
  controls().find(({ props }) => props["aria-label"] === "Device transfers")!.props.onClick!();
  await settle();
  button("Receive files")!.props.onClick!();
  controls().find(({ props }) => props.name === "device-code")!.props.onChange!({ target: { value: "sender" } });
  button("Find nearby offer")!.props.onClick!();
  await settle();
});

it("finds a saved sender without submitting the manual pairing form", async () => {
  mocks.devices.mockResolvedValue([{ code: "saved", name: "Laptop" }]);
  mocks.findSaved.mockResolvedValue({
    sender: "saved",
    address: "device:6789",
    manifest: {
      offerId: "456",
      entries: [{ entry_id: 1, name: "received.txt", folders: [], size: 12, is_directory: false }],
    },
  });
  const button = controls().find(({ props }) => props["aria-label"] === "Device transfers");
  button?.props.onClick?.();
  await settle();
  controls().find(({ props }) => props.name === "device-code")!.props.onChange!({ target: { value: "" } });
  controls();
  const cleanup = hooks.effects.map((effect) => effect());
  await settle();

  expect(mocks.findSaved).toHaveBeenCalledOnce();
  expect(controls().some(({ props }) => props["aria-label"] === "Preview {name}")).toBe(true);
  expect(controls().find(({ props }) => props.name === "sender-address")?.props.value).toBe("device:6789");
  expect(mocks.download).not.toHaveBeenCalled();
  cleanup.forEach((dispose) => dispose?.());
  const dialog = controls().find(({ type }) => type === "dialog")!;
  (dialog.props as { onClose(event: { currentTarget: { open: boolean; returnValue: string } }): void })
    .onClose({ currentTarget: { open: false, returnValue: "" } });
  mocks.findSaved.mockResolvedValue(null);
  controls().find(({ props }) => props["aria-label"] === "Device transfers")!.props.onClick!();
  await settle();
  controls();
  const next = hooks.effects.map((effect) => effect());
  await settle();
  expect(mocks.findSaved).toHaveBeenLastCalledWith(undefined, ["456"]);
  next.forEach((dispose) => dispose?.());
});

it("limits automatic receive to a manually selected saved sender", async () => {
  mocks.devices.mockResolvedValue([{ code: "first", name: "First" }, { code: "second", name: "Second" }]);
  controls().find(({ props }) => props["aria-label"] === "Device transfers")!.props.onClick!();
  await settle();
  controls().find(({ type }) => type === "select")!.props.onChange!({ target: { value: "second" } });
  controls();
  const cleanup = hooks.effects.map((effect) => effect());
  await settle();

  expect(mocks.findSaved).toHaveBeenCalledWith("second", []);
  cleanup.forEach((dispose) => dispose?.());
});

it("hands Gall's staged selection to the phone transfer chooser", async () => {
  mocks.phoneAvailable.mockResolvedValue({ quickShare: true });
  controls().find(({ props }) => props["aria-label"] === "Device transfers")!.props.onClick!();
  await settle();
  button("Send files")!.props.onClick!();
  await chooseSources([markdown, photos]);
  expect(controls().find((node) => node.type === PhoneTransfers)?.props)
    .toMatchObject({ mode: "send", paths: [markdown.path, photos.path] });
  expect(mocks.offer).not.toHaveBeenCalled();
});

it("opens the phone receiver and browses its configured download folder", async () => {
  mocks.phoneAvailable.mockResolvedValue({ quickShare: true });
  mocks.phoneReceived.mockResolvedValue("/data/Phone downloads");
  controls().find(({ props }) => props["aria-label"] === "Device transfers")!.props.onClick!();
  await settle();
  controls().find(({ props }) => props.name === "device-code")!.props.onChange!({ target: { value: "" } });
  const navigate = vi.spyOn(A, "navigate").mockImplementation(() => {});
  const receiver = controls().find((node) => node.type === PhoneTransfers);
  expect(receiver?.props).toMatchObject({ mode: "receive" });
  (receiver?.props as { onOpenReceived(protocol: "quickshare"): void }).onOpenReceived("quickshare");
  await settle();
  expect(navigate).toHaveBeenCalledWith(0, "/data/Phone downloads");
  navigate.mockRestore();
});

it("closes the receive dialog when the desktop reveals a received file", async () => {
  mocks.phoneAvailable.mockResolvedValue({ quickShare: true });
  const unlisten = vi.fn();
  mocks.fileManagerAction.mockResolvedValue(unlisten);
  controls().find(({ props }) => props["aria-label"] === "Device transfers")!.props.onClick!();
  await settle();
  controls().find(({ props }) => props.name === "device-code")!.props.onChange!({ target: { value: "" } });
  controls();
  const cleanup = hooks.effects.map((effect) => effect());
  expect(mocks.fileManagerAction).toHaveBeenCalledOnce();
  const [reveal] = mocks.fileManagerAction.mock.lastCall as [(action: FileManagerAction) => void];

  reveal({ kind: "showItems", folders: ["/data"], selectPaths: [notes.path], startupId: "" });

  expect(mocks.close).toHaveBeenCalledOnce();
  cleanup.forEach((dispose) => dispose?.());
  await settle();
  expect(unlisten).toHaveBeenCalledOnce();
});

it.each([
  ["macos", "Send with AirDrop"],
  ["windows", "Share with Windows…"],
])("opens %s system sharing with the staged files", async (platform, label) => {
  pickerState.info = { platform } as UiState["info"];
  mocks.systemShare.mockResolvedValue(undefined);
  button("Send files")!.props.onClick!();
  await chooseSources([markdown, photos]);

  button(label)!.props.onClick!();
  await settle();

  expect(mocks.systemShare).toHaveBeenCalledWith([markdown.path, photos.path]);
  expect(mocks.offer).not.toHaveBeenCalled();
  expect(mocks.close).toHaveBeenCalledTimes(1); // The source picker closed the dialog once.
});

it("opens the system Downloads folder in Gall on macOS", async () => {
  pickerState.info = { platform: "macos" } as UiState["info"];
  mocks.systemReceived.mockResolvedValue("/Users/Gall/Downloads");
  controls().find(({ props }) => props.name === "device-code")!.props.onChange!({ target: { value: "" } });
  const navigate = vi.spyOn(A, "navigate").mockImplementation(() => {});

  button("Open received files")!.props.onClick!();
  await settle();

  expect(navigate).toHaveBeenCalledWith(0, "/Users/Gall/Downloads");
  navigate.mockRestore();
});

it("asks to let everyone AirDrop to this Mac and reveals what AirDrop received", async () => {
  pickerState.info = { platform: "macos" } as UiState["info"];
  mocks.airDropStatus.mockResolvedValue({ discoverable: "contacts", name: "Studio Mac" });
  mocks.airDropReceived.mockResolvedValue(["/Users/Gall/Downloads/photo.jpg"]);
  mocks.openAirDrop.mockResolvedValue(undefined);
  mocks.reveal.mockResolvedValue(undefined);
  mocks.phoneAvailable.mockResolvedValue({ quickShare: true });
  mocks.fileManagerAction.mockResolvedValue(() => {});
  controls().find(({ props }) => props["aria-label"] === "Device transfers")!.props.onClick!();
  await settle();
  controls().find(({ props }) => props.name === "device-code")!.props.onChange!({ target: { value: "" } });
  controls();
  const cleanup = hooks.effects.map((effect) => effect());
  await settle();

  expect(mocks.airDropReceived).toHaveBeenCalledWith(expect.any(Number));
  expect(controls().some(({ type, props }) => type === "p" && props.children === "On your phone, share and choose {name}.")).toBe(true);
  // Quick Share shows only what needs the user; its other options wait under More options.
  expect(controls().find((node) => node.type === PhoneTransfers)?.props).toMatchObject({ compact: true });
  expect(controls().some(({ type, props }) => type === "summary" && props.children === "More options")).toBe(true);
  expect(controls().some(({ type, props }) => type === "li" && props.children === "photo.jpg")).toBe(true);
  button("Open AirDrop")!.props.onClick!();
  await settle();
  expect(mocks.openAirDrop).toHaveBeenCalledOnce();

  button("Open received files")!.props.onClick!();
  await settle();
  expect(mocks.reveal).toHaveBeenCalledWith(["/Users/Gall/Downloads/photo.jpg"]);
  expect(mocks.systemReceived).not.toHaveBeenCalled();
  cleanup.forEach((dispose) => dispose?.());
});

it("hides the AirDrop prompt while AirDrop accepts everyone", async () => {
  pickerState.info = { platform: "macos" } as UiState["info"];
  mocks.airDropStatus.mockResolvedValue({ discoverable: "everyone", name: null });
  mocks.airDropReceived.mockResolvedValue([]);
  controls().find(({ props }) => props.name === "device-code")!.props.onChange!({ target: { value: "" } });
  controls();
  const cleanup = hooks.effects.map((effect) => effect());
  await settle();

  expect(mocks.airDropStatus).toHaveBeenCalled();
  expect(button("Open AirDrop")).toBeUndefined();
  cleanup.forEach((dispose) => dispose?.());
});

it("returns the selection and options to an external file picker caller", async () => {
  pickerState.pick = {
    mode: "open",
    result: "/portal/result.json",
    multiple: false,
    title: null,
    name: null,
    accept: null,
    filters: [{ name: "Text files", patterns: ["*.txt"] }],
    choices: [{ id: "encoding", label: "Encoding", options: [["utf8", "UTF-8"]], initial: "utf8" }],
  };
  pickerState.pickChoices = { encoding: "utf8" };
  mocks.selection.mockReturnValue([notes]);
  mocks.pickFinish.mockResolvedValue(undefined);

  await accept("");

  expect(mocks.pickFinish).toHaveBeenCalledWith([notes.path], 0, [["encoding", "utf8"]]);
});

it("keeps the picker open when nothing is selected even if the pane still has a focused file", async () => {
  button("Send files")!.props.onClick!();
  const modalCount = mocks.showModal.mock.calls.length;
  button("Add items…")!.props.onClick!();
  mocks.focused.mockReturnValue(notes);
  mocks.selection.mockReturnValue([notes]);
  const warn = vi.spyOn(A, "notify").mockReturnValue(0);

  try {
    await accept("");

    expect(warn).toHaveBeenCalledWith("Select files or folders", "warn");
    expect(pickerState.pick).not.toBeNull();
    expect(mocks.showModal).toHaveBeenCalledTimes(modalCount);
    expect(mocks.pickFinish).not.toHaveBeenCalled();
  } finally {
    warn.mockRestore();
  }
});

it("pauses the active file and resumes to the same target without reopening Save", async () => {
  let finish: (outcome: { completed: boolean; address: string }) => void = () => {};
  mocks.download.mockImplementationOnce((...args) => {
    args[5](8, true);
    return new Promise<{ completed: boolean; address: string }>((resolve) => { finish = resolve; });
  }).mockResolvedValueOnce({ completed: true, address: "manual:4321" });
  mocks.pause.mockImplementation(async () => finish({ completed: false, address: "device:5678" }));

  button("Save")!.props.onClick!();
  expect(pickerState.pick).toMatchObject({ mode: "save", title: "Choose save location", name: "notes.txt", accept: "Save" });
  expect(mocks.close).toHaveBeenCalledOnce();
  expect(mocks.download).not.toHaveBeenCalled();
  navigateTo("/destination");
  await accept("renamed.txt");
  await settle();
  expect(pickerState.pick).toBeNull();
  expect(mocks.download.mock.calls[0].slice(0, 5)).toEqual(["device:1234", "sender", "123", 7, "/destination/renamed.txt"]);
  button("Pause transfer")!.props.onClick!();
  await settle();
  expect(mocks.pause).toHaveBeenCalledWith(mocks.download.mock.calls[0][6]);
  expect(controls().find(({ props }) => props.name === "sender-address")?.props.value).toBe("device:5678");

  controls().find(({ props }) => props.name === "sender-address")!.props.onChange!({ target: { value: "manual:4321" } });
  expect(button("Resume transfer")).toBeUndefined();
  mocks.manifest.mockResolvedValueOnce((await mocks.find.mock.results[0].value).manifest);
  button("View offered files")!.props.onClick!();
  await settle();
  navigateTo("/other-folder");
  button("Resume transfer")!.props.onClick!();
  await settle();
  expect(pickerState.pick).toBeNull();
  expect(mocks.save).not.toHaveBeenCalled();
  expect(mocks.download.mock.calls[1].slice(0, 5)).toEqual(["manual:4321", "sender", "123", 7, "/destination/renamed.txt"]);
  expect(mocks.download.mock.calls[1][6]).not.toBe(mocks.download.mock.calls[0][6]);
  expect(button("Resume transfer")).toBeUndefined();
});

it("resumes the original batch selection without reopening the folder picker", async () => {
  mocks.downloadMany.mockResolvedValueOnce({ completed: false, address: "device:1234" })
    .mockResolvedValueOnce({ completed: true, address: "device:4321" });
  controls().find(({ props }) => props.type === "checkbox")!.props.onChange!({ target: { checked: true } });
  button("Save selection…")!.props.onClick!();
  expect(pickerState.pick).toMatchObject({ mode: "dir", title: "Choose save location", name: null, accept: "Save here" });
  expect(mocks.downloadMany).not.toHaveBeenCalled();
  navigateTo("/destination");
  await accept("");
  await settle();
  const sameOffer = await mocks.find.mock.results[0].value;
  mocks.find.mockResolvedValueOnce({ ...sameOffer, address: "device:4321" });
  button("Find nearby offer")!.props.onClick!();
  await settle();
  navigateTo("/other-folder");
  button("Resume transfer")!.props.onClick!();
  await settle();

  expect(pickerState.pick).toBeNull();
  expect(mocks.open).not.toHaveBeenCalled();
  expect(mocks.downloadMany.mock.calls[0].slice(0, 5)).toEqual(["device:1234", "sender", "123", [7], "/destination"]);
  expect(mocks.downloadMany.mock.calls[1].slice(0, 5)).toEqual(["device:4321", "sender", "123", [7], "/destination"]);
  expect(button("Resume transfer")).toBeUndefined();
});

it("saves every offered item including directories even when only one file is checked", async () => {
  mocks.downloadMany.mockResolvedValueOnce({ completed: true, address: "device:1234" });
  controls().find(({ props }) => props.type === "checkbox")!.props.onChange!({ target: { checked: true } });
  button("Save all…")!.props.onClick!();
  expect(pickerState.pick).toMatchObject({ mode: "dir", title: "Choose save location", name: null, accept: "Save here" });
  expect(mocks.downloadMany).not.toHaveBeenCalled();
  navigateTo("/whole-offer");
  await accept("");
  await settle();

  expect(mocks.downloadMany.mock.calls[0].slice(0, 5)).toEqual(["device:1234", "sender", "123", [7, 8, 9], "/whole-offer"]);
  expect(mocks.open).not.toHaveBeenCalled();
  expect(mocks.pickFinish).not.toHaveBeenCalled();
});

it("keeps the destination picker open when an archive folder has no filesystem directory", async () => {
  const directory = "/data/archive.zip/subfolder";
  const modalCount = mocks.showModal.mock.calls.length;
  button("Save all…")!.props.onClick!();
  const pick = pickerState.pick;
  navigateTo(directory);
  mocks.pathResolve.mockResolvedValueOnce({ path: directory, exists: false, isDir: false });
  const warn = vi.spyOn(A, "notify").mockReturnValue(0);

  try {
    await accept("");

    expect(mocks.pathResolve).toHaveBeenCalledWith(directory, undefined, true);
    expect(warn).toHaveBeenCalledWith("Choose a destination folder from the filesystem.", "warn");
    expect(pickerState.pick).toBe(pick);
    expect(mocks.showModal).toHaveBeenCalledTimes(modalCount);
    expect(mocks.downloadMany).not.toHaveBeenCalled();
  } finally {
    warn.mockRestore();
  }
});

it("keeps a mixed selection and its file and folder icons when switching between Send and Receive", async () => {
  button("Send files")!.props.onClick!();
  expect(button("Find nearby offer")).toBeUndefined();
  expect(controls().find(({ props }) => props.name === "device-code")).toBeUndefined();
  await chooseSources([markdown, photos]);
  await chooseSources([markdown]);

  button("Receive files")!.props.onClick!();
  expect(controls().find(({ props }) => props["aria-label"] === "Files to offer")).toBeUndefined();
  button("Send files")!.props.onClick!();
  const staged = controls().find(({ props }) => props["aria-label"] === "Files to offer");
  const rows = elements(staged?.props.children);
  expect(rows.filter(({ type }) => type === "li")).toHaveLength(2);
  const icons = rows.filter(({ type }) => type === FileIcon).map(({ props }) => props.entry);
  expect(icons).toEqual([
    expect.objectContaining({ name: markdown.name, path: markdown.path, ext: "md", isDir: false, isSymlink: false }),
    expect.objectContaining({ name: photos.name, path: photos.path, ext: "", isDir: true, isSymlink: false }),
  ]);
});

it("lets the sender stage files again when the offer expires", async () => {
  button("Send files")!.props.onClick!();
  await chooseSources([notes]);
  mocks.offer.mockResolvedValueOnce({ port: 49152, expiresInMs: 500 });
  button("Offer files")!.props.onClick!();
  await settle();
  expect(button("Cancel offer")).toBeDefined();

  let expire: () => void = () => {};
  const schedule = vi.fn((callback: () => void) => {
    expire = callback;
    return 1;
  });
  vi.stubGlobal("window", { setTimeout: schedule, clearTimeout: vi.fn() });
  try {
    for (const effect of hooks.effects) effect();
    expect(schedule).toHaveBeenCalledWith(expect.any(Function), 500);
    expire();
    expect(button("Cancel offer")).toBeUndefined();
    expect(button("Add items…")).toBeDefined();
  } finally {
    vi.unstubAllGlobals();
  }
});
