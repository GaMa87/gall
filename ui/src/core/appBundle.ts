// macOS application bundles: folders on disk that Finder shows and opens as one
// application (Show package contents goes inside).

/** A `.app` folder on macOS. */
export function isAppBundle(entry: { name?: string; isDir?: boolean }, platform: string | undefined): boolean {
  return platform === "macos" && !!entry.isDir && !!entry.name && /\.app$/i.test(entry.name) && entry.name.length > 4;
}

/** The name to show: Finder hides the `.app` of an application bundle. */
export function displayName(entry: { name: string; isDir?: boolean }, platform: string | undefined): string {
  return isAppBundle(entry, platform) ? entry.name.slice(0, -4) : entry.name;
}
