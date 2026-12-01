// Whether the "wrong download" notice opens at startup. "Don't show again" remembers the
// pair of processors, so a later wrong download (another computer, another pair) shows again.
import type { BuildMismatch } from "../api/types";

const DISMISS_KEY = "gall.wrongBuildDismissed";

export function mismatchId(m: BuildMismatch) { return `${m.os}:${m.buildArch}>${m.hostArch}`; }

export function shouldShowWrongBuild(m: BuildMismatch | null | undefined, store: Pick<Storage, "getItem"> | null = safeStorage()): m is BuildMismatch {
  if (!m) return false;
  try { return store?.getItem(DISMISS_KEY) !== mismatchId(m); } catch { return true; }
}

export function dismissWrongBuild(m: BuildMismatch, store: Pick<Storage, "setItem"> | null = safeStorage()) {
  try { store?.setItem(DISMISS_KEY, mismatchId(m)); } catch { /* private mode */ }
}

function safeStorage(): Storage | null {
  try { return typeof localStorage === "undefined" ? null : localStorage; } catch { return null; }
}
