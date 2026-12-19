// UI line icons (24×24 grid, stroke based) are Lucide icons (ISC, https://lucide.dev, licence in
// public/icons/lucide/LICENSE), each turned into one path; the few Lucide lacks (pane layouts, pair
// modes, crumbs) are drawn on the same grid, with its 2-unit corners. File/folder icons come
// from the Catppuccin icon theme (MIT), see core/fileIcons.ts and public/icons/catppuccin/LICENSE.
import { useEffect, useState, useSyncExternalStore, useId, type CSSProperties, type ReactNode } from "react";
import { fileIconId, folderEmblem, folderIconId, iconUrl, isPlainFolder, type FolderEmblem } from "../core/fileIcons";
import { emblemPlacement, folderGeometry } from "../core/folderGlyph";
import { useStore } from "../state/store";
import { api } from "../api/ipc";
import { isAppBundle } from "../core/appBundle";

const P: Record<string, string> = {
  folder: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
  file: "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z M14 2v5a1 1 0 0 0 1 1h5",
  image: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z M7 9a2 2 0 1 0 4 0a2 2 0 1 0 -4 0 M21 15l-3.086-3.086a2 2 0 0 0-2.828 0L6 21",
  video: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z M7 3v18 M3 7.5h4 M3 12h18 M3 16.5h4 M17 3v18 M17 7.5h4 M17 16.5h4",
  model: "M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z M3.3 7l8.7 5 8.7-5 M12 22V12",
  audio: "M21 16V3a1 1 0 0 0-1.28-.96l-10 2.917a1 1 0 0 0-.72.96V19 M15 16a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M3 19a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
  pdf: "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z M14 2v5a1 1 0 0 0 1 1h5 M10 9H8 M16 13H8 M16 17H8",
  text: "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z M14 2v5a1 1 0 0 0 1 1h5 M11 18h2 M12 12v6 M9 13v-.5a.5.5 0 0 1 .5-.5h5a.5.5 0 0 1 .5.5v.5",
  code: "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z M14 2v5a1 1 0 0 0 1 1h5 M10 12.5 8 15l2 2.5 M14 12.5l2 2.5-2 2.5",
  archive: "M13.659 22H18a2 2 0 0 0 2-2V8a2.4 2.4 0 0 0-.706-1.706l-3.588-3.588A2.4 2.4 0 0 0 14 2H6a2 2 0 0 0-2 2v11.5 M14 2v5a1 1 0 0 0 1 1h5 M8 12v-1 M8 18v-2 M8 7V6 M6 20a2 2 0 1 0 4 0a2 2 0 1 0 -4 0",
  extract: "M12 22v-9 M15.17 2.21a1.67 1.67 0 0 1 1.63 0L21 4.57a1.93 1.93 0 0 1 0 3.36L8.82 14.79a1.66 1.66 0 0 1-1.64 0L3 12.43a1.93 1.93 0 0 1 0-3.36z M20 13v3.87a2.06 2.06 0 0 1-1.11 1.83l-6 3.08a1.93 1.93 0 0 1-1.78 0l-6-3.08A2.06 2.06 0 0 1 4 16.87V13 M21 12.43a1.93 1.93 0 0 0 0-3.36L8.83 2.2a1.64 1.64 0 0 0-1.63 0L3 4.57a1.93 1.93 0 0 0 0 3.36l12.18 6.86a1.64 1.64 0 0 0 1.63 0z",
  note: "M21 9a2.4 2.4 0 0 0-.706-1.706l-3.588-3.588A2.4 2.4 0 0 0 15 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2z M15 3v5a1 1 0 0 0 1 1h5",
  link: "M11 6l1.5-1.5a5 5 0 0 1 8.415 3.51A5 5 0 0 1 19.5 11.5L18 13 M13 18l-1.5 1.5a5 5 0 0 1-8.415-3.51A5 5 0 0 1 4.5 12.5L6 11 M9 15l6-6",
  drive: "M10 16h.01 M2.212 11.577a2 2 0 0 0-.212.896V18a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-5.527a2 2 0 0 0-.212-.896L18.55 5.11A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z M21.946 12.013H2.054 M6 16h.01",
  home: "M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8 M3 10a2 2 0 0 1 .709-1.528l7-6a2 2 0 0 1 2.582 0l7 6A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  trash: "M10 11v6 M14 11v6 M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6 M3 6h18 M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
  settings: "M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915 M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
  info: "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0 M12 16v-4 M12 8h.01",
  layoutStd: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z M12 3v18",
  layoutCols: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z M3 12h18",
  layoutClassic: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z M3 9h18",
  search: "M21 21l-4.34-4.34 M3 11a8 8 0 1 0 16 0a8 8 0 1 0 -16 0",
  // Lucide "text-search": the rows of this folder under a lens, apart from the plain lens of global search.
  filterList: "M21 5H3 M10 12H3 M10 19H3 M14 15a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M21 19l-1.9-1.9",
  wand: "M21.64 3.64l-1.28-1.28a1.21 1.21 0 0 0-1.72 0L2.36 18.64a1.21 1.21 0 0 0 0 1.72l1.28 1.28a1.2 1.2 0 0 0 1.72 0L21.64 5.36a1.2 1.2 0 0 0 0-1.72 M14 7l3 3 M5 6v4 M19 14v4 M10 2v2 M7 8H3 M21 16h-4 M11 3H9",
  window: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2z M14 4v4 M18 4v4 M2 8h20",
  phone: "M8 2h8a2 2 0 0 1 2 2v16a2 2 0 0 1 -2 2h-8a2 2 0 0 1 -2 -2v-16a2 2 0 0 1 2 -2z M12 18h.01",
  wifi: "M12 20h.01 M2 8.82a15 15 0 0 1 20 0 M5 12.859a10 10 0 0 1 14 0 M8.5 16.429a5 5 0 0 1 7 0",
  bluetooth: "M7 7l10 10-5 5V2l5 5L7 17",
  plus: "M5 12h14 M12 5v14",
  close: "M18 6 6 18 M6 6l12 12",
  chevronRight: "M9 18l6-6-6-6",
  chevronDown: "M6 9l6 6 6-6",
  chevronUp: "M18 15l-6-6-6 6",
  chevronLeft: "M15 18l-6-6 6-6",
  up: "M5 12l7-7 7 7 M12 19V5",
  back: "M12 19l-7-7 7-7 M19 12H5",
  forward: "M5 12h14 M12 5l7 7-7 7",
  // Live Tab Pair modes: Linked reuses the chain ("link"); Tandem is two people walking the same way;
  // Flow is a folder passing items to the other folder along an arc. Solid strokes only: dashes vanish at 14 px.
  pairTandem: "M9.5 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0 M3 14.5a4 4 0 0 1 8 0 M19.5 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0 M13 14.5a4 4 0 0 1 8 0 M3 19.5h17 M17 16.5l3 3-3 3",
  flowRight: "M2 21v-7h3l1.5 1.5H10V21z M14 21v-7h3l1.5 1.5H22V21z M6 10.5C8 5 16 5 18 10.5 M15.4 9L18 10.5L19 7.7",
  flowLeft: "M22 21v-7h-3l-1.5 1.5H14V21z M10 21v-7H7l-1.5 1.5H2V21z M18 10.5C16 5 8 5 6 10.5 M8.6 9L6 10.5L5 7.7",
  swap: "M8 3 4 7l4 4 M4 7h16 M16 21l4-4-4-4 M20 17H4",
  sort: "M3 16l4 4 4-4 M7 20V4 M21 8l-4-4-4 4 M17 4v16",
  view: "M4 3h5a1 1 0 0 1 1 1v5a1 1 0 0 1 -1 1h-5a1 1 0 0 1 -1 -1v-5a1 1 0 0 1 1 -1z M15 3h5a1 1 0 0 1 1 1v5a1 1 0 0 1 -1 1h-5a1 1 0 0 1 -1 -1v-5a1 1 0 0 1 1 -1z M15 14h5a1 1 0 0 1 1 1v5a1 1 0 0 1 -1 1h-5a1 1 0 0 1 -1 -1v-5a1 1 0 0 1 1 -1z M4 14h5a1 1 0 0 1 1 1v5a1 1 0 0 1 -1 1h-5a1 1 0 0 1 -1 -1v-5a1 1 0 0 1 1 -1z",
  list: "M3 5h.01 M3 12h.01 M3 19h.01 M8 5h13 M8 12h13 M8 19h13",
  paste: "M12 14h8 M16 4h2a2 2 0 0 1 2 2v2.37 M17 17l3-3-3-3 M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-.37 M9 2h6a1 1 0 0 1 1 1v2a1 1 0 0 1 -1 1h-6a1 1 0 0 1 -1 -1v-2a1 1 0 0 1 1 -1z",
  more: "M11 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0 M18 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0 M4 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0",
  eject: "M4 13a1 1 0 0 1-.72-1.695l7.257-7.668a2 2 0 0 1 2.926 0l7.256 7.668A1 1 0 0 1 20 13z M4 17h16a1 1 0 0 1 1 1v2a1 1 0 0 1 -1 1h-16a1 1 0 0 1 -1 -1v-2a1 1 0 0 1 1 -1z",
  lock: "M5 11h14a2 2 0 0 1 2 2v7a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-7a2 2 0 0 1 2 -2z M7 11V7a5 5 0 0 1 10 0v4",
  down: "M12 5v14 M19 12l-7 7-7-7",
  download: "M12 15V3 M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4 M7 10l5 5 5-5",
  refresh: "M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8 M21 3v5h-5",
  compare: "M2 6a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M12 6h5a2 2 0 0 1 2 2v7 M15 9l-3-3 3-3 M16 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M12 18H7a2 2 0 0 1-2-2V9 M9 15l3 3-3 3",
  activity: "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2",
  star: "M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.12 2.12 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.12 2.12 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.12 2.12 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.12 2.12 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.12 2.12 0 0 0 1.597-1.16z",
  history: "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8 M3 3v5h5 M12 7v5l4 2",
  terminal: "M7 11l2-2-2-2 M11 13h4 M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z",
  open: "M15 3h6v6 M10 14 21 3 M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6",
  columns: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z M9 3v18 M15 3v18",
  crumbs: "M3 12h4 M10 12h4 M17 12h4 M6 9l2 3-2 3 M13 9l2 3-2 3",
  foldersTop: "M3 6a1 1 0 0 1 1-1h3l1 1h5a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z M17 7v12 M14 16l3 3 3-3 M4 15h7 M4 19h7",
  copy: "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2z M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
  cut: "M3 6a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M8.12 8.12 12 12 M20 4 8.12 15.88 M3 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M14.8 14.8 20 20",
  rename: "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z M15 5l4 4",
  tag: "M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z M7 7.5a0.5 0.5 0 1 0 1 0a0.5 0.5 0 1 0 -1 0",
  newFile: "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z M14 2v5a1 1 0 0 0 1 1h5 M9 15h6 M12 18v-6",
  newFolder: "M12 10v6 M9 13h6 M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
  check: "M20 6 9 17l-5-5",
  locate: "M20 10c0 4.993-5.539 10.193-7.399 11.799a1 1 0 0 1-1.202 0C9.539 20.193 4 14.993 4 10a8 8 0 0 1 16 0 M9 10a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
  play: "M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z",
  fit: "M8 3H5a2 2 0 0 0-2 2v3 M21 8V5a2 2 0 0 0-2-2h-3 M3 16v3a2 2 0 0 0 2 2h3 M16 21h3a2 2 0 0 0 2-2v-3",
  sidebar: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z M9 3v18",
  gitBranch: "M15 6a9 9 0 0 0-9 9V3 M15 6a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M3 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
  gitCommit: "M12 3v6 M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M12 15v6",
  undo: "M9 14 4 9l5-5 M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5 5.5 5.5 0 0 1-5.5 5.5H11",
  pane: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z M15 3v18 M15 12h6",
  error: "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0 M15 9l-6 6 M9 9l6 6",
  alert: "M21.73 18l-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3 M12 9v4 M12 17h.01",
  cloud: "M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9",
  bell: "M10.268 21a2 2 0 0 0 3.464 0 M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326",
  eye: "M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0 M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
  eyeOff: "M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.8 10.8 0 0 1-1.444 2.49 M14.084 14.158a3 3 0 0 1-4.242-4.242 M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143 M2 2l20 20",
  paneLeft: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M12 4v16 M6 8h3 M6 12h3 M6 16h3",
  paneRight: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M12 4v16 M15 8h3 M15 12h3 M15 16h3",
  paneBoth: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M12 4v16 M6 9h3 M6 15h3 M15 9h3 M15 15h3",
  paneTop: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M2 12h20 M7 8h10",
  paneBottom: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M2 12h20 M7 16h10",
  paneBothV: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M2 12h20 M7 8h10 M7 16h10",
};

