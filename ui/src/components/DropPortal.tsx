import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { isTauri } from "@tauri-apps/api/core";
import { api, dropPortalMediaSrc, events } from "../api/ipc";
import type { AirDropStatus, DropPortalComparison, DropPortalDevice, DropPortalManifest, DropPortalPreview, PhoneTransferCapabilities, PhoneTransferProtocol } from "../api/types";
import { indexDiffRows } from "../core/diffRows";
import { formatSize } from "../core/format";
import { basename, isWindowsPath } from "../core/path";
import { tt } from "../i18n";
import { activeBrowser, navigate } from "../state/actions";
import { controller } from "../state/controllers";
import { internalFileDrag, subscribeDragEnd } from "../state/dnd";
import { canOfferPaths } from "../state/dropPortal";
import { revealReceivedPaths } from "../state/launch";
import { getState, setState, useStore, type LocalPick, type TransferSource } from "../state/store";
import { FileIcon, Icon } from "./Icon";
import { PhoneTransfers } from "./PhoneTransfers";
import { ShortcutKeys } from "./ShortcutKeys";

const EDITOR = "input:not([type=checkbox]), textarea, [contenteditable]:not([contenteditable=false])";
const TRANSFER_CONTROLS = "button, summary, input[type=checkbox], a[href]";
// AirDrop status and receipts are a preference read and a Downloads listing.
const AIRDROP_POLL_MS = 2000;

type TransferRequest = {
  sender: string;
  address: string;
  offerId: string;
  total: number;
} & (
  | { kind: "file"; entryId: number; target: string }
  | { kind: "batch"; entryIds: number[]; directory: string }
);

