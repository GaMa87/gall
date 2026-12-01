// Explains that this copy of Gall was built for another processor than the computer's
// (an Intel build under Rosetta 2 on Apple silicon, a Linux build under an emulator) and
// leads to the exact package to install instead. Two rows of processor chips show it at
// a glance: today the build goes through a translator, after the switch it fits directly.
import { useState } from "react";
import { dismissWrongBuild } from "../core/wrongBuild";
import { tt } from "../i18n";
import * as A from "../state/actions";
import type { Overlay } from "../state/store";
import { useStore } from "../state/store";
import { Icon } from "./Icon";

function openUrl(url: string) {
  import("@tauri-apps/plugin-opener").then(({ openUrl }) => openUrl(url)).catch(() => {});
}

/** A processor in words people recognise from their computer's box or About screen. */
export function processorName(os: string, arch: string): string {
  if (os === "macos") return arch === "aarch64" ? tt("Apple silicon (M1 or newer)") : tt("Intel");
  return arch === "aarch64" ? tt("ARM 64-bit") : tt("Intel or AMD 64-bit");
}

function chipCode(os: string, arch: string) {
  if (arch === "aarch64") return os === "macos" ? "M" : "ARM";
  return "x86";
}

function Chip({ os, arch, tone }: { os: string; arch: string; tone: "host" | "ok" | "off" }) {
  const pins = [10, 18, 26, 34];
  return (
    <svg className={`wb-chip ${tone}`} viewBox="0 0 44 44" aria-hidden="true">
      {pins.map((p) => <g key={p}>
        <line x1={p} y1="2" x2={p} y2="8" /><line x1={p} y1="36" x2={p} y2="42" />
        <line x1="2" y1={p} x2="8" y2={p} /><line x1="36" y1={p} x2="42" y2={p} />
      </g>)}
      <rect x="8" y="8" width="28" height="28" rx="5" />
      <text x="22" y="26.5" textAnchor="middle">{chipCode(os, arch)}</text>
    </svg>
  );
}

function Side({ os, arch, tone, caption }: { os: string; arch: string; tone: "host" | "ok" | "off"; caption: string }) {
  return (
    <div className="wb-side">
      <Chip os={os} arch={arch} tone={tone} />
      <div><span>{caption}</span><b>{processorName(os, arch)}</b></div>
    </div>
  );
}

export function WrongBuild({ back }: { back?: Overlay }) {
  const m = useStore((s) => s.info?.buildMismatch);
  const [dontShow, setDontShow] = useState(false);
  if (!m) return null;
  const mac = m.os === "macos";
  // Rosetta 2 translates Intel builds on Apple silicon; the opposite cannot start at all.
  const rosetta = mac && m.buildArch === "x86_64" && m.hostArch === "aarch64";
  const host = processorName(m.os, m.hostArch);
  const build = processorName(m.os, m.buildArch);
  const close = () => {
    if (dontShow) dismissWrongBuild(m);
    A.openOverlay(back ?? null);
  };
  const computer = mac ? tt("Your Mac") : tt("Your computer");
  const title = rosetta ? tt("This is the Intel version of Gall, but your Mac has Apple silicon") : tt("This Gall was built for {build}, but your computer has {host}", { build, host });
  const lead = rosetta
    ? tt("Gall still works, because macOS translates it with Rosetta 2 while it runs. The Apple silicon version starts faster, scrolls more smoothly and uses less battery.")
    : tt("It only runs through an emulator, which makes it much slower and can break previews. The {host} package runs at full speed.", { host });
  return (
    <div className="backdrop center" onMouseDown={close}>
      <div className="modal wrong-build" role="dialog" aria-labelledby="wb-title" tabIndex={-1} ref={(el) => el?.focus()}
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => { e.stopPropagation(); if (e.key === "Escape") close(); }}>
        <header className="wb-head">
          <span className="wb-badge"><Icon name="alert" size={14} />{tt("Wrong download for this computer")}</span>
          <h3 id="wb-title">{title}</h3>
        </header>
        <div className="body">
          <p className="wb-lead">{lead}</p>
          <div className="wb-rows">
            <div className="wb-row now">
              <span className="wb-when">{tt("Now")}</span>
              <Side os={m.os} arch={m.hostArch} tone="host" caption={computer} />
              <div className="wb-link slow"><span>{rosetta ? tt("Rosetta 2 translates") : tt("Emulated")}</span></div>
              <Side os={m.os} arch={m.buildArch} tone="off" caption={tt("This copy of Gall")} />
            </div>
            <div className="wb-row after">
              <span className="wb-when">{tt("After")}</span>
              <Side os={m.os} arch={m.hostArch} tone="host" caption={computer} />
              <div className="wb-link fast"><span><Icon name="check" size={12} />{tt("Runs natively")}</span></div>
              <Side os={m.os} arch={m.hostArch} tone="ok" caption={tt("The right Gall")} />
            </div>
          </div>
          {m.managed ? (
            <p className="wb-managed">{tt("Gall came from a package manager or app store. Remove it there and install it again so it picks the {host} build.", { host })}</p>
          ) : (
            <ol className="wb-steps">
              <li>
                <span>{tt("Download this file:")}</span>
                {m.asset ? <code>{m.asset}</code> : <span>{tt("the {host} package", { host })}</span>}
              </li>
              <li>{mac ? tt("Quit Gall, open the download and drag Gall to Applications. Choose Replace.") : tt("Install it the same way you installed this copy; it replaces it.")}</li>
              <li>{tt("Your settings, favorites and workspaces stay as they are.")}</li>
            </ol>
          )}
          {m.updateSwitches && <p className="wb-auto"><Icon name="refresh" size={13} />{tt("Prefer to wait? The next Gall update installs the Apple silicon version by itself.")}</p>}
          <label className="dialog-check">
            <input type="checkbox" checked={dontShow} onChange={(e) => setDontShow(e.target.checked)} />
            {tt("Don't show this again (About still shows it)")}
          </label>
        </div>
        <div className="buttons">
          <button className="link-btn wb-all" onClick={() => openUrl(m.releaseUrl)}>{tt("All downloads")}</button>
          <button className="btn" onClick={close}>{tt("Later")}</button>
          {!m.managed && <button className="btn primary" onClick={() => openUrl(m.assetUrl ?? m.releaseUrl)}>
            <Icon name="download" />{tt("Download for {host}", { host: rosetta ? tt("Apple silicon") : host })}
          </button>}
        </div>
      </div>
    </div>
  );
}

/** One line for About: always there while the build does not fit, even after "Don't show again". */
export function WrongBuildNote() {
  const m = useStore((s) => s.info?.buildMismatch);
  if (!m) return null;
  return (
    <button className="wb-note" onClick={() => A.openOverlay({ type: "wrongBuild" })}>
      <Icon name="alert" size={13} />
      <span>{tt("This is the {build} version; your computer has {host}.", { build: processorName(m.os, m.buildArch), host: processorName(m.os, m.hostArch) })}</span>
      <b>{tt("Fix")}</b>
    </button>
  );
}
