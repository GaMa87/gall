// UI line icons (24×24 grid, stroke based) are original. File/folder icons come from the
// Catppuccin icon theme (MIT), see core/fileIcons.ts and public/icons/catppuccin/LICENSE.
import { useEffect, useState, useSyncExternalStore, useId, type CSSProperties, type ReactNode } from "react";
import { fileIconId, folderEmblem, folderIconId, iconUrl, isPlainFolder } from "../core/fileIcons";
import { folderGeometry } from "../core/folderGlyph";
import { useStore } from "../state/store";
import { api } from "../api/ipc";
import { isAppBundle } from "../core/appBundle";

const P: Record<string, string> = {
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  file: "M6 3h8l4 4v14H6z M14 3v4h4",
  image: "M4 5h16v14H4z M4 16l5-5 4 4 3-3 4 4 M15 9.5a1.5 1.5 0 1 0 0-.01",
  video: "M4 6h12v12H4z M16 10l5-3v10l-5-3",
  model: "M12 3l8 4.5v9L12 21l-8-4.5v-9z M12 12l8-4.5 M12 12v9 M12 12L4 7.5",
  audio: "M9 18V6l10-2v12 M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0 M19 16a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0",
  pdf: "M6 3h8l4 4v14H6z M14 3v4h4 M8.5 15h7 M8.5 12h7 M8.5 18h4",
  text: "M6 3h8l4 4v14H6z M14 3v4h4 M9 11h6 M9 14h6 M9 17h4",
  code: "M6 3h8l4 4v14H6z M14 3v4h4 M10 12l-2 2 2 2 M14 12l2 2-2 2",
  archive: "M5 4h14v16H5z M11 4v2h2v2h-2v2h2v2h-2 M10 14h4v3h-4z",
  extract: "M4 9h16v11H4z M3 5h18v4H3z M12 12v6 M9 15l3 3 3-3",
  note: "M5 4h14v12l-4 4H5z M15 20v-4h4 M8 9h8 M8 12h6",
  link: "M10 14a4 4 0 0 0 5.66 0l3-3a4 4 0 0 0-5.66-5.66l-1 1 M14 10a4 4 0 0 0-5.66 0l-3 3a4 4 0 0 0 5.66 5.66l1-1",
  drive: "M3 14l2.5-8h13L21 14v4H3z M3 14h18 M17 16.5h.01",
  home: "M4 11l8-7 8 7v9h-5v-6H9v6H4z",
  trash: "M5 7h14 M9 7V4h6v3 M7 7l1 13h8l1-13",
  // A symmetric 8-tooth gear (generated: teeth at 22.5° + k·45°, root r 7.8, tip r 10.5) and its hub.
  settings: "M19.71 13.19L22.17 14.63L21.05 17.33L18.29 16.61L16.61 18.29L17.33 21.05L14.63 22.17L13.19 19.71L10.81 19.71L9.37 22.17L6.67 21.05L7.39 18.29L5.71 16.61L2.95 17.33L1.83 14.63L4.29 13.19L4.29 10.81L1.83 9.37L2.95 6.67L5.71 7.39L7.39 5.71L6.67 2.95L9.37 1.83L10.81 4.29L13.19 4.29L14.63 1.83L17.33 2.95L16.61 5.71L18.29 7.39L21.05 6.67L22.17 9.37L19.71 10.81z M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
  info: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z M12 11v6 M12 7.5v.01",
  layoutStd: "M3 4h18v16H3z M12 4v16",
  layoutCols: "M3 4h18v16H3z M3 12h18",
  layoutClassic: "M3 4h18v16H3z M3 8h18",
  search: "M10.5 17a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13z M20 20l-4.8-4.8",
  wand: "M4 20L16 8 M14 4l1 2 2 1-2 1-1 2-1-2-2-1 2-1z M19 11l.7 1.3L21 13l-1.3.7L19 15l-.7-1.3L17 13l1.3-.7z",
  window: "M3 5h18v14H3z M3 9h18",
  phone: "M7 3h10a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z M11 17h2",
  wifi: "M3 9a14 14 0 0 1 18 0 M6 13a9 9 0 0 1 12 0 M9 17a4.5 4.5 0 0 1 6 0 M12 20h.01",
  bluetooth: "M7 7l10 10-5 5V2l5 5L7 17",
  plus: "M12 5v14 M5 12h14",
  close: "M6 6l12 12 M18 6L6 18",
  chevronRight: "M9 6l6 6-6 6",
  chevronDown: "M6 9l6 6 6-6",
  chevronUp: "M6 15l6-6 6 6",
  chevronLeft: "M15 6l-6 6 6 6",
  up: "M12 19V5 M6 11l6-6 6 6",
  back: "M19 12H5 M11 6l-6 6 6 6",
  forward: "M5 12h14 M13 6l6 6-6 6",
  // Live Tab Pair modes: Linked reuses the chain ("link"); Tandem is two people walking the same way;
  // Flow is a folder passing items to the other folder along an arc. Solid strokes only: dashes vanish at 14 px.
  pairTandem: "M9.5 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0 M3 14.5a4 4 0 0 1 8 0 M19.5 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0 M13 14.5a4 4 0 0 1 8 0 M3 19.5h17 M17 16.5l3 3-3 3",
  flowRight: "M2 21v-7h3l1.5 1.5H10V21z M14 21v-7h3l1.5 1.5H22V21z M6 10.5C8 5 16 5 18 10.5 M15.4 9L18 10.5L19 7.7",
  flowLeft: "M22 21v-7h-3l-1.5 1.5H14V21z M10 21v-7H7l-1.5 1.5H2V21z M18 10.5C16 5 8 5 6 10.5 M8.6 9L6 10.5L5 7.7",
  swap: "M4 8h16 M16 4l4 4-4 4 M20 16H4 M8 12l-4 4 4 4",
  sort: "M7 4v16 M3 16l4 4 4-4 M17 20V4 M13 8l4-4 4 4",
  view: "M4 5h6v6H4z M14 5h6v6h-6z M4 15h6v4H4z M14 15h6v4h-6z",
  list: "M8 6h12 M8 12h12 M8 18h12 M4 6h.01 M4 12h.01 M4 18h.01",
  paste: "M9 4h6v3H9z M7 5H5v16h14V5h-2 M9 13h6 M9 17h4",
  more: "M5 12h.01 M12 12h.01 M19 12h.01",
  eject: "M5 15h14 M12 5l7 7H5z M5 19h14",
  lock: "M6 11h12v9H6z M8 11V8a4 4 0 0 1 8 0v3",
  down: "M12 5v14 M6 13l6 6 6-6",
  download: "M12 4v11 M7 10l5 5 5-5 M5 20h14",
  refresh: "M20 11a8 8 0 1 0-2.3 5.7 M20 4v7h-7",
  compare: "M8 4v16 M16 4v16 M3 8h5 M16 16h5 M5 6l-2 2 2 2 M19 14l2 2-2 2",
  activity: "M3 12h4l3-8 4 16 3-8h4",
  star: "M12 3l2.8 5.7 6.2.9-4.5 4.4 1 6.2L12 17.3 6.5 20.2l1-6.2L3 9.6l6.2-.9z",
  history: "M3 12a9 9 0 1 0 3-6.7 M3 4v5h5 M12 7v5l3 3",
  terminal: "M4 5h16v14H4z M7 9l3 3-3 3 M12 15h5",
  open: "M14 4h6v6 M20 4l-9 9 M18 14v6H4V6h6",
  columns: "M4 5h4v14H4z M10 5h4v14h-4z M16 5h4v14h-4z",
  crumbs: "M3 12h4 M10 12h4 M17 12h4 M6 9l2 3-2 3 M13 9l2 3-2 3",
  foldersTop: "M3 6a1 1 0 0 1 1-1h3l1 1h5a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z M17 7v12 M14 16l3 3 3-3 M4 15h7 M4 19h7",
  copy: "M8 8h12v12H8z M16 8V4H4v12h4",
  cut: "M6 7a2.5 2.5 0 1 0 0-.01 M6 17a2.5 2.5 0 1 0 0-.01 M8 8l12 10 M8 16L20 6",
  rename: "M4 20h4L19 9l-4-4L4 16z M13 7l4 4",
  tag: "M3 12V4h8l10 10-8 8z M7.5 8a.5.5 0 1 0 0-.01",
  newFile: "M6 3h8l4 4v14H6z M14 3v4h4 M12 11v6 M9 14h6",
  newFolder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z M12 10v6 M9 13h6",
  check: "M5 12l5 5 9-10",
  locate: "M12 21s-7-6.5-7-12a7 7 0 0 1 14 0c0 5.5-7 12-7 12z M12 11.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5",
  // The triangle's centroid, not its bounding box, sits at the centre.
  play: "M8 5v14l12-7z",
  fit: "M4 9V4h5 M20 9V4h-5 M4 15v5h5 M20 15v5h-5",
  sidebar: "M3 4h18v16H3z M9 4v16",
  undo: "M9 14L4 9l5-5 M4 9h10a6 6 0 0 1 0 12h-3",
  pane: "M3 4h18v16H3z M15 4v16 M15 12h6",
  error: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z M9 9l6 6 M15 9l-6 6",
  alert: "M12 4l9 16H3z M12 10v4.5 M12 17.5v.01",
  cloud: "M7 18a4.5 4.5 0 0 1-.6-8.96A6 6 0 0 1 17.8 8.5 4.75 4.75 0 0 1 17.25 18z",
  bell: "M6 16V11a6 6 0 0 1 12 0v5l2 2H4z M10 20a2 2 0 0 0 4 0",
  eye: "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z",
  eyeOff: "M3 3l18 18 M10.6 10.6a3 3 0 0 0 4.2 4.2 M9.9 5.2A10.4 10.4 0 0 1 12 5c6 0 10 7 10 7a17.6 17.6 0 0 1-3.2 4.1 M6.6 6.6C4 8.4 2 12 2 12s4 7 10 7a10.4 10.4 0 0 0 3.4-.6",
  paneLeft: "M3 4h18v16H3z M12 4v16 M6 8h3 M6 12h3 M6 16h3",
  paneRight: "M3 4h18v16H3z M12 4v16 M15 8h3 M15 12h3 M15 16h3",
  paneBoth: "M3 4h18v16H3z M12 4v16 M6 9h3 M6 15h3 M15 9h3 M15 15h3",
  paneTop: "M3 4h18v16H3z M3 12h18 M7 8h10",
  paneBottom: "M3 4h18v16H3z M3 12h18 M7 16h10",
  paneBothV: "M3 4h18v16H3z M3 12h18 M7 8h10 M7 16h10",
};

