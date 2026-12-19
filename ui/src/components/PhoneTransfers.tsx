import { useEffect, useRef, useState, type ReactNode } from "react";
import { api, events } from "../api/ipc";
import type {
  PhoneTransferCapabilities, PhoneTransferDevice, PhoneTransferJob, PhoneTransferOffer, PhoneTransferProtocol, PhoneTransferSession,
} from "../api/types";
import { formatSize } from "../core/format";
import { tt } from "../i18n";
import { Icon } from "./Icon";

type Mode = "send" | "receive";

// Push events from the Quick Share service deliver devices, offers, PINs and progress immediately.
// These slower timers only trigger periodic rescans in Send mode or act as a safety fallback.
const OFFER_FALLBACK_POLL_MS = 5000;
const DISCOVERY_RESCAN_MS = 10_000;
const JOB_FALLBACK_POLL_MS = 1500;

type Props = {
  capabilities: PhoneTransferCapabilities;
  enabled: boolean;
  showTransfers: boolean;
  mode: Mode;
  paths: readonly string[];
  disabled: boolean;
  connectionSettings: ReactNode;
  /** Only what needs the user: found devices, offers and transfers. The parent shows how to
   *  receive and the connection settings (macOS, where AirDrop is the main path). */
  compact?: boolean;
  onOpenReceived: (protocol: PhoneTransferProtocol, paths?: string[]) => void;
  onReceiveActivityChange: (active: boolean) => void;
};

type Transfer = { protocol: PhoneTransferProtocol; target: string; value: PhoneTransferJob };

type Nearby = {
  mode: Mode;
  session: PhoneTransferSession;
  devices: PhoneTransferDevice[];
  offers: PhoneTransferOffer[];
  scanned: boolean;
};

function offerKey(offer: PhoneTransferOffer) {
  return `${offer.protocol}:${offer.id}`;
}

function useNearby(protocol: PhoneTransferProtocol, enabled: boolean, mode: Mode, retry: number, pauseScan: boolean) {
  const [nearby, setNearby] = useState<Nearby>();
  const [error, setError] = useState("");
  const pauseScanRef = useRef(pauseScan);
  pauseScanRef.current = pauseScan;

  useEffect(() => {
    setNearby(undefined);
    setError("");
    if (!enabled) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    let refreshVisibilityAt = 0;

    const subscription = events.dropPortalPhone?.((event) => {
      if (!active || event.protocol !== protocol) return;
      if (event.kind === "devices" && mode === "send") {
        setNearby((current) => current && { ...current, devices: event.devices, scanned: true });
        setError("");
      } else if (event.kind === "offers" && mode === "receive") {
        setNearby((current) => current && { ...current, offers: event.offers, scanned: true });
        setError("");
      } else if (event.kind === "error") {
        setError(event.message);
      }
    })?.catch(() => undefined);

    async function poll() {
      try {
        if (mode === "receive" && Date.now() >= refreshVisibilityAt) {
          await api.dropPortalPhoneStart(protocol, true);
          if (!active) return;
          refreshVisibilityAt = Date.now() + 8 * 60_000;
        }
        const update = mode === "send"
          ? { devices: await api.dropPortalPhoneDevices(protocol, !pauseScanRef.current) }
          : { offers: await api.dropPortalPhoneOffers(protocol) };
        if (active) {
          setNearby((current) => current && { ...current, ...update, scanned: true });
          setError("");
        }
      } catch (failure) {
        if (active) setError(String(failure));
      } finally {
        if (active) {
          timer = setTimeout(() => void poll(), mode === "send" ? DISCOVERY_RESCAN_MS : OFFER_FALLBACK_POLL_MS);
        }
      }
    }

    void api.dropPortalPhoneStart(protocol, mode === "receive").then((session) => {
      if (!active) return;
      refreshVisibilityAt = Date.now() + 8 * 60_000;
      setNearby({ mode, session, devices: [], offers: [], scanned: false });
      void poll();
    }).catch((failure) => {
      if (active) setError(String(failure));
    });

    return () => {
      active = false;
      clearTimeout(timer);
      void subscription?.then((unlisten) => unlisten?.());
      // Stop advertising this computer as soon as the receive view closes or switches away.
      if (mode === "receive") {
        void api.dropPortalPhoneVisible?.(protocol, false)?.catch(() => {});
      }
    };
  }, [protocol, enabled, mode, retry]);

  return {
    nearby: enabled && nearby?.mode === mode ? nearby : undefined,
    error: enabled ? error : "",
  };
}

