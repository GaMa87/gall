// Pure helpers for fitting video frames, canvases and posters into the preview pane.
// The default keeps the whole frame visible: a tall video must not be cut off by height.

export type VideoFit = "contain" | "cover" | "width" | "actual";
export const DEFAULT_VIDEO_FIT: VideoFit = "contain";

/** Order used by the fit button in the player controls. */
export const VIDEO_FIT_MODES: readonly VideoFit[] = ["contain", "cover", "width", "actual"];

/** English keys of the existing translated settings labels. */
export const VIDEO_FIT_LABELS: Record<VideoFit, string> = {
  contain: "Fit whole frame",
  cover: "Fill pane (crop)",
  width: "Fit width",
  actual: "Actual size (1:1)",
};

export interface VideoFitStyle {
  position?: "absolute";
  inset?: number;
  width: string;
  height: string;
  maxWidth: string;
  maxHeight: string;
  objectFit: "contain" | "cover" | "none";
}

/** Guards values read from an older settings file or an unknown source. */
export function normalizeVideoFit(value: unknown): VideoFit {
  return value === "cover" || value === "width" || value === "actual" ? value : DEFAULT_VIDEO_FIT;
}

/** Cycles to the next fit mode; used by the button beside the playback controls. */
export function nextVideoFit(value: unknown): VideoFit {
  const i = VIDEO_FIT_MODES.indexOf(normalizeVideoFit(value));
  return VIDEO_FIT_MODES[(i + 1) % VIDEO_FIT_MODES.length];
}

/** CSS applied to `<video>`, the FFmpeg `<canvas>` and preview posters. */
export function videoFitStyle(value: unknown): VideoFitStyle {
  switch (normalizeVideoFit(value)) {
    case "cover":
      return { position: "absolute", inset: 0, width: "100%", height: "100%", maxWidth: "100%", maxHeight: "100%", objectFit: "cover" };
    case "width":
      return { width: "100%", height: "auto", maxWidth: "100%", maxHeight: "none", objectFit: "contain" };
    case "actual":
      return { width: "auto", height: "auto", maxWidth: "none", maxHeight: "none", objectFit: "none" };
    case "contain":
    default:
      // Fill the stage box and let object-fit letterbox the frame. Absolute positioning gives
      // the element a definite size; percentage max-height inside a flex item can stay
      // unresolved and then the frame overflows and is clipped.
      return { position: "absolute", inset: 0, width: "100%", height: "100%", maxWidth: "100%", maxHeight: "100%", objectFit: "contain" };
  }
}
