/** Where the Gallery gets its pictures from, as the PC decides per call. */
export type GalleryRoad = "companion" | "adb" | "off" | "nothing";

/** What the phone lets this PC see; only known on the Companion road. */
export type MediaMode = "off" | "all" | "limited" | "chosen";

export interface GalleryState {
  road: GalleryRoad;
  mode: MediaMode | null;
}

export type GalleryShow =
  | { kind: "ready"; banner: string | null }
  | { kind: "off"; title: string; hint: string }
  | { kind: "nothing"; title: string; hint: string };

/**
 * The states of the Gallery (mockup section 6). `allCount` is how many pictures the phone lets
 * this PC see over all albums, or null while that is not known (then the text has no number).
 */
export function describeGallery(state: GalleryState, allCount: number | null): GalleryShow {
  if (state.road === "off") {
    return {
      kind: "off",
      title: "Photos are off on this phone",
      hint: "On the phone, open AnyLeap, Photos, and choose what your PCs may see.",
    };
  }
  if (state.road === "nothing") {
    return {
      kind: "nothing",
      title: "The phone is not connected",
      hint: "Connect the phone to see its photos and videos.",
    };
  }
  const partial = state.road === "companion" && (state.mode === "limited" || state.mode === "chosen");
  return {
    kind: "ready",
    banner: partial
      ? `Showing only the ${allCount === null ? "" : `${allCount} `}photos and videos chosen on the phone.`
      : null,
  };
}

/** Whether videos get thumbnails: only the Companion road has them. */
export const videoThumbnails = (state: GalleryState) => state.road === "companion";