export function Icon({ name, size = 16, color, style, title }: { name: string; size?: number; color?: string; style?: CSSProperties; title?: string }) {
  const d = P[name] ?? P.file;
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke={color ?? "currentColor"} strokeWidth={1.7}
      strokeLinecap="round" strokeLinejoin="round" style={{ flexShrink: 0, ...style }} aria-hidden={!title}>
      {title && <title>{title}</title>}
      <path d={d} />
    </svg>
  );
}

/** The icon for a Live Tab Pair mode (chain = Linked, parallel arrows = Tandem, wall + arrow = Flow). */
export function PairModeIcon({ pair, size = 14 }: { pair: { mode: string; flowDir?: string }; size?: number }) {
  const name = pair.mode === "tandem" ? "pairTandem" : pair.mode === "flow" ? (pair.flowDir === "rightToLeft" ? "flowLeft" : "flowRight") : "link";
  return <Icon name={name} size={size} />;
}

/** "Not on any remote": an empty cloud with a thin red strike. The outline breaks beside the strike,
 *  so the two stay apart at small sizes. */
export function CloudOffIcon({ size = 16 }: { size?: number }) {
  const gap = useId();
  const strike = "M5 3.5l14 17";
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.5}
      strokeLinecap="round" strokeLinejoin="round" style={{ flexShrink: 0 }} aria-hidden="true">
      <mask id={gap} maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24">
        <path d="M0 0h24v24H0z" fill="#fff" stroke="none" />
        <path d={strike} stroke="#000" strokeWidth={4.6} />
      </mask>
      <path d={P.cloud} mask={`url(#${gap})`} />
      <path d={strike} stroke="var(--readable-danger, var(--danger))" />
    </svg>
  );
}

