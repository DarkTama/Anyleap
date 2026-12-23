import { describe, expect, it } from "vitest";
import { describeGallery, videoThumbnails } from "./galleryState";

describe("describeGallery (mockup section 6)", () => {
  it("says photos are off, and where to turn them on", () => {
    const s = describeGallery({ road: "off", mode: "off" }, 0);
    expect(s).toMatchObject({ kind: "off", title: "Photos are off on this phone" });
    expect(s.kind === "off" && s.hint).toContain("choose what your PCs may see");
  });

  it("names the chosen photos and nothing for all of them", () => {
    expect(describeGallery({ road: "companion", mode: "chosen" }, 24)).toEqual({
      kind: "ready",
      banner: "Showing only the 24 photos and videos chosen on the phone.",
    });
    expect(describeGallery({ road: "companion", mode: "limited" }, 3)).toMatchObject({
      kind: "ready",
    });
    // Until the count over all albums is known, the text has no number.
    expect(describeGallery({ road: "companion", mode: "chosen" }, null)).toEqual({
      kind: "ready",
      banner: "Showing only the photos and videos chosen on the phone.",
    });
    expect(describeGallery({ road: "companion", mode: "all" }, 500)).toEqual({
      kind: "ready",
      banner: null,
    });
  });

  it("keeps the adb road as it is, and shows an empty state with no road", () => {
    expect(describeGallery({ road: "adb", mode: null }, 9)).toEqual({ kind: "ready", banner: null });
    expect(describeGallery({ road: "nothing", mode: null }, 0).kind).toBe("nothing");
  });

  it("asks for video thumbnails only over the Companion", () => {
    expect(videoThumbnails({ road: "companion", mode: "all" })).toBe(true);
    expect(videoThumbnails({ road: "adb", mode: null })).toBe(false);
  });
});
