import { afterEach, describe, expect, it, vi } from "vitest";
import { canvasPng, pickRecordingMime, RECORDING_TYPES, startCanvasRecording } from "./screenCapture";

describe("picking a recording type", () => {
  it("takes the first supported type in order, and nothing when none is named", () => {
    expect(pickRecordingMime((t) => t === "video/webm")).toBe("video/webm");
    expect(pickRecordingMime((t) => t.includes("vp8"))).toBe("video/webm;codecs=vp8");
    expect(pickRecordingMime(() => false)).toBe("");
    expect(RECORDING_TYPES[0]).toBe("video/webm;codecs=vp9");
  });
});

describe("capturing the canvas on this PC", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("returns the PNG bytes of the current picture", async () => {
    const canvas = document.createElement("canvas");
    Object.defineProperty(canvas, "toBlob", {
      configurable: true,
      value: (done: BlobCallback) =>
        done({ arrayBuffer: async () => new Uint8Array([137, 80, 78, 71]).buffer } as Blob),
    });
    expect([...(await canvasPng(canvas))]).toEqual([137, 80, 78, 71]);
  });

  it("says so when the webview cannot capture a picture", async () => {
    const canvas = document.createElement("canvas");
    Object.defineProperty(canvas, "toBlob", { configurable: true, value: undefined });
    await expect(canvasPng(canvas)).rejects.toThrow("This PC cannot capture the picture.");
  });

  it("records canvas frames into WebM bytes and stops the stream", async () => {
    const stopTrack = vi.fn();
    const recorders: FakeRecorder[] = [];
    class FakeRecorder {
      static isTypeSupported = (t: string) => t === "video/webm;codecs=vp8";
      state = "inactive";
      ondataavailable: ((e: { data: Blob }) => void) | null = null;
      onstop: (() => void) | null = null;
      onerror: (() => void) | null = null;
      constructor(readonly stream: unknown, readonly options?: unknown) {
        recorders.push(this);
      }
      start() {
        this.state = "recording";
      }
      stop() {
        this.state = "inactive";
        this.ondataavailable?.({
          data: { size: 3, arrayBuffer: async () => new Uint8Array([1, 2, 3]).buffer } as Blob,
        });
        this.onstop?.();
      }
    }
    vi.stubGlobal("MediaRecorder", FakeRecorder);
    const canvas = document.createElement("canvas");
    Object.defineProperty(canvas, "captureStream", {
      configurable: true,
      value: () => ({ getTracks: () => [{ stop: stopTrack }] }),
    });
    const recording = startCanvasRecording(canvas);
    expect(recorders).toHaveLength(1);
    expect(recorders[0].state).toBe("recording");
    expect(recorders[0].options).toEqual({ mimeType: "video/webm;codecs=vp8" });
    expect([...(await recording.stop())]).toEqual([1, 2, 3]);
    expect(stopTrack).toHaveBeenCalled();
    await expect(recording.stop()).rejects.toThrow("Recording already stopped.");
  });
});
