// Archive names, mirroring crates/gall-core/src/fs/archive.rs (detect / formats).
export type ArchiveFormat = "zip" | "tar" | "tarGz" | "tarXz" | "tarBz2" | "tarZst" | "sevenZ" | "rar" | "iso" | "gz" | "xz" | "bz2" | "zst";

const SUFFIXES: [string, ArchiveFormat][] = [
  [".tar.gz", "tarGz"], [".tgz", "tarGz"], [".tar.xz", "tarXz"], [".txz", "tarXz"],
  [".tar.bz2", "tarBz2"], [".tbz2", "tarBz2"], [".tbz", "tarBz2"], [".tar.zst", "tarZst"], [".tzst", "tarZst"],
  [".tar", "tar"], [".zip", "zip"], [".7z", "sevenZ"], [".cb7", "sevenZ"], [".cbt", "tar"], [".rar", "rar"], [".cbr", "rar"],
  [".iso", "iso"], [".gz", "gz"], [".xz", "xz"], [".bz2", "bz2"], [".zst", "zst"],
];

/** Zip archives under another name: packages, office documents, e-books. */
const ZIP_CONTAINERS = new Set([
  "jar", "war", "ear", "apk", "aar", "ipa", "whl", "egg", "nupkg", "vsix", "xpi", "appx", "msix", "cbz", "epub",
  "docx", "docm", "xlsx", "xlsm", "pptx", "pptm", "odt", "ods", "odp", "odg", "kmz", "3mf", "xps", "oxps",
]);

/** Containers whose own program Enter starts (documents, e-books, comics); Gall browses
 *  them from the menu ("Browse contents"). Mirrors DOCUMENT_CONTAINERS in archive.rs. */
const DOCUMENT_CONTAINERS = new Set([
  "cbz", "cbr", "cb7", "cbt", "epub", "docx", "docm", "xlsx", "xlsm", "pptx", "pptm", "odt", "ods", "odp", "odg",
  "kmz", "3mf", "xps", "oxps",
]);

function extOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function isDocumentContainer(name: string): boolean {
  return DOCUMENT_CONTAINERS.has(extOf(name));
}

/** Formats Gall can create, in menu order, with their extension. */
export const CREATE_FORMATS: [ArchiveFormat, string][] = [["zip", ".zip"], ["tarGz", ".tar.gz"], ["sevenZ", ".7z"]];

/** The archive format and the name without its archive extension, or null. */
export function archiveInfo(name: string): { format: ArchiveFormat; stem: string } | null {
  const lower = name.toLowerCase();
  for (const [suf, format] of SUFFIXES) {
    if (lower.length > suf.length && lower.endsWith(suf)) return { format, stem: name.slice(0, name.length - suf.length) };
  }
  const ext = extOf(name);
  if (ZIP_CONTAINERS.has(ext)) return { format: "zip", stem: name.slice(0, name.length - ext.length - 1) };
  return null;
}

/** Archives Enter opens as folders (single-file .gz/.xz/… hold one stream, not a tree). */
export function isBrowsableArchive(name: string): boolean {
  const f = archiveInfo(name)?.format;
  return !!f && f !== "gz" && f !== "xz" && f !== "bz2" && f !== "zst";
}

/** Archives Enter opens as folders: browsable, and not a document whose own program is wanted. */
export function opensAsFolder(name: string): boolean {
  return isBrowsableArchive(name) && !isDocumentContainer(name);
}

/** An archive on the web Gall can browse: an http(s) address whose file name is one. */
export function isArchiveUrl(text: string): boolean {
  const t = text.trim();
  if (!/^https?:\/\/[^/\s]+\/\S+$/i.test(t)) return false;
  const path = t.replace(/[?#].*$/, "").replace(/\/+$/, "");
  let last = path.slice(path.lastIndexOf("/") + 1);
  try {
    last = decodeURIComponent(last);
  } catch {
    return false;
  }
  return isBrowsableArchive(last);
}

/** The archive a path lies in (`C:\a\photos.zip\2024` → `C:\a\photos.zip`), or null.
 *  By name: a real folder called "x.zip" would count too, which is rare. The archive
 *  file's own path counts as inside (its top level). */
export function archiveOf(path: string): string | null {
  const parts = path.split(/[\\/]/);
  let acc = "";
  for (let i = 0; i < parts.length; i++) {
    acc = i === 0 ? parts[0] : acc + (path[acc.length] ?? "/") + parts[i];
    if (i > 0 && isBrowsableArchive(parts[i])) return acc;
  }
  return null;
}

/** Format to create for a typed file name (by its extension), or null if it isn't one Gall writes. */
export function createFormatFor(name: string): ArchiveFormat | null {
  if (ZIP_CONTAINERS.has(extOf(name))) return null; // "report.docx" is not a request for a zip
  const f = archiveInfo(name)?.format;
  return f && CREATE_FORMATS.some(([c]) => c === f) ? f : null;
}

/** Base name for a new archive: the item's name (files lose their extension), or the folder name for several. */
export function archiveBaseName(items: { name: string; isDir: boolean }[], folderName: string): string {
  if (items.length !== 1) return folderName || "Archive";
  const { name, isDir } = items[0];
  if (isDir) return name;
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : name;
}
