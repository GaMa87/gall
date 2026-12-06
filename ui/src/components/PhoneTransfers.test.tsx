import { isValidElement, type ReactElement } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import type { PhoneTransferEvent } from "../api/types";

const hooks = vi.hoisted(() => ({ cursor: 0, values: [] as unknown[], effects: [] as (() => void | (() => void))[] }));
const mocks = vi.hoisted(() => ({
  phoneStart: vi.fn(),
  phoneVisible: vi.fn(),
  phoneDevices: vi.fn(),
  phoneOffers: vi.fn(),
  phoneAnswer: vi.fn(),
  phoneSend: vi.fn(),
  phoneJob: vi.fn(),
  phoneEvent: vi.fn(),
  onOpenReceived: vi.fn(),
  onReceiveActivityChange: vi.fn(),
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
  useRef: <T,>(initial: T) => {
    const index = hooks.cursor++;
    if (!(index in hooks.values)) hooks.values[index] = { current: initial };
    return hooks.values[index] as { current: T };
  },
}));
vi.mock("../i18n", () => ({ tt: (text: string) => text }));
vi.mock("../api/ipc", () => ({
  events: { dropPortalPhone: mocks.phoneEvent },
  api: {
    dropPortalPhoneStart: mocks.phoneStart,
    dropPortalPhoneVisible: mocks.phoneVisible,
    dropPortalPhoneDevices: mocks.phoneDevices,
    dropPortalPhoneOffers: mocks.phoneOffers,
    dropPortalPhoneAnswer: mocks.phoneAnswer,
    dropPortalPhoneSend: mocks.phoneSend,
    dropPortalPhoneJob: mocks.phoneJob,
  },
}));

import { PhoneTransfers } from "./PhoneTransfers";

type NodeProps = { children?: unknown; onClick?: () => void };

function elements(node: unknown): ReactElement<NodeProps>[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<NodeProps>(node)) return [];
  return [node, ...elements(node.props.children)];
}

function render(overrides: Partial<Parameters<typeof PhoneTransfers>[0]> = {}) {
  hooks.cursor = 0;
  hooks.effects = [];
  return elements(PhoneTransfers({
    capabilities: { quickShare: true },
    enabled: true,
    showTransfers: true,
    mode: "send",
    paths: ["/tmp/photo.jpg"],
    disabled: false,
    connectionSettings: null,
    onOpenReceived: mocks.onOpenReceived,
    onReceiveActivityChange: mocks.onReceiveActivityChange,
    ...overrides,
  }));
}

const settle = async () => {
  for (let turn = 0; turn < 8; turn++) await new Promise<void>((resolve) => setTimeout(resolve, 0));
};

beforeEach(() => {
  hooks.values = [];
  vi.resetAllMocks();
  mocks.phoneStart.mockResolvedValue({ alias: "Gall-Desk", protocols: ["quickshare"] });
  mocks.phoneVisible.mockResolvedValue(undefined);
  mocks.phoneDevices.mockResolvedValue([]);
  mocks.phoneOffers.mockResolvedValue([]);
  mocks.phoneEvent.mockResolvedValue(() => {});
});

it("updates nearby devices immediately from push events without waiting for a poll timer", async () => {
  let push: ((event: PhoneTransferEvent) => void) | undefined;
  mocks.phoneEvent.mockImplementation(async (cb: (event: PhoneTransferEvent) => void) => {
    push = cb;
    return () => {};
  });

  render({ mode: "send", paths: ["/tmp/photo.jpg"] });
  const cleanups = hooks.effects.map((effect) => effect());
  await settle();

  expect(mocks.phoneStart).toHaveBeenCalledWith("quickshare", false);
  expect(push).toBeDefined();

  push!({
    kind: "devices",
    protocol: "quickshare",
    devices: [{ key: "quickshare:ep:DJOP", name: "Matej S24", protocol: "quickshare" }],
  });

  const nodes = render({ mode: "send", paths: ["/tmp/photo.jpg"] });
  expect(nodes.some(({ type, props }) => type === "span" && props.children === "Matej S24")).toBe(true);
  cleanups.forEach((dispose) => dispose?.());
});

it("turns off Quick Share visibility when leaving Receive mode", async () => {
  const unlisten = vi.fn();
  mocks.phoneEvent.mockResolvedValue(unlisten);

  render({ mode: "receive", paths: [] });
  const cleanups = hooks.effects.map((effect) => effect());
  await settle();

  expect(mocks.phoneStart).toHaveBeenCalledWith("quickshare", true);
  cleanups.forEach((dispose) => dispose?.());
  await settle();

  expect(mocks.phoneVisible).toHaveBeenCalledWith("quickshare", false);
  expect(unlisten).toHaveBeenCalledOnce();
});

it("pre-warms Quick Share in Send mode even before files are staged", async () => {
  render({ mode: "send", paths: [] });
  const cleanups = hooks.effects.map((effect) => effect());
  await settle();

  expect(mocks.phoneStart).toHaveBeenCalledWith("quickshare", false);
  expect(mocks.phoneDevices).toHaveBeenCalledWith("quickshare", true);
  cleanups.forEach((dispose) => dispose?.());
});

it("pauses periodic discovery refreshes while a send is running", async () => {
  vi.useFakeTimers();
  try {
    mocks.phoneDevices.mockResolvedValue([
      { key: "quickshare:ep:DJOP", name: "Galaxy S24", protocol: "quickshare" },
    ]);
    mocks.phoneSend.mockResolvedValue("quickshare:ep:DJOP");
    mocks.phoneJob.mockResolvedValue({ id: "quickshare:ep:DJOP", state: "running" });

    render({ mode: "send", paths: ["/tmp/photo.jpg"] });
    const cleanups = hooks.effects.map((effect) => effect());
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.phoneDevices).toHaveBeenLastCalledWith("quickshare", true);

    const nodes = render({ mode: "send", paths: ["/tmp/photo.jpg"] });
    const button = nodes.find(({ type, props }) => type === "button" && typeof props.onClick === "function");
    expect(button).toBeDefined();
    button!.props.onClick!();
    await vi.advanceTimersByTimeAsync(0);

    // Re-render so pauseScanRef reflects sending=true, then advance past DISCOVERY_RESCAN_MS.
    render({ mode: "send", paths: ["/tmp/photo.jpg"] });
    mocks.phoneDevices.mockClear();
    await vi.advanceTimersByTimeAsync(10_500);
    expect(mocks.phoneDevices).toHaveBeenCalledWith("quickshare", false);
    cleanups.forEach((dispose) => dispose?.());
  } finally {
    vi.useRealTimers();
  }
});