export function DropPortal() {
  const pick = useStore((state) => state.pick);
  const request = useStore((state) => state.dropPortalRequest);
  const platform = useStore((state) => state.info?.platform);
  const vim = useStore((state) => state.settings?.vimKeys ?? false);
  const systemShare = platform === "macos" || platform === "windows";
  const title = useId();
  const shortcuts = useId();
  const codeField = useId();
  const body = useRef<HTMLDivElement>(null);
  const previewEntry = useRef<number | undefined>(undefined);
  const dialog = useRef<HTMLDialogElement>(null);
  const addItems = useRef<HTMLButtonElement>(null);
  const shortcutList = useRef<HTMLElement>(null);
  const shortcutOpener = useRef<HTMLElement | null>(null);
  const lastG = useRef<number | null>(null);
  const phoneFolderRequest = useRef<symbol | undefined>(undefined);
  const [dialogShown, setDialogShown] = useState(false);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [mode, setMode] = useState<"send" | "receive">("receive");
  const [code, setCode] = useState("");
  const [peer, setPeer] = useState("");
  const [devices, setDevices] = useState<DropPortalDevice[]>([]);
  const [deviceName, setDeviceName] = useState("");
  const [phone, setPhone] = useState<PhoneTransferCapabilities | null>(null);
  const [phoneReceiveActive, setPhoneReceiveActive] = useState(false);
  const phoneAvailable = !!phone?.quickShare;
  const [airDrop, setAirDrop] = useState<AirDropStatus & { received: string[] }>();
  const [address, setAddress] = useState("");
  const [manualAddress, setManualAddress] = useState(false);
  const [pending, setPending] = useState<readonly TransferSource[]>([]);
  const [dropOver, setDropOver] = useState(false);
  const [outgoing, setOutgoing] = useState<{ port: number; expiresInMs: number; recipient: string }>();
  const port = outgoing?.port;
  const [selected, setSelected] = useState<number[]>([]);
  const [preview, setPreview] = useState<DropPortalPreview & { entryId: number; path: string }>();
  const [comparison, setComparison] = useState<{ local: string; result: DropPortalComparison }>();
  const [manifest, setManifest] = useState<DropPortalManifest>();
  const [automaticOffer, setAutomaticOffer] = useState<string>();
  const [dismissedOffers, setDismissedOffers] = useState<string[]>([]);
  const [transfer, setTransfer] = useState<{ id: string; total: number; received: number; pausable: boolean; pausing: boolean }>();
  const [paused, setPaused] = useState<TransferRequest>();
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState<{ message: string; detail?: string }>();
  const savedPeer = devices.find((device) => device.code === peer.trim());
  const outgoingRecipient = devices.find((device) => device.code === outgoing?.recipient);
  const findSavedAutomatically = dialogShown && mode === "receive" && !pick && !busy && !phoneReceiveActive
    && !manifest && !manualAddress && devices.length > 0 && (!peer.trim() || !!savedPeer);

  useEffect(() => subscribeDragEnd(() => setDropOver(false)), []);

  useEffect(() => {
    if (!findSavedAutomatically) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function discover() {
      let delay = 750;
      try {
        const offer = await api.dropPortalFindSaved(savedPeer?.code, dismissedOffers);
        if (!active || !dialog.current?.open) return;
        if (offer) {
          setPeer(offer.sender);
          setAddress(offer.address);
          setPaused((current) => current?.sender === offer.sender && current.offerId === offer.manifest.offerId
            ? { ...current, address: offer.address }
            : undefined);
          setAutomaticOffer(offer.manifest.offerId);
          setManifest(offer.manifest);
          setSelected([]);
          setError(undefined);
          setStatus("");
          return;
        }
      } catch {
        delay = 3000;
      }
      if (active) timer = setTimeout(() => void discover(), delay);
    }
    void discover();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [findSavedAutomatically, savedPeer?.code, devices, dismissedOffers]);

  useEffect(() => {
    if (!dialogShown || mode !== "receive" || !phoneAvailable || manifest || busy) return;
    let active = true;
    const subscription = events.fileManagerAction((action) => {
      if (active && action.kind === "showItems") dialog.current?.close();
    }).catch(() => undefined);
    return () => {
      active = false;
      void subscription.then((unlisten) => unlisten?.());
    };
  }, [dialogShown, mode, phoneAvailable, manifest, busy]);

  // macOS receives AirDrop itself, also from Android phones with Quick Share for AirDrop:
  // show whether it accepts everyone and list what it saves to Downloads while Receive is open.
  const watchAirDrop = dialogShown && platform === "macos" && mode === "receive" && !manifest;
  useEffect(() => {
    setAirDrop(undefined);
    if (!watchAirDrop) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    // A file can land just before the view opens while the user starts sending.
    const since = Date.now() - 5_000;

    async function poll() {
      try {
        const [status, received] = await Promise.all([api.dropPortalAirDropStatus(), api.dropPortalAirDropReceived(since)]);
        if (active) setAirDrop({ ...status, received });
      } catch {
        // Keep the last state: AirDrop itself still works without these hints.
      } finally {
        if (active) timer = setTimeout(() => void poll(), AIRDROP_POLL_MS);
      }
    }

    void poll();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [watchAirDrop]);

  useEffect(() => {
    body.current?.scrollTo(0, 0);
  }, [mode]);

  useEffect(() => {
    if (!showShortcuts) return;
    shortcutList.current?.focus();
    shortcutList.current?.scrollIntoView({ block: "nearest" });
  }, [showShortcuts]);

  useEffect(() => {
    if (dialog.current?.open && manifest) {
      body.current?.querySelector<HTMLElement>(".dt-offered-title")?.focus();
    }
  }, [manifest]);

  useEffect(() => {
    if (!dialog.current?.open || mode !== "receive") return;
    if (preview) {
      previewEntry.current = preview.entryId;
      body.current?.querySelector<HTMLButtonElement>(".dt-close-preview")?.focus();
    } else if (previewEntry.current !== undefined) {
      body.current?.querySelector<HTMLButtonElement>(`[data-preview-entry="${previewEntry.current}"]`)?.focus();
      previewEntry.current = undefined;
    }
  }, [mode, preview]);

  useEffect(() => {
    if (!outgoing) return;
    const timeout = window.setTimeout(() => {
      setOutgoing((current) => current === outgoing ? undefined : current);
    }, outgoing.expiresInMs);
    return () => window.clearTimeout(timeout);
  }, [outgoing]);

  const mediaToken = preview?.kind === "media" ? preview.token : undefined;
  useEffect(() => {
    if (mediaToken) return () => { void api.dropPortalClosePreview(mediaToken).catch(() => {}); };
  }, [mediaToken]);

  useEffect(() => {
    if (!request || pick || busy || getState().dropPortalRequest !== request) return;
    setState({ dropPortalRequest: null });
    openDraft(request);
    // openDraft reads the current render's mode, while these values gate request delivery.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- openDraft reads the current mode; the request, pick and busy state gate delivery
  }, [request, pick, busy]);

  if (!isTauri() || (pick && "result" in pick)) return null;

  async function run(work: () => Promise<void>, failureMessage?: string) {
    setBusy(true);
    setError(undefined);
    setStatus("");
    try {
      await work();
    } catch (failure) {
      const detail = String(failure);
      setError(failureMessage ? { message: failureMessage, detail } : { message: detail });
    } finally {
      setTransfer(undefined);
      setBusy(false);
    }
  }

  function openDialog() {
    dialog.current?.showModal();
    dialog.current?.querySelector<HTMLElement>(".dt-heading h2")?.focus();
    setDialogShown(true);
  }

  function show() {
    openDialog();
    if (!busy) void run(async () => {
      const detectPhone = api.dropPortalPhoneAvailable().then(setPhone);
      const loadGall = async () => {
        if (!code) setCode(await api.dropPortalCode());
        setDevices(await api.dropPortalDevices());
      };
      await Promise.all([detectPhone, loadGall()]);
    });
  }

  function changeMode(next: "send" | "receive") {
    if (mode === next) return;
    if (next === "receive" && !manifest) {
      setManualAddress(false);
      if (savedPeer) setPeer("");
    }
    setMode(next);
    previewEntry.current = undefined;
    setPreview(undefined);
    setComparison(undefined);
    setError(undefined);
    setStatus("");
  }

  function toggleShortcuts(opener?: HTMLElement) {
    if (showShortcuts) {
      const previous = shortcutOpener.current;
      (previous?.isConnected ? previous : dialog.current?.querySelector<HTMLElement>(".dt-heading h2"))?.focus();
      shortcutOpener.current = null;
    } else {
      shortcutOpener.current = opener ?? null;
    }
    setShowShortcuts(!showShortcuts);
  }

  function dismissInnerLayer() {
    if (showShortcuts) toggleShortcuts();
    else if (preview && !busy) setPreview(undefined);
    else return false;
    return true;
  }

  function onDialogKey(event: KeyboardEvent<HTMLDialogElement>) {
    event.stopPropagation();
    const { key, currentTarget: panel, target } = event;
    if (event.defaultPrevented || event.nativeEvent.isComposing
      || event.ctrlKey || event.metaKey || event.altKey || !(target instanceof HTMLElement)) return;

    // Keep popup selection and media controls under the browser's keyboard handling.
    if (target.closest("select, audio, video")) return;
    const editing = target.closest(EDITOR);
    if (key !== "g" || editing) lastG.current = null;
    if (key === "Escape" || (vim && !editing && key === "q")) {
      event.preventDefault();
      if (event.repeat) return;
      if (vim && editing) panel.querySelector<HTMLElement>(".dt-heading h2")?.focus();
      else if (!dismissInnerLayer()) panel.close();
      return;
    }

    if (editing || target.closest("pre")) return;
    if (key === "?") {
      event.preventDefault();
      if (!event.repeat) toggleShortcuts(target);
      return;
    }

    const inModeSwitch = !!target.closest(".dt-switch");
    const send = (inModeSwitch && key === "ArrowLeft") || (vim && key === "h");
    const receive = (inModeSwitch && key === "ArrowRight") || (vim && key === "l");
    if (send || receive) {
      event.preventDefault();
      const tab = panel.querySelector<HTMLButtonElement>(`.dt-switch button[data-mode=${send ? "send" : "receive"}]:enabled`);
      tab?.focus();
      tab?.click();
      return;
    }

    if (vim && key === "a" && addItems.current && !addItems.current.disabled) {
      event.preventDefault();
      if (!event.repeat) addItems.current.click();
      return;
    }

    const previous = key === "ArrowUp" || (vim && key === "k");
    const next = key === "ArrowDown" || (vim && key === "j");
    const last = vim && key === "G";
    let first = false;
    if (vim && key === "g") {
      event.preventDefault();
      if (event.repeat) return;
      const now = performance.now();
      first = lastG.current !== null && now - lastG.current < 600;
      lastG.current = first ? null : now;
    }
    if (!previous && !next && !first && !last) return;

    event.preventDefault();
    const controls = [...panel.querySelectorAll<HTMLElement>(TRANSFER_CONTROLS)].filter((element) =>
      element.tabIndex >= 0
      && !element.matches(":disabled, details:not([open]) > :not(summary), details:not([open]) > :not(summary) *")
      && element.getClientRects().length > 0);
    const index = controls.indexOf(target);
    const destination = first ? 0 : last || (previous && index < 0) ? controls.length - 1 : index + (previous ? -1 : 1);
    controls[destination]?.focus();
  }

  const previewFile = preview && manifest?.entries.find((file) => file.entry_id === preview.entryId);
  const showPhone = mode === "send" ? port === undefined : !manifest;
  const phoneFocused = phoneAvailable && (mode === "send" ? port === undefined : !preview);
  const systemFocused = systemShare && (mode === "send" ? port === undefined : !manifest);
  const showGallSetup = !phoneFocused && !systemFocused;
  // macOS: AirDrop is the main path, so Quick Share shows only devices, offers and transfers,
  // and every other option waits under More options.
  const macCompact = platform === "macos" && systemFocused;
  const hasSavedDevices = devices.length > 0;

  function openPhoneReceived(protocol: PhoneTransferProtocol, paths?: string[]) {
    void run(async () => {
      const request = Symbol();
      phoneFolderRequest.current = request;
      if (paths?.length) {
        dialog.current?.close();
        await revealReceivedPaths(paths);
        return;
      }
      const folder = await api.dropPortalPhoneReceived(protocol);
      if (!dialog.current?.open || phoneFolderRequest.current !== request) return;
      dialog.current?.close();
      navigate(activeBrowser(), folder);
    }, tt("Couldn’t open received files."));
  }

  function choosePeer(code: string) {
    setAutomaticOffer(undefined);
    setPaused(undefined);
    setPeer(code);
    setDeviceName("");
    setManifest(undefined);
    setPreview(undefined);
    setComparison(undefined);
    setSelected([]);
  }

  async function rememberPeer() {
    setDevices(await api.dropPortalRemember(deviceName, peer));
    setDeviceName("");
  }

  async function forgetPeer() {
    if (!savedPeer) return;
    const result = await api.dropPortalForget(savedPeer.code);
    setDevices(result.devices);
    if (result.cancelledOffer) setOutgoing(undefined);
    choosePeer("");
  }

  function openDraft(sources: readonly TransferSource[]) {
    changeMode("send");
    setPending((current) => [...new Map([...current, ...sources].map((source) => [source.path, source])).values()]);
    show();
  }

  function chooseInGall(pick: LocalPick) {
    dialog.current?.close("pick");
    setState({ pick, localPickSelection: [] });
    controller(activeBrowser())?.focus();
  }

  function chooseSources() {
    chooseInGall({
      mode: "open",
      multiple: true,
      title: tt("Choose files and folders to offer…"),
      name: null,
      accept: tt("Add items"),
      filters: [],
      choices: [],
      validate: (entries) => canOfferPaths(entries.map((entry) => entry.path)) ? null : tt("Choose files or folders from the filesystem."),
      complete: (entries) => {
        if (entries) openDraft(entries);
        else show();
      },
    });
  }

  async function findNearbyOffer() {
    setAutomaticOffer(undefined);
    setSelected([]);
    setManifest(undefined);
    setPreview(undefined);
    setComparison(undefined);
    const nearby = await api.dropPortalFind(peer);
    setManualAddress(false);
    setPaused((current) => current?.offerId === nearby.manifest.offerId
      ? { ...current, address: nearby.address }
      : undefined);
    setAddress(nearby.address);
    setManifest(nearby.manifest);
  }

  async function fetchOffer() {
    setAutomaticOffer(undefined);
    setSelected([]);
    setManifest(undefined);
    setPreview(undefined);
    setComparison(undefined);
    const verifiedAddress = address.trim();
    const offer = await api.dropPortalManifest(verifiedAddress, peer);
    setPaused((current) => current?.offerId === offer.offerId
      ? { ...current, address: verifiedAddress }
      : undefined);
    setManifest(offer);
  }

  function rememberAddress(verifiedAddress: string, offerId: string) {
    setAddress(verifiedAddress);
    setPaused((current) => current?.offerId === offerId ? { ...current, address: verifiedAddress } : current);
  }

  async function showPreview(offer: DropPortalManifest, entryId: number, path: string) {
    setPreview(undefined);
    setComparison(undefined);
    const { address: verifiedAddress, value: result } = await api.dropPortalPreview(address.trim(), peer, offer.offerId, entryId);
    rememberAddress(verifiedAddress, offer.offerId);
    if (!dialog.current?.open) {
      if (result.kind === "media") await api.dropPortalClosePreview(result.token);
      return;
    }
    setPreview({ entryId, path, ...result });
  }

  async function compareWithLocal(offer: DropPortalManifest, entryId: number) {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const local = await open({ multiple: false });
    if (!local) return;
    setComparison(undefined);
    const { address: verifiedAddress, value: result } = await api.dropPortalCompare(address.trim(), peer, offer.offerId, entryId, local);
    rememberAddress(verifiedAddress, offer.offerId);
    if (dialog.current?.open) setComparison({ local: basename(local), result });
  }

  function chooseDestination(mode: "dir" | "save", name: string | null, request: (path: string) => TransferRequest) {
    chooseInGall({
      mode,
      name,
      title: tt("Choose save location"),
      accept: mode === "save" ? tt("Save") : tt("Save here"),
      multiple: false,
      filters: [],
      choices: [],
      validate: async (directory) => {
        if (directory.startsWith("/") || isWindowsPath(directory)) {
          const resolved = await api.pathResolve(directory, undefined, true).catch(() => null);
          if (resolved?.isDir) return null;
        }
        return tt("Choose a destination folder from the filesystem.");
      },
      complete: (path) => {
        openDialog();
        if (path !== null) void run(() => runTransfer(request(path)));
      },
    });
  }

  function download(offer: DropPortalManifest, file: DropPortalManifest["entries"][number]) {
    // Remote names are display data. Suggest a name only for a plain local filename.
    // oxlint-disable-next-line no-control-regex -- a suggested name must not hold control characters
    const suggested = /^[^<>:"/\\|?*\x00-\x1f]+$/u.test(file.name)
      && !/[. ]$/u.test(file.name) ? file.name : "";
    chooseDestination("save", suggested, (target) => ({
      kind: "file", sender: peer.trim(), address: address.trim(), offerId: offer.offerId,
      total: file.size, entryId: file.entry_id, target,
    }));
  }

  function downloadBatch(offer: DropPortalManifest, entryIds: number[]) {
    const ids = new Set(entryIds);
    const total = offer.entries.reduce((sum, file) => ids.has(file.entry_id) ? sum + file.size : sum, 0);
    chooseDestination("dir", null, (directory) => ({
      kind: "batch", sender: peer.trim(), address: address.trim(), offerId: offer.offerId,
      total, entryIds, directory,
    }));
  }

  async function runTransfer(request: TransferRequest) {
    setPaused((current) => current === request ? current : undefined);
    const id = crypto.randomUUID();
    setTransfer({ id, total: request.total, received: 0, pausable: false, pausing: false });
    const onProgress = (received: number, pausable: boolean) => {
      setTransfer((current) => current?.id === id ? { ...current, received, pausable } : current);
    };
    const { address, sender, offerId } = request;
    const outcome = request.kind === "file"
      ? await api.dropPortalDownload(address, sender, offerId, request.entryId, request.target, onProgress, id)
      : await api.dropPortalDownloadMany(address, sender, offerId, request.entryIds, request.directory, onProgress, id);
    setAddress(outcome.address);
    setPaused(outcome.completed ? undefined : { ...request, address: outcome.address });
    if (outcome.completed) {
      if (request.kind === "batch") setSelected([]);
      setStatus(request.kind === "file" ? tt("File received.") : tt("Selection saved."));
    }
  }

  async function pauseTransfer(id: string) {
    setTransfer((current) => current?.id === id ? { ...current, pausing: true } : current);
    try {
      await api.dropPortalPause(id);
    } catch (failure) {
      setError({ message: String(failure) });
      setTransfer((current) => current?.id === id ? { ...current, pausing: false } : current);
    }
  }

  const peerControls = (
    <div className="dt-peer">
      {devices.length > 0 && (
        <label>
          {tt("Saved devices")}
          <select value={savedPeer?.code ?? ""} disabled={busy} onChange={(event) => choosePeer(event.target.value)}>
            <option value="">{tt("Enter a device code")}</option>
            {devices.map((device) => <option key={device.code} value={device.code}>{device.name}</option>)}
          </select>
        </label>
      )}
      {!savedPeer && (
        <label>
          {tt("Other device code")}
          <input name="device-code" value={peer} disabled={busy} spellCheck={false} autoComplete="off" dir="ltr"
            onChange={(event) => {
              const next = event.target.value;
              if (devices.some((device) => device.code === next.trim())) {
                body.current?.querySelector<HTMLSelectElement>(".dt-peer select")?.focus();
              }
              choosePeer(next);
            }} />
        </label>
      )}
      {peer.trim() && (
        <details className="dt-details" key={savedPeer ? "saved" : "new"}>
          <summary>{savedPeer ? tt("Manage saved device") : tt("Remember device")}</summary>
          {savedPeer ? (
            <button type="button" disabled={busy} onClick={() => void run(forgetPeer)}>{tt("Forget device")}</button>
          ) : (
            <div className="dt-remember">
              <label>
                {tt("Device name")}
                <input name="device-name" value={deviceName} maxLength={80} disabled={busy}
                  onChange={(event) => setDeviceName(event.target.value)} />
              </label>
              <button type="button" disabled={busy || !deviceName.trim()}
                onClick={() => void run(rememberPeer)}>{tt("Remember device")}</button>
            </div>
          )}
        </details>
      )}
    </div>
  );

  const receiveSetup = (
    <>
      {peerControls}
      <button className="dt-primary dt-next" type="button" disabled={busy || !code || !peer.trim()}
        onClick={() => void run(findNearbyOffer,
          tt("Couldn’t find the offer. Check the sender’s code or try Manual connection."))}>{tt("Find nearby offer")}</button>
      <details className="dt-details">
        <summary>{tt("Manual connection")}</summary>
        <label>
          {tt("Sender address and port")}
          <input name="sender-address" value={address} disabled={busy} spellCheck={false} autoComplete="off" dir="ltr"
            placeholder="192.168.1.10:49152"
            onChange={(event) => {
              setManualAddress(!!event.target.value.trim());
              setAddress(event.target.value);
              setAutomaticOffer(undefined);
              setSelected([]);
              setManifest(undefined);
              setPreview(undefined);
              setComparison(undefined);
            }} />
        </label>
        <button type="button" disabled={busy || !code || !peer.trim() || !address.trim()}
          onClick={() => void run(fetchOffer,
            tt("Couldn’t connect. Check the sender’s address and whether the offer is still open."))}>{tt("View offered files")}</button>
      </details>
    </>
  );

  function offerTo(recipient: string) {
    void run(async () => {
      const offer = await api.dropPortalOffer(recipient, pending.map((source) => source.path));
      setPeer(recipient);
      setOutgoing({ ...offer, recipient });
      setPending([]);
    });
  }

  const offerButton = (
    <button className="dt-primary dt-next" type="button" disabled={busy || !code || !peer.trim()}
      onClick={() => offerTo(peer.trim())}>{tt("Offer files")}</button>
  );
  const codeControls = (
    <div className="dt-code">
      <div>
        <label htmlFor={codeField}>{tt("Your device code")}</label>
        <input id={codeField} readOnly value={code} spellCheck={false} dir="ltr"
          onFocus={(event) => event.currentTarget.select()} />
      </div>
      <button type="button" disabled={busy || !code} onClick={() => void run(async () => {
        await api.clipSetText(code);
        setStatus(tt("Device code copied."));
      })}><Icon name="copy" size={15} />{tt("Copy code")}</button>
    </div>
  );

  const phoneTransfers = phone && (
    <PhoneTransfers capabilities={phone} enabled={dialogShown && phoneFocused} showTransfers={showPhone}
      mode={mode} paths={pending.map((source) => source.path)} compact={macCompact}
      disabled={busy} onOpenReceived={openPhoneReceived} onReceiveActivityChange={setPhoneReceiveActive}
      connectionSettings={
        <div className="dt-flow">
          {codeControls}
          {mode === "receive" ? receiveSetup : pending.length > 0 && <>{peerControls}{offerButton}</>}
        </div>
      } />
  );

  return (
    <>
      <button className={`icon-btn device-transfer-launcher${dropOver ? " active" : ""}`} type="button"
        aria-label={tt("Device transfers")} title={tt("Device transfers")} disabled={!!pick}
        onClick={() => {
          if (!pending.length && !outgoing) changeMode("receive");
          show();
        }}
        onDragOver={(event) => {
          if (!pick && !busy && port === undefined && internalFileDrag().length) {
            event.preventDefault();
            event.dataTransfer.dropEffect = "copy";
            setDropOver(true);
          }
        }}
        onDragLeave={() => setDropOver(false)}
        onDrop={(event) => {
          setDropOver(false);
          const entries = internalFileDrag();
          if (pick || busy || port !== undefined || !canOfferPaths(entries.map((entry) => entry.path))) return;
          event.preventDefault();
          event.stopPropagation();
          openDraft(entries);
        }}>
        <Icon name="swap" />
      </button>
      {createPortal(
        <dialog ref={dialog} className="device-transfers" aria-labelledby={title}
          onClose={(event) => {
            setDialogShown(event.currentTarget.open);
            setShowShortcuts(false);
            shortcutOpener.current = null;
            lastG.current = null;
            phoneFolderRequest.current = undefined;
            if (event.currentTarget.returnValue === "pick") {
              event.currentTarget.returnValue = "";
              return;
            }
            if (automaticOffer && manifest?.offerId === automaticOffer && !paused && !busy) {
              setDismissedOffers((current) => [...current.slice(-31), automaticOffer]);
              setAutomaticOffer(undefined);
              setManifest(undefined);
              setSelected([]);
              setPeer("");
              setAddress("");
            }
            previewEntry.current = undefined;
            setPreview(undefined);
            setComparison(undefined);
          }}
          onKeyDown={onDialogKey}
          onCancel={(event) => {
            if (dismissInnerLayer()) event.preventDefault();
          }}>
          <header className="dt-heading">
            <h2 id={title} tabIndex={-1}>{tt("Device transfers")}</h2>
            <button type="button" className="icon-btn" aria-label={tt("Keyboard shortcuts")} title={tt("Keyboard shortcuts")}
              aria-expanded={showShortcuts} aria-controls={shortcuts}
              onClick={(event) => toggleShortcuts(event.currentTarget)}>?</button>
            <button type="button" className="icon-btn" aria-label={tt("Close")} title={tt("Close (Esc)")}
              onClick={() => dialog.current?.close()}><Icon name="close" size={14} /></button>
          </header>
          <div className="dt-switch" role="group" aria-label={tt("Device transfers")}>
            <button type="button" data-mode="send" aria-pressed={mode === "send"} disabled={busy} onClick={() => changeMode("send")}>
              {tt("Send files")}
            </button>
            <button type="button" data-mode="receive" aria-pressed={mode === "receive"} disabled={busy} onClick={() => changeMode("receive")}>
              {tt("Receive files")}
            </button>
          </div>
          <div className="dt-body dt-flow dt-transfer-body" ref={body}>
            <section ref={shortcutList} id={shortcuts} className="dt-shortcuts" aria-label={tt("Keyboard shortcuts")}
              tabIndex={-1} hidden={!showShortcuts}>
              <span>{tt("Move between controls")}</span>
              <ShortcutKeys alternatives={vim ? [["j"], ["k"], ["Tab"]] : [["ArrowUp"], ["ArrowDown"], ["Tab"]]} />
              <span>{tt("Activate focused control")}</span>
              <ShortcutKeys alternatives={[["Enter"]]} />
              <span>{tt("Toggle checkbox")}</span><ShortcutKeys alternatives={[["Space"]]} />
              <span>{tt("Switch Send / Receive")}</span>
              <ShortcutKeys alternatives={vim ? [["h"], ["l"]] : [["ArrowLeft"], ["ArrowRight"]]} />
              {vim && <>
                <span>{tt("First or last control")}</span><ShortcutKeys alternatives={[["g", "g"], ["Shift+g"]]} />
                <span>{tt("Add items…")}</span><ShortcutKeys alternatives={[["a"]]} />
              </>}
              <span>{tt("Close")}</span><ShortcutKeys alternatives={vim ? [["Escape"], ["q"]] : [["Escape"]]} />
            </section>
            {mode === "send" && port === undefined && (
              <section className="dt-flow" aria-label={tt("Send files")}>
                {pending.length > 0 ? (
                  <ul className="dt-list dt-staged-list" aria-label={tt("Files to offer")}>
                    {pending.map((source) => <li key={source.path} className="dt-row">
                      <FileIcon entry={source} />
                      <span className="dt-file-name" title={source.path}>{source.name}</span>
                      <button type="button" className="dt-icon-button" disabled={busy}
                        aria-label={tt("Remove {name}", { name: source.name })}
                        onClick={() => setPending((current) => current.filter((entry) => entry.path !== source.path))}>
                        <Icon name="close" size={15} />
                      </button>
                    </li>)}
                  </ul>
                ) : (
                  <div className="dt-empty">
                    <span className="dt-mark"><Icon name="up" size={26} /></span>
                    <h3>{tt("Send to a nearby device")}</h3>
                    <p>{tt("Drag files onto the Device transfers button, or choose them here.")}</p>
                  </div>
                )}
                <div className={`dt-actions${pending.length ? "" : " dt-centered"}`}>
                  <button ref={addItems} type="button" className={pending.length ? undefined : "dt-primary"} disabled={busy}
                    onClick={chooseSources}>{tt("Add items…")}</button>
                </div>
              </section>
            )}
            {mode === "send" && port === undefined && pending.length > 0 && devices.length > 0 && (
              <section className="dt-phone" aria-label={tt("Saved devices")}>
                <h3>{tt("Saved devices")}</h3>
                <ul className="dt-phone-devices dt-saved-devices">
                  {devices.map((device) => (
                    <li key={device.code}>
                      <button type="button" disabled={busy || !code} onClick={() => offerTo(device.code)}>
                        <span className="dt-file-name">{device.name}</span>
                        <Icon name="forward" size={16} />
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            )}
            {mode === "send" ? (
              port === undefined ? (
                pending.length > 0 && showGallSetup && (hasSavedDevices ? (
                  <details className="dt-details dt-connection-settings">
                    <summary>{tt("Connection settings")}</summary>
                    <div className="dt-flow">{peerControls}{offerButton}</div>
                  </details>
                ) : peerControls)
              ) : (
                <div className="dt-empty dt-active-offer">
                  <span className="dt-mark"><Icon name="check" size={26} /></span>
                  <h3>{tt("Files offered")}</h3>
                  <p>{outgoingRecipient
                    ? tt("Open Receive on {name}. The offer expires after ten minutes.", { name: outgoingRecipient.name })
                    : tt("On the other device, choose Find nearby offer. The offer expires after ten minutes.")}</p>
                  {pending.length > 0 && <p>{tt("Your selection is ready for the next offer.")}</p>}
                  <button type="button" disabled={busy} onClick={() => void run(async () => {
                    await api.dropPortalCancel();
                    setOutgoing(undefined);
                  })}>{tt("Cancel offer")}</button>
                  <details className="dt-details">
                    <summary>{tt("Manual connection")}</summary>
                    <p>{tt("Share your local IP address and port {port} with the other device.", { port })}</p>
                  </details>
                </div>
              )
            ) : (
              <section className="dt-flow" aria-label={tt("Receive files")}>
                {!manifest && showGallSetup && (
                  <div className="dt-empty">
                    <span className="dt-mark"><Icon name="download" size={26} /></span>
                    <h3>{tt("Receive from a nearby device")}</h3>
                    <p>{findSavedAutomatically
                      ? tt("Waiting for a saved device…")
                      : tt("Exchange device codes, then find the sender’s offer.")}</p>
                  </div>
                )}
                {manifest && !preview && (
                  <>
                    <h3 className="dt-offered-title" tabIndex={-1}>{savedPeer
                      ? tt("Files from {name}", { name: savedPeer.name })
                      : tt("Offered files")}</h3>
                    <ul className="dt-list" aria-label={tt("Offered files")}>
                      {manifest.entries.map((file) => {
                        const relativePath = [...file.folders, file.name].join("/");
                        return <li key={file.entry_id} className="dt-row dt-offered-row" data-selected={selected.includes(file.entry_id)}>
                          <input type="checkbox" checked={selected.includes(file.entry_id)} disabled={busy}
                            aria-label={tt("Select {name}", { name: relativePath })}
                            onChange={(event) => {
                              const checked = event.target.checked;
                              setSelected((previous) => checked
                                ? [...previous, file.entry_id]
                                : previous.filter((id) => id !== file.entry_id));
                            }} />
                          <Icon name={file.is_directory ? "folder" : "file"} size={18} />
                          <span className="dt-file">
                            <span className="dt-file-name" title={relativePath}>{relativePath}</span>
                            <small>{file.is_directory ? tt("Folder") : formatSize(file.size)}</small>
                          </span>
                          {!file.is_directory && (
                            <span className="dt-actions dt-row-actions">
                              <button type="button" disabled={busy} data-preview-entry={file.entry_id} aria-label={tt("Preview {name}", { name: relativePath })}
                                onClick={() => void run(() => showPreview(manifest, file.entry_id, relativePath))}>{tt("Preview")}</button>
                              <button type="button" disabled={busy} aria-label={tt("Save {name}", { name: relativePath })}
                                onClick={() => download(manifest, file)}>{tt("Save")}</button>
                            </span>
                          )}
                        </li>;
                      })}
                    </ul>
                  </>
                )}
                {preview && (
                  <figure className="device-transfer-preview">
                    <figcaption>
                      <span>{preview.path}</span>
                      <span className="dt-actions dt-preview-actions">
                        <button type="button" className="dt-close-preview" disabled={busy}
                          onClick={() => setPreview(undefined)}>{tt("Close preview")}</button>
                        {manifest && previewFile && (
                          <button type="button" className="dt-primary" disabled={busy}
                            onClick={() => download(manifest, previewFile)}>{tt("Save")}</button>
                        )}
                      </span>
                    </figcaption>
                    {manifest && preview.kind === "text" && preview.text !== null && (
                      <button type="button" disabled={busy}
                        onClick={() => void run(() => compareWithLocal(manifest, preview.entryId))}>
                        {tt("Compare with local file…")}
                      </button>
                    )}
                    {comparison ? (
                      <NearbyComparison local={comparison.local} result={comparison.result} />
                    ) : preview.kind === "image" ? (
                      <img className="device-transfer-thumbnail" src={`data:image/png;base64,${preview.png}`} alt={preview.path} />
                    ) : preview.kind === "media" ? (
                      preview.mime.startsWith("audio/") ?
                        <audio key={preview.token} controls preload="metadata" src={dropPortalMediaSrc(preview.token)}
                          onError={() => setError({ message: tt("Media preview could not be played.") })} /> :
                        <video key={preview.token} controls playsInline preload="metadata" src={dropPortalMediaSrc(preview.token)}
                          onError={() => setError({ message: tt("Media preview could not be played.") })} />
                    ) : preview.text === null ? <p>{tt("No text preview available")}</p> : (
                      <>
                        {preview.text ? <pre tabIndex={0}>{preview.text}</pre> : <p>{tt("Empty file")}</p>}
                        {preview.truncated && <p>{tt("Preview is limited to the first 64 KiB.")}</p>}
                      </>
                    )}
                  </figure>
                )}
                {!preview && showGallSetup && (
                  <details className="dt-details" open={!manifest && !hasSavedDevices}>
                    <summary hidden={!manifest && !hasSavedDevices}>{tt("Connection settings")}</summary>
                    <div className="dt-flow">{receiveSetup}</div>
                  </details>
                )}
              </section>
            )}
            {systemFocused && (mode === "receive" || pending.length > 0) && (
              <>
                <section className="dt-phone">
                  {mode === "send" ? (
                    <button className="dt-primary" type="button" disabled={busy}
                      onClick={() => void run(
                        () => api.dropPortalSystemShare(pending.map((source) => source.path)),
                        tt("Couldn’t open system sharing."),
                      )}>{platform === "macos" ? tt("Send with AirDrop") : tt("Share with Windows…")}</button>
                  ) : platform === "macos" ? (
                    <>
                      {/* Phones list the Mac by its computer name, over AirDrop and Quick Share alike. */}
                      <p>{airDrop?.name
                        ? tt("On your phone, share and choose {name}.", { name: airDrop.name })
                        : tt("On your phone, share and choose this Mac.")}</p>
                      {airDrop && airDrop.discoverable !== "everyone" && <div className="dt-phone-hotspot">
                        <p className="dt-phone-hint">{tt("Phones find this Mac only while AirDrop allows Everyone.")}</p>
                        <button type="button" disabled={busy}
                          onClick={() => void run(() => api.dropPortalOpenAirDrop(), tt("Couldn’t open AirDrop."))}>
                          {tt("Open AirDrop")}
                        </button>
                      </div>}
                      {airDrop?.received.length ? <div className="dt-phone-status">
                        <p role="status">{tt("Received with AirDrop")}</p>
                        <ul className="dt-phone-files">
                          {airDrop.received.map((path) => <li key={path}>{basename(path)}</li>)}
                        </ul>
                      </div> : null}
                      <button type="button" disabled={busy} onClick={() => void run(async () => {
                        if (airDrop?.received.length) {
                          dialog.current?.close();
                          await revealReceivedPaths(airDrop.received);
                          return;
                        }
                        const folder = await api.dropPortalSystemReceived();
                        if (!dialog.current?.open) return;
                        dialog.current.close();
                        navigate(activeBrowser(), folder);
                      }, tt("Couldn’t open received files."))}>{tt("Open received files")}</button>
                    </>
                  ) : <p className="dt-phone-hint">
                    {tt("Use Link to Windows on your paired Android phone, or Nearby sharing on another PC. Windows handles the request.")}
                  </p>}
                </section>
                {macCompact && phone && phoneAvailable && phoneTransfers}
                <details key={mode} className="dt-details dt-connection-settings">
                  <summary>{macCompact ? tt("More options") : tt("Connection settings")}</summary>
                  <div className="dt-flow">
                    {macCompact && mode === "receive" && phoneAvailable && <div className="dt-phone-hotspot">
                      {/* macOS cannot advertise this Mac to phones over Bluetooth, so a phone without
                          AirDrop reaches Quick Share here only on a shared network: its hotspot is easiest. */}
                      <p className="dt-phone-hint">{tt("No AirDrop on the phone and not on this Wi-Fi? Turn on its hotspot and connect this Mac to it.")}</p>
                      <button type="button" disabled={busy}
                        onClick={() => void run(() => api.openWifiSettings(), tt("Couldn’t open Wi-Fi settings."))}>
                        {tt("Open Wi-Fi settings")}
                      </button>
                    </div>}
                    {codeControls}
                    {mode === "receive" ? receiveSetup : <>{peerControls}{offerButton}</>}
                  </div>
                </details>
              </>
            )}
            {!macCompact && phone && phoneAvailable && phoneTransfers}
          </div>
          <footer className="dt-footer">
            {mode === "send" && port === undefined && pending.length > 0 && showGallSetup && !hasSavedDevices && offerButton}
            {mode === "receive" && manifest && !preview && (
              <div className="dt-actions">
                <button type="button" className={selected.length ? "dt-primary" : undefined} disabled={busy || !selected.length}
                  onClick={() => downloadBatch(manifest, selected)}>{tt("Save selection…")}</button>
                <button type="button" className={selected.length ? undefined : "dt-primary"} disabled={busy || !manifest.entries.length}
                  onClick={() => downloadBatch(manifest, manifest.entries.map((entry) => entry.entry_id))}>{tt("Save all…")}</button>
              </div>
            )}
            {transfer && transfer.total > 0 ? (
              <label>
                {tt("Received {received} of {total}", {
                  received: formatSize(transfer.received), total: formatSize(transfer.total),
                })}
                <progress max={transfer.total} value={transfer.received} />
              </label>
            ) : busy && <p role="status">{tt("Working…")}</p>}
            {transfer?.pausable && (
              <button type="button" disabled={transfer.pausing} onClick={() => void pauseTransfer(transfer.id)}>
                {transfer.pausing ? tt("Pausing transfer…") : tt("Pause transfer")}
              </button>
            )}
            {mode === "receive" && paused && manifest?.offerId === paused.offerId && !busy && (
              <>
                <p role="status">{tt("Transfer paused.")}</p>
                <button type="button" onClick={() => void run(() => runTransfer(paused))}>{tt("Resume transfer")}</button>
              </>
            )}
            {status && <p role="status">{status}</p>}
            {error && (
              <div className="dt-error">
                <p role="alert">{error.message}</p>
                {error.detail && (
                  <details className="dt-details">
                    <summary>{tt("Technical details")}</summary>
                    <p>{error.detail}</p>
                  </details>
                )}
              </div>
            )}
            {!phoneFocused && codeControls}
          </footer>
        </dialog>,
        document.body,
      )}
    </>
  );
}

function NearbyComparison({ local, result }: { local: string; result: DropPortalComparison }) {
  const { diff, identical } = result;
  const rows = useMemo(() => indexDiffRows(diff.ops, "unified", { context: 2, expanded: new Set() }), [diff]);
  const [visible, setVisible] = useState(200);
  const count = Math.min(visible, rows.length);
  return (
    <div className="device-transfer-comparison">
      <p>{tt("Local file {name}", { name: local })}</p>
      {identical ? <p>{tt("Files are identical.")}</p> : rows.blocks.length === 0 ? (
        <p>{tt("The file bytes differ, but the line comparison has no changes.")}</p>
      ) : (
        <>
          <pre tabIndex={0}>{Array.from({ length: count }, (_, index) => {
            const row = rows.rowAt(index);
            if (!row) return null;
            if (row.kind === "fold") {
              return <span key={index} className="comparison-fold">{tt("{count} unchanged lines", { count: row.count })}</span>;
            }
            if (!("side" in row)) return null;
            const symbol = row.t === "del" ? "−" : row.t === "ins" ? "+" : " ";
            const text = row.side === "a" ? diff.leftLines[row.an ?? 0] : diff.rightLines[row.bn ?? 0];
            return <span key={index} data-change={row.t}>{symbol} {text}</span>;
          })}</pre>
          {count < rows.length && (
            <button type="button" onClick={() => setVisible((previous) => previous + 200)}>{tt("Show more lines")}</button>
          )}
        </>
      )}
    </div>
  );
}