/** Tracks <html data-theme> so themed icon sets follow light/dark switches (incl. "system"). */
function subscribeTheme(cb: () => void) {
  const mo = new MutationObserver(cb);
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  return () => mo.disconnect();
}
export function useLightTheme(): boolean {
  return useSyncExternalStore(subscribeTheme, () => document.documentElement.dataset.theme === "light", () => false);
}

type IconEntry = { isDir: boolean; ext: string; isSymlink?: boolean; name?: string; path?: string };

// Filled folder in a 16×16 box, like Explorer's: a darker back with the tab, a lighter front.
const FOLDER_BACK = "M1 3.5A1.5 1.5 0 0 1 2.5 2h3.4a1.5 1.5 0 0 1 1.06.44L8.03 3.5h5.47A1.5 1.5 0 0 1 15 5v7.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 12.5z";
const FOLDER_FRONT_OPEN = "M3.3 6.5h11.3a.8.8 0 0 1 .77 1.02L13.9 12.9a1.5 1.5 0 0 1-1.44 1.1H2.1a.8.8 0 0 1-.78-.98l1.2-5.9a.8.8 0 0 1 .78-.62z";

/** A filled folder in `color` (default: the theme's folder colour), with the emblem of
 *  a special folder (src, .git, …) taken from its Catppuccin icon. It is drawn in whole device pixels
 *  (see core/folderGlyph.ts): scaled from a 16-unit viewBox at 125 % or 150 % every edge sat on a
 *  fraction of a pixel and the icon was soft. */
