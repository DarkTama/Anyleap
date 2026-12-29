/** PC-side picture and recording of a mirror or Flex window that uses the phone helper
 * (SPEC-45 follow-up, QUEUE 19j / 19k). No adb: the window's own frames become the file. */
export const RECORDING_TYPES = [
  "video/webm;codecs=vp9",
  "video/webm;codecs=vp8",
  "video/webm",
];

/** The first recording type this webview can write, or "" when it names none. */
export function pickRecordingMime(
  isSupported?: (type: string) => boolean,
): string {
  const support =
    isSupported ??
    (typeof MediaRecorder !== "undefined" &&
    typeof MediaRecorder.isTypeSupported === "function"
      ? (type: string) => MediaRecorder.isTypeSupported(type)
      : null);
  if (!support) return "";
  for (const type of RECORDING_TYPES) if (support(type)) return type;
  return "";
}

/** The canvas's current picture as PNG bytes. */
export async function canvasPng(canvas: HTMLCanvasElement): Promise<Uint8Array> {
  const blob = await new Promise<Blob>((resolve, reject) => {
    if (typeof canvas.toBlob !== "function") {
      reject(new Error("This PC cannot capture the picture."));
      return;
    }
    canvas.toBlob((result) => {
      if (result) resolve(result);
      else reject(new Error("Could not capture the picture."));
    }, "image/png");
  });
  return new Uint8Array(await blob.arrayBuffer());
}

export interface CanvasRecording {
  /** Stops recording and finishes with the bytes of the file. */
  stop(): Promise<Uint8Array>;
  /** Stops recording and throws the bytes away. */
  cancel(): void;
}

function stopTracks(stream: MediaStream) {
  for (const track of stream.getTracks?.() ?? []) {
    try {
      track.stop();
    } catch {
      // Already stopped.
    }
  }
}

/** Records the canvas's frames as video only (sound waits for SPEC-50). */
export function startCanvasRecording(canvas: HTMLCanvasElement): CanvasRecording {
  if (typeof MediaRecorder !== "function" || typeof canvas.captureStream !== "function") {
    throw new Error("This PC cannot record the picture.");
  }
  const stream = canvas.captureStream(30);
  const mime = pickRecordingMime();
  const recorder = mime ? new MediaRecorder(stream, { mimeType: mime }) : new MediaRecorder(stream);
  const chunks: Uint8Array[] = [];
  const reading: Promise<void>[] = [];
  let ended = false;
  recorder.ondataavailable = (event) => {
    if (!event.data || event.data.size === 0) return;
    reading.push(
      event.data.arrayBuffer().then((buffer) => {
        chunks.push(new Uint8Array(buffer));
      }),
    );
  };
  recorder.start(1000);

  const finish = () => {
    if (ended) return;
    ended = true;
    stopTracks(stream);
  };
  const bytesOf = async () => {
    await Promise.all(reading);
    const length = chunks.reduce((total, chunk) => total + chunk.length, 0);
    const out = new Uint8Array(length);
    let at = 0;
    for (const chunk of chunks) {
      out.set(chunk, at);
      at += chunk.length;
    }
    return out;
  };

  return {
    stop: () =>
      new Promise<Uint8Array>((resolve, reject) => {
        if (ended) {
          reject(new Error("Recording already stopped."));
          return;
        }
        const done = () => {
          finish();
          void bytesOf().then(resolve, reject);
        };
        if (recorder.state === "inactive") {
          done();
          return;
        }
        recorder.onstop = done;
        recorder.onerror = () => {
          finish();
          reject(new Error("Recording failed."));
        };
        recorder.stop();
      }),
    cancel: () => {
      try {
        recorder.onstop = null;
        if (recorder.state !== "inactive") recorder.stop();
      } catch {
        // Nothing more to stop.
      }
      finish();
    },
  };
}