export function PhoneTransfers({
  capabilities, enabled, showTransfers, mode, paths, disabled, connectionSettings, compact = false, onOpenReceived,
  onReceiveActivityChange,
}: Props) {
  const [retry, setRetry] = useState(0);
  const [accepted, setAccepted] = useState(false);
  const [answeredOffers, setAnsweredOffers] = useState<string[]>([]);
  const [job, setJob] = useState<Transfer>();
  const [receipt, setReceipt] = useState<Transfer>();
  const [working, setWorking] = useState(false);
  const operation = useRef(false);
  const [error, setError] = useState<{ message: string; detail: string }>();

  // Pre-warm Quick Share and start discovering nearby phones as soon as Device transfers opens,
  // even before the user finishes staging files in Send mode.
  const warmNearby = enabled && showTransfers;
  const showNearby = warmNearby && (mode === "receive" || paths.length > 0);
  const sending = job?.value.state === "running";
  const receiving = receipt?.value.state === "running";
  const quickShare = useNearby("quickshare", warmNearby && capabilities.quickShare, mode, retry, sending);
  const tracked = mode === "receive" ? receipt : job;
  const setTracked = mode === "receive" ? setReceipt : setJob;
  const tracking = tracked?.value.state === "running";

  useEffect(() => {
    setError(undefined);
    if (!enabled || mode !== "receive") setAccepted(false);
  }, [enabled, mode]);

  useEffect(() => {
    if (!enabled || !tracked || !tracking) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const { protocol, value: { id } } = tracked;

    function setValue(value: PhoneTransferJob) {
      setTracked((previous) => previous?.value.id === id ? { ...previous, value } : previous);
    }

    const subscription = events.dropPortalPhone?.((event) => {
      if (!active || event.kind !== "job" || event.protocol !== protocol || event.job.id !== id) return;
      setValue(event.job);
      if (event.job.state !== "running") clearTimeout(timer);
    })?.catch(() => undefined);

    async function poll() {
      try {
        const latest = await api.dropPortalPhoneJob(protocol, id);
        if (!active) return;
        setValue(latest ?? { id, state: "failed" });
        if (latest?.state === "running") timer = setTimeout(() => void poll(), JOB_FALLBACK_POLL_MS);
      } catch (failure) {
        if (active) setValue({ id, state: "failed", error: String(failure) });
      }
    }

    void poll();
    return () => {
      active = false;
      clearTimeout(timer);
      void subscription?.then((unlisten) => unlisten?.());
    };
  // eslint-disable-next-line react-hooks/exhaustive-deps -- polls while a transfer runs; each answer replaces `tracked`
  }, [enabled, tracked?.protocol, tracked?.value.id, tracking, setTracked]);

  async function run(work: () => Promise<void>, message: string) {
    if (operation.current) return;
    operation.current = true;
    setWorking(true);
    setError(undefined);
    try {
      await work();
    } catch (failure) {
      setError({ message, detail: String(failure) });
    } finally {
      operation.current = false;
      setWorking(false);
    }
  }

  function send(device: PhoneTransferDevice) {
    if (!paths.length || sending) return;
    void run(async () => {
      const id = await api.dropPortalPhoneSend(device.protocol, device.key, [...paths]);
      setJob({ protocol: device.protocol, target: device.name, value: { id, state: "running" } });
    }, tt("Couldn’t start the transfer."));
  }

  function answer(offer: PhoneTransferOffer, accept: boolean) {
    void run(async () => {
      await api.dropPortalPhoneAnswer(offer.protocol, offer.id, accept);
      setAnsweredOffers((current) => [...current.slice(-63), offerKey(offer)]);
      if (!accept) return;
      setAccepted(true);
      setReceipt({ protocol: offer.protocol, target: offer.from, value: { id: offer.id, state: "running" } });
    }, tt("Couldn’t answer the transfer request."));
  }

  const nearby = quickShare.nearby;
  const devices = [...(nearby?.devices ?? [])]
    .sort((a, b) => a.name.localeCompare(b.name) || a.key.localeCompare(b.key));
  const offers = (nearby?.offers ?? []).filter((offer) => !answeredOffers.includes(offerKey(offer)));
  const locked = disabled || working;
  const progress = job?.value.progress;
  const connectionError = quickShare.error;

  const receiveActive = showNearby && mode === "receive" && (working || !!receipt || accepted);
  useEffect(() => {
    onReceiveActivityChange(receiveActive);
    return () => onReceiveActivityChange(false);
  }, [receiveActive, onReceiveActivityChange]);

  if (!enabled) return null;
  const quiet = compact && (mode === "send" ? !devices.length && !job : !offers.length && !receipt && !accepted) && !error;

  return (
    <>
      {showTransfers && (mode === "receive" || paths.length > 0 || job) && !quiet && (
        <section className="dt-phone" aria-label={mode === "send" ? tt("Nearby devices") : tt("Incoming transfers")}>
          {mode === "send" ? (
            <>
              <h3>{tt("Nearby devices")}</h3>
              {devices.length ? (
                <ul className="dt-phone-devices">
                  {devices.map((device) => (
                    <li key={device.key}>
                      <button type="button" disabled={locked || sending || !paths.length}
                        onClick={() => send(device)}>
                        <span className="dt-phone-avatar"><Icon name="phone" size={20} /></span>
                        <span className="dt-file-name">{device.name}</span>
                        <Icon name="forward" size={16} />
                      </button>
                    </li>
                  ))}
                </ul>
              ) : !connectionError && capabilities.quickShare && <p className="dt-phone-hint" role="status">{nearby?.scanned
                ? tt("Keep sharing open on the nearby device.")
                : tt("Searching for nearby devices…")}</p>}
            </>
          ) : (
            <>
              {nearby && !compact && <p className="dt-phone-hint">{tt("Visible as {name}", { name: nearby.session.alias })}</p>}
              {offers.length ? (
                <ul className="dt-list dt-phone-offers">
                  {offers.map((offer) => (
                    <li key={offerKey(offer)} className="dt-phone-offer">
                      <strong>{offer.from}</strong>
                      <ul className="dt-phone-files">
                        {offer.files.map((file) => <li key={file.id}>{file.name}
                          {file.size !== null && <small>{formatSize(file.size)}</small>}</li>)}
                      </ul>
                      {offer.pin && <p>{tt("Match the code on your phone")} <bdi className="dt-phone-pin">{offer.pin}</bdi></p>}
                      <div className="dt-actions">
                        <button type="button" className="dt-primary" disabled={locked || receiving}
                          onClick={() => answer(offer, true)}>{tt("Accept")}</button>
                        <button type="button" disabled={locked}
                          onClick={() => answer(offer, false)}>{tt("Decline")}</button>
                      </div>
                    </li>
                  ))}
                </ul>
              ) : !connectionError && !receipt && capabilities.quickShare && <p role="status">{accepted
                ? tt("Transfer accepted. Check received files when your phone finishes.")
                : nearby ? tt("Waiting for a transfer…") : tt("Getting ready to receive…")}</p>}
              {receipt && <div className="dt-phone-status">
                <p role="status">{receiving
                  ? tt("Receiving from {name}…", { name: receipt.target })
                  : receipt.value.state === "done"
                    ? tt("Received from {name}", { name: receipt.target })
                    : tt("Transfer from {name} failed.", { name: receipt.target })}</p>
                {receiving && <progress aria-label={tt("Transfer progress")} max={receipt.value.progress?.size}
                  value={receipt.value.progress?.done} />}
                {receipt.value.error && <p className="dt-phone-hint">{receipt.value.error}</p>}
              </div>}
              {!receiving && ((nearby && !compact) || receipt?.value.saved_paths?.length) ? <div className="dt-actions">
                <button type="button" disabled={locked}
                  onClick={() => onOpenReceived(receipt?.protocol ?? "quickshare", receipt?.value.saved_paths)}>
                  {tt("Open received files")}
                </button>
              </div> : null}
            </>
          )}
          {job && mode === "send" && (
            <div className="dt-phone-status">
              <p role="status">{job.value.state === "running"
                ? tt("Sending to {name}…", { name: job.target })
                : job.value.state === "done"
                  ? tt("Sent to {name}", { name: job.target })
                  : tt("Transfer to {name} failed.", { name: job.target })}</p>
              {sending && <>
                <progress aria-label={tt("Transfer progress")} max={progress?.size || undefined}
                  value={progress?.size ? Math.min(progress.done, progress.size) : undefined} />
                {job.value.pin && <p>{tt("Match the code on your phone")} <bdi className="dt-phone-pin">{job.value.pin}</bdi></p>}
              </>}
              {job.value.error && <p className="dt-phone-hint">{job.value.error}</p>}
            </div>
          )}
          {error && (
            <div className="dt-error">
              <p role="alert">{error.message}</p>
              <details className="dt-details">
                <summary>{tt("Technical details")}</summary>
                <p>{error.detail}</p>
              </details>
            </div>
          )}
          {connectionError && !nearby && !compact && (
            <div className="dt-error">
              <p role="alert">{tt("Couldn’t find nearby devices.")}</p>
              <button type="button" disabled={locked} onClick={() => setRetry((current) => current + 1)}>
                {tt("Try again")}
              </button>
            </div>
          )}
        </section>
      )}
      {!compact && <details key={mode} className="dt-details dt-connection-settings">
        <summary>{tt("Connection settings")}</summary>
        <div className="dt-flow">
          {connectionSettings}
          {connectionError && <p className="dt-phone-hint">{connectionError}</p>}
        </div>
      </details>}
    </>
  );
}