export function FolderGlyph({ size, color, url, emblem, open = false }: { size: number; color?: string; url: string; emblem: boolean; open?: boolean }) {
  const [markup, setMarkup] = useState("");
  useEffect(() => {
    let live = true;
    if (emblem) folderEmblem(url).then((m) => live && setMarkup(m));
    else setMarkup("");
    return () => { live = false; };
  }, [url, emblem]);
  const c = color ?? "var(--folder)";
  // The list re-renders (new icon size) when the display scale changes, so reading it here is enough.
  const dpr = window.devicePixelRatio || 1;
  const g = folderGeometry(Math.round(size * dpr));
  const back = `color-mix(in oklch, ${c} 80%, #000)`;
  return (
    <svg className="ficon-folder" data-tint={color} width={size} height={size} viewBox={`0 0 ${g.size} ${g.size}`} aria-hidden style={{ "--fe-halo": `${g.emblem.halo}px` } as CSSProperties}>
      {open ? (
        // The open folder (current folder in a tree) keeps the 16-unit art, scaled.
        <g transform={`scale(${g.size / 16})`}>
          <path d={FOLDER_BACK} fill={back} />
          <path className="ff" d={FOLDER_FRONT_OPEN} fill={c} />
        </g>
      ) : (
        <>
          <path d={g.back} fill={back} />
          <path className="ff" d={g.front} fill={c} />
          <path d={`M${g.line.x1} ${g.line.y}H${g.line.x2}`} stroke="#fff" strokeOpacity={0.22} strokeWidth={1} shapeRendering="crispEdges" />
        </>
      )}
      {markup && (
        // The emblem sits in the folder's bottom-right corner at a whole number of device pixels per
        // unit, inside the icon's box, so its 1-unit strokes are whole pixels wide and not blurred.
        <g data-emblem transform={g.emblem.transform}>
          <g className="fe-halo" dangerouslySetInnerHTML={{ __html: markup }} />
          <g dangerouslySetInnerHTML={{ __html: markup }} />
        </g>
      )}
    </svg>
  );
}
// Application icons by path and size: the object URL once loaded, null when there is none.
const appIcons = new Map<string, string | null>();
const appIconLoads = new Map<string, Promise<string | null>>();

