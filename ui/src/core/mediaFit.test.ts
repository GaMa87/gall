import { describe, expect, it } from "vitest";
import { DEFAULT_VIDEO_FIT, VIDEO_FIT_LABELS, VIDEO_FIT_MODES, nextVideoFit, normalizeVideoFit, videoFitStyle, type VideoFit } from "./mediaFit";

describe("video preview fit", () => {
  it("keeps the whole frame visible by default", () => {
    expect(DEFAULT_VIDEO_FIT).toBe("contain");
    expect(videoFitStyle("contain")).toEqual({
      position: "absolute", inset: 0, width: "100%", height: "100%", maxWidth: "100%", maxHeight: "100%", objectFit: "contain",
    });
  });

  it("supports explicit crop, width and actual-size choices", () => {
    const expected: Record<Exclude<VideoFit, "contain">, ReturnType<typeof videoFitStyle>> = {
      cover: { position: "absolute", inset: 0, width: "100%", height: "100%", maxWidth: "100%", maxHeight: "100%", objectFit: "cover" },
      width: { width: "100%", height: "auto", maxWidth: "100%", maxHeight: "none", objectFit: "contain" },
      actual: { width: "auto", height: "auto", maxWidth: "none", maxHeight: "none", objectFit: "none" },
    };
    for (const [mode, style] of Object.entries(expected)) {
      expect(videoFitStyle(mode)).toEqual(style);
    }
  });

  it("falls back to the whole-frame default for unknown saved values", () => {
    for (const value of [undefined, null, "", "stretch", 42, {}]) {
      expect(normalizeVideoFit(value)).toBe("contain");
      expect(videoFitStyle(value)).toEqual(videoFitStyle("contain"));
    }
  });

  it("cycles through every fit mode and wraps around", () => {
    expect(VIDEO_FIT_MODES).toEqual(["contain", "cover", "width", "actual"]);
    for (let i = 0; i < VIDEO_FIT_MODES.length; i++) {
      expect(nextVideoFit(VIDEO_FIT_MODES[i])).toBe(VIDEO_FIT_MODES[(i + 1) % VIDEO_FIT_MODES.length]);
      expect(VIDEO_FIT_LABELS[VIDEO_FIT_MODES[i]]).toBeTruthy();
    }
    expect(nextVideoFit(undefined)).toBe("cover");
    expect(nextVideoFit("unknown")).toBe("cover");
  });
});
