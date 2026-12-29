/**
 * Feeds the phone's screen stream (SPEC-43) into the window's decoder and says how far the
 * decoder has taken it. That report is what the phone paces itself by: whatever is taken off
 * the queue, or thrown away here, has to be reported, or the phone waits for it for ever.
 */
interface Deps {
  Decoder: typeof VideoDecoder;
  /** Draws at once; the frame is closed when this returns. */
  draw(frame: VideoFrame): void;
  taken(ptsUs: number): void;
}

/** Bits of the first word of a packet's `pts_flags`. */
const CONFIG = 0x4000_0000;
const KEY = 0x2000_0000;
const PTS_HIGH = 0x1fff_ffff;
const REPORT_EVERY_MS = 100;
/** How many chunks the decoder may hold before a stream waits for its next key frame: at sixty
 * frames a second the wait in the decoder stays below about 130 ms. */
const MAX_QUEUE = 8;

/** `avc1.PPCCLL` of the first sequence parameter set in Annex-B data. */
function codecOf(data: Uint8Array): string | null {
  for (let i = 0; i + 6 < data.length; i++) {
    if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1 && (data[i + 3] & 0x1f) === 7) {
      return `avc1.${[...data.subarray(i + 4, i + 7)].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
    }
  }
  return null;
}

export class ScreenDecoder {
  private decoder: VideoDecoder | null = null;
  private codec: string | null = null;
  private config: Uint8Array | null = null;
  private needKey = true;
  /** The pictures the decoder has not yet taken off its queue, oldest first. */
  private queued: number[] = [];
  private newest = 0;
  private reportedAt = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly deps: Deps) {}

  push(packet: ArrayBuffer): void {
    const head = new DataView(packet);
    const high = head.getUint32(0);
    const data = new Uint8Array(packet, 8);
    if (high & CONFIG) return this.configure(data);
    const pts = (high & PTS_HIGH) * 2 ** 32 + head.getUint32(4);
    const key = (high & KEY) !== 0;
    if (!this.codec || !this.config || (this.needKey && !key)) return this.report(pts);
    try {
      let decoder = this.decoder ?? this.open();
      if (decoder.decodeQueueSize >= MAX_QUEUE) {
        // Behind: what waits in the decoder is old before it is shown. Let it go and go on at
        // the next key frame; this picture counts as taken.
        this.drop();
        if (!key) return this.report(pts);
        decoder = this.open();
      }
      let chunk = data;
      if (key) {
        chunk = new Uint8Array(this.config.length + data.length);
        chunk.set(this.config);
        chunk.set(data, this.config.length);
      }
      decoder.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: pts, data: chunk }));
      this.queued.push(pts);
      this.needKey = false;
    } catch {
      this.drop();
      this.report(pts);
    }
  }

  close(): void {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.queued = [];
    this.drop();
  }

  private configure(data: Uint8Array) {
    const codec = codecOf(data);
    if (!codec) return;
    this.codec = codec;
    this.config = data.slice();
    this.needKey = true;
    try {
      if (this.decoder) this.decoder.configure({ codec, optimizeForLatency: true });
    } catch {
      this.drop();
    }
  }

  private open(): VideoDecoder {
    const decoder: VideoDecoder = new this.deps.Decoder({
      output: (frame) => {
        try {
          this.deps.draw(frame);
        } finally {
          frame.close();
        }
      },
      error: () => {
        if (this.decoder !== decoder) return;
        this.decoder = null;
        this.needKey = true;
        // What the dead decoder held will never leave its queue.
        const last = this.queued[this.queued.length - 1];
        this.queued = [];
        if (last !== undefined) this.report(last);
      },
    });
    decoder.ondequeue = () => {
      let pts: number | undefined;
      while (this.queued.length > decoder.decodeQueueSize) pts = this.queued.shift();
      if (pts !== undefined) this.report(pts);
    };
    decoder.configure({ codec: this.codec!, optimizeForLatency: true });
    this.decoder = decoder;
    return decoder;
  }

  /** Lets go of the decoder; the next key frame opens a new one. */
  private drop() {
    const decoder = this.decoder;
    this.decoder = null;
    this.needKey = true;
    const last = this.queued[this.queued.length - 1];
    this.queued = [];
    if (decoder && decoder.state !== "closed") decoder.close();
    if (last !== undefined) this.report(last);
  }

  /** At most every 100 ms, the last one never lost. */
  private report(pts: number) {
    this.newest = pts;
    const wait = REPORT_EVERY_MS - (Date.now() - this.reportedAt);
    // A hidden window's timers run late, so a due report does not wait for one.
    if (wait <= 0) this.flush();
    else this.timer ??= setTimeout(() => this.flush(), wait);
  }

  private flush() {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.reportedAt = Date.now();
    this.deps.taken(this.newest);
  }
}
