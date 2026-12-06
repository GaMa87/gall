import { isTauri } from "@tauri-apps/api/core";
import { isWindowsPath, parent } from "../core/path";
import { getState, setState, type TransferSource } from "./store";

export function canOfferPaths(paths: readonly string[]): boolean {
  return paths.length > 0 && paths.every((path) =>
    (path.startsWith("/") || isWindowsPath(path)) && parent(path) !== null);
}

export function canStageOffer(paths: readonly string[]): boolean {
  return isTauri() && !getState().pick && canOfferPaths(paths);
}

export function stageOffer(sources: readonly TransferSource[]) {
  if (!canStageOffer(sources.map((source) => source.path))) return;
  const { dropPortalRequest } = getState();
  setState({ dropPortalRequest: [...(dropPortalRequest ?? []), ...sources] });
}