export function Icon({ name, size = 16, color, style, title }: { name: string; size?: number; color?: string; style?: CSSProperties; title?: string }) {
  const d = P[name] ?? P.file;
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke={color ?? "currentColor"} strokeWidth={1.75}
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

// The open folder (current folder in a tree), on the 16-unit grid: the back of the closed folder
// and a front tipped forwards.
const FOLDER_BACK = "M1 4A2 2 0 0 1 3 2h3.2l2 2H13a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2z";
const FOLDER_FRONT_OPEN = "M3.3 6.5h11.3a.8.8 0 0 1 .77 1.02L13.9 12.9a1.5 1.5 0 0 1-1.44 1.1H2.1a.8.8 0 0 1-.78-.98l1.2-5.9a.8.8 0 0 1 .78-.62z";

/** A filled folder in `color` (default: the theme's folder colour): a darker back with the tab and a
 *  front that lightens towards the top. A special folder (src, .git, …) has the glyph of its Catppuccin
 *  icon pressed into the front in a darker shade of the same colour. Drawn in whole device pixels (see
 *  core/folderGlyph.ts): scaled from a 16-unit viewBox at 125 % or 150 % every edge sat on a fraction
 *  of a pixel and the icon was soft. */
export function FolderGlyph({ size, color, url, emblem, open = false }: { size: number; color?: string; url: string; emblem: boolean; open?: boolean }) {
  const [glyph, setGlyph] = useState<FolderEmblem | null>(null);
  const shade = useId();
  useEffect(() => {
    let live = true;
    if (emblem) folderEmblem(url).then((m) => live && setGlyph(m));
    else setGlyph(null);
    return () => { live = false; };
  }, [url, emblem]);
  const c = color ?? "var(--folder)";
  // The list re-renders (new icon size) when the display scale changes, so reading it here is enough.
  const dpr = window.devicePixelRatio || 1;
  const g = folderGeometry(Math.round(size * dpr));
  const place = glyph ? emblemPlacement(g, glyph.box) : null;
  const style = { "--fc": c, "--fe-stroke": place ? `${place.stroke}px` : undefined } as CSSProperties;
  return (
    <svg className="ficon-folder" data-tint={color} width={size} height={size} viewBox={`0 0 ${g.size} ${g.size}`} aria-hidden style={style}>
      <defs>
        <linearGradient id={shade} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="var(--folder-front-top)" />
          <stop offset="1" stopColor="var(--fc)" />
        </linearGradient>
      </defs>
      {open ? (
        <g transform={`scale(${g.size / 16})`}>
          <path className="fb" d={FOLDER_BACK} />
          <path className="ff" d={FOLDER_FRONT_OPEN} fill={`url(#${shade})`} />
        </g>
      ) : (
        <>
          <path className="fb" d={g.back} />
          <path className="ff" d={g.front} fill={`url(#${shade})`} />
          <path className="fl" d={`M${g.line.x1} ${g.line.y}H${g.line.x2}`} shapeRendering="crispEdges" />
        </>
      )}
      {glyph && place && !open && (
        <g data-emblem transform={place.transform} dangerouslySetInnerHTML={{ __html: glyph.markup }} />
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
  // The link badge sits on whole device pixels, so it stays sharp at 125 % and 150 % as well.
  const dpr = window.devicePixelRatio || 1;
  const badge = Math.round(Math.max(9, size * 0.55) * dpr) / dpr;
  const inset = -Math.round(3 * dpr) / dpr;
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
        <span style={{ position: "absolute", right: inset, bottom: inset, background: "var(--bg-2)", borderRadius: 3, display: "inline-flex" }}>
          <Icon name="link" size={badge} color="var(--accent)" />
        </span>
      )}
    </span>
  );
}

export const TAG_COLORS = ["", "#e5534b", "#e8913a", "#e2c541", "#3fb27f", "#3d8bfd", "#a371f7", "#db61a2", "#8b949e"];