function loadAppIcon(key: string, path: string, size: number): Promise<string | null> {
  let p = appIconLoads.get(key);
  if (!p) {
    p = api
      .appIcon(path, size)
      .then((png) => URL.createObjectURL(new Blob([png as BlobPart], { type: "image/png" })))
      .catch(() => null)
      .then((url) => (appIcons.set(key, url), url));
    appIconLoads.set(key, p);
  }
  return p;
}

/** macOS: an application's own icon, like Finder's; an empty box of the same size while it loads. */
function AppIcon({ path, size, fallback }: { path: string; size: number; fallback: ReactNode }) {
  // One request per bucket, shared by the list, the grid and the preview.
  const px = size <= 32 ? 32 : 128;
  const key = `${px}\n${path}`;
  const [url, setUrl] = useState<string | null | undefined>(() => appIcons.get(key));
  useEffect(() => {
    if (appIcons.has(key)) return setUrl(appIcons.get(key));
    let live = true;
    setUrl(undefined);
    void loadAppIcon(key, path, px).then((u) => live && setUrl(u));
    return () => {
      live = false;
    };
  }, [key, path, px]);
  if (url === null) return <>{fallback}</>;
  if (url === undefined) return <span style={{ width: size, height: size, display: "inline-block" }} />;
  return <img src={url} width={size} height={size} draggable={false} alt="" decoding="async" />;
}

/** Catppuccin (Zed) icon for a file, or a filled folder; by name when known, else by extension. */
export function FileIcon({ entry, size = 16, open = false }: { entry: IconEntry; size?: number; open?: boolean }) {
  const light = useLightTheme();
  const tint = useStore((s) => (entry.isDir && entry.path ? s.settings?.folderColors[entry.path] : undefined));
  const name = entry.name ?? (entry.ext ? `x.${entry.ext}` : "x");
  const id = entry.isDir ? folderIconId(entry.name ?? "", open) : fileIconId(name);
  const url = iconUrl(id, light);
  const app = useStore((s) => !!entry.path && isAppBundle(entry, s.info?.platform));
  const folder = <FolderGlyph size={size} color={tint} url={url} emblem={!isPlainFolder(id)} open={open} />;
  return (
    <span className="ficon" style={{ position: "relative", display: "inline-flex", flexShrink: 0 }}>
      {app && entry.path ? (
        <AppIcon path={entry.path} size={size} fallback={folder} />
      ) : entry.isDir ? (
        folder
      ) : (
        <img src={url} width={size} height={size} draggable={false} alt="" decoding="async" />
      )}
      {entry.isSymlink && (
        <span style={{ position: "absolute", right: -3, bottom: -3, background: "var(--bg-2)", borderRadius: 3, display: "inline-flex" }}>
          <Icon name="link" size={Math.max(9, size * 0.55)} color="var(--accent)" />
        </span>
      )}
    </span>
  );
}

export const TAG_COLORS = ["", "#e5534b", "#e8913a", "#e2c541", "#3fb27f", "#3d8bfd", "#a371f7", "#db61a2", "#8b949e"];
