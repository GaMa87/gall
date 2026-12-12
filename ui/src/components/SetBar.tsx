// The bar of a result-set tab: what the set is, and what can be done with all of it.
import { useEffect, useState, useSyncExternalStore } from "react";
import { events } from "../api/ipc";
import { tt } from "../i18n";
import { setIdOf } from "../core/resultSet";
import * as A from "../state/actions";
import { controller } from "../state/controllers";
import { allSets, createSet, getSet, deleteSet, setsVersion, subscribeSets } from "../state/resultSets";
import { collectIdentical, combineInto, copySetAsList, copySetAsScript, dropFromSet, openSet, refreshLive, renameSet, setAuto } from "../state/resultSetActions";
import { elementAnchor } from "../core/anchor";
import { getState, type MenuItem } from "../state/store";

export function SetBar({ b, path }: { b: number; path: string }) {
  useSyncExternalStore(subscribeSets, setsVersion);
  const id = setIdOf(path) ?? "";
  const set = getSet(id);
  const auto = !!set?.live?.auto;
  // Why the focused item is in the set (the matching line, the group of identical files).
  const [why, setWhy] = useState("");
  const hasNotes = !!set?.notes;
  useEffect(() => {
    if (!hasNotes) return;
    const read = () => setWhy(getSet(id)?.notes?.[controller(b)?.focused()?.path ?? ""] ?? "");
    read();
    const t = window.setInterval(read, 250);
    return () => window.clearInterval(t);
  }, [b, id, hasNotes]);
  // A live set that follows its query: when a folder of the set changes, and every 20 s.
  useEffect(() => {
    if (!auto) return;
    let timer: number | undefined;
    const soon = () => { window.clearTimeout(timer); timer = window.setTimeout(() => void refreshLive(id, true), 1500); };
    const off = events.fsChanged(soon);
    const tick = window.setInterval(() => void refreshLive(id, true), 20_000);
    soon();
    return () => { window.clearTimeout(timer); window.clearInterval(tick); void off.then((f) => f()); };
  }, [auto, id]);
  if (!set) return <div className="set-bar"><span className="set-note">{tt("This collection no longer exists")}</span></div>;

  const selected = () => controller(b)?.explicitSelection?.().map((e) => e.path) ?? [];
  const others = allSets().filter((s) => s.id !== id);

  const combineMenu = (): MenuItem[] =>
    others.length
      ? (["union", "intersection", "difference"] as const).map((op) => ({
          label: op === "union" ? tt("Union with…") : op === "intersection" ? tt("Only what both contain, with…") : tt("Without what is in…"),
          submenu: others.map((o) => ({ label: `${o.name} (${o.paths.length})`, run: () => combineInto(op, id, o.id) })),
        }))
      : [{ label: tt("Collect another set first (Alt+A in a search)"), disabled: true }];

  const exportMenu = (): MenuItem[] => [
    { label: tt("Copy paths"), run: () => void copySetAsList(set.paths) },
    { label: tt("Copy as shell script: list"), run: () => void copySetAsScript(set.paths, "ls -ld {}") },
    { label: tt("Copy as shell script: copy to ./collected"), run: () => void copySetAsScript(set.paths, "cp -n {} ./collected/") },
    { label: tt("Copy as shell script: delete"), danger: true, run: () => void copySetAsScript(set.paths, "rm -rf {}") },
  ];

  const analyzeMenu = (): MenuItem[] => [
    { label: tt("Extra copies: same content, keep one of each"), run: () => void collectIdentical(id, "extras") },
    { label: tt("All files that share content with another"), run: () => void collectIdentical(id, "all") },
  ];

  const menu = (e: React.MouseEvent<HTMLButtonElement>, items: MenuItem[]) => A.showMenuAt(elementAnchor(e.currentTarget), items);

  return (
    <div className="set-bar">
      <button className="set-name" title={tt("Rename")} onClick={() => void renameSet(id)}>▦ {set.name}</button>
      <span className="set-note">{tt("{count} items from many folders", { count: set.paths.length })}</span>
      {why && <span className="set-why" title={why}>{why}</span>}
      <span className="set-spacer" />
      {set.live && (
        <>
          <button className="btn" title={tt("Run the search again: new matches appear, files that are gone leave")} onClick={() => void refreshLive(id)}>{tt("Refresh")}</button>
          <label className="set-auto" title={tt("Keep this collection up to date by itself")}><input type="checkbox" checked={auto} onChange={(e) => setAuto(id, e.target.checked)} /> {tt("Live")}</label>
        </>
      )}
      <button className="btn" title={tt("Take the selected items out of the collection; the files stay where they are")}
        onClick={() => { const s = selected(); if (s.length) dropFromSet(id, s); }}>{tt("Remove from set")}</button>
      <button className="btn" onClick={(e) => menu(e, combineMenu())}>{tt("Combine")}</button>
      <button className="btn" onClick={(e) => menu(e, analyzeMenu())}>{tt("Analyze")}</button>
      <button className="btn" onClick={(e) => menu(e, exportMenu())}>{tt("Export")}</button>
      <button className="btn" title={tt("Duplicate this collection")} onClick={() => openSet(createSet(`${set.name} (copy)`, set.paths).id, b)}>{tt("Duplicate")}</button>
      <button className="btn" title={tt("Delete the collection (the files stay)")} onClick={() => {
        const br = getState().session?.browsers[b];
        deleteSet(id);
        if (br && br.tabs.length > 1) A.sessionCmd({ op: "close", b, idx: br.active });
        else A.navigate(b, getState().info?.home ?? "/");
      }}>{tt("Close")}</button>
    </div>
  );
}
