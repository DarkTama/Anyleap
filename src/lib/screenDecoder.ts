/**
 * Feeds the phone's screen stream (SPEC-43) into the window's decoder and says how far the
 * decoder has taken it. That report is what the phone paces itself by: whatever is taken off
 * the queue, or thrown away here, has to be reported, or the phone waits for it for ever.
 */
export interface ScreenDecoderStats {
  decoded: number;
  dropped: number;
  maxQueue: number;
  avgDecodeMs: number;
  maxDecodeMs: number;
  avgDrawMs: number;
  maxDrawMs: number;
}

interface Deps {
  Decoder: typeof VideoDecoder;
  /** Draws at once; the frame is closed when this returns. */
  draw(frame: VideoFrame): void;
  taken(ptsUs: number): void;
  /** Optional periodic decode/draw timings (counts and milliseconds only). */
  onStats?(stats: ScreenDecoderStats): void;
}

/** Bits of the first word of a packet's `pts_flags`. */
const CONFIG = 0x4000_0000;
const KEY = 0x2000_0000;
const PTS_HIGH = 0x1fff_ffff;
const REPORT_EVERY_MS = 100;
const STATS_EVERY_MS = 2000;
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
  private readonly statsOn: boolean;
  /** When each chunk of the active decoder was handed to it, oldest first. */
  private decodeStarts: number[] | null = null;
  private statsAt = 0;
  private winDecoded = 0;
  private winDropped = 0;
  private winMaxQueue = 0;
  private decodeSum = 0;
  private decodeMax = 0;
  private drawSum = 0;
  private drawMax = 0;

  constructor(private readonly deps: Deps) {
    this.statsOn = deps.onStats !== undefined;
    this.statsAt = this.statsOn ? performance.now() : 0;
  }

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
        if (this.statsOn) this.winDropped += 1;
        this.drop();
        if (!key) {
          if (this.statsOn) this.maybeReportStats();
          return this.report(pts);
        }
        decoder = this.open();
      }
      let chunk = data;
      if (key) {
        chunk = new Uint8Array(this.config.length + data.length);
        chunk.set(this.config);
        chunk.set(data, this.config.length);
      }
      const chunkObj = new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: pts, data: chunk });
      if (this.statsOn) {
        const started = performance.now();
        decoder.decode(chunkObj);
        this.decodeStarts?.push(started);
        this.winMaxQueue = Math.max(this.winMaxQueue, decoder.decodeQueueSize);
      } else {
        decoder.decode(chunkObj);
      }
      this.queued.push(pts);
      this.needKey = false;
      if (this.statsOn) this.maybeReportStats();
    } catch {
      if (this.statsOn) this.winDropped += 1;
      this.drop();
      this.report(pts);
      if (this.statsOn) this.maybeReportStats();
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
    const starts: number[] = [];
    this.decodeStarts = starts;
    const decoder: VideoDecoder = new this.deps.Decoder({
      output: (frame) => {
        const outAt = this.statsOn ? performance.now() : 0;
        try {
          if (this.statsOn) {
            const started = starts.shift();
            const drawStart = performance.now();
            this.deps.draw(frame);
            const drawEnd = performance.now();
            this.recordDecoded(started === undefined ? 0 : outAt - started, drawEnd - drawStart);
          } else {
            this.deps.draw(frame);
          }
        } finally {
          frame.close();
        }
        if (this.statsOn) this.maybeReportStats();
      },
      error: () => {
        if (this.decoder !== decoder) return;
        this.decoder = null;
        this.needKey = true;
        starts.length = 0;
        if (this.decodeStarts === starts) this.decodeStarts = null;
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
    this.decodeStarts = null;
    const last = this.queued[this.queued.length - 1];
    this.queued = [];
    if (decoder && decoder.state !== "closed") decoder.close();
    if (last !== undefined) this.report(last);
  }

  private recordDecoded(decodeMs: number, drawMs: number) {
    this.winDecoded += 1;
    this.decodeSum += decodeMs;
    this.decodeMax = Math.max(this.decodeMax, decodeMs);
    this.drawSum += drawMs;
    this.drawMax = Math.max(this.drawMax, drawMs);
  }

  private maybeReportStats() {
    if (!this.statsOn) return;
    const now = performance.now();
    if (now - this.statsAt < STATS_EVERY_MS) return;
    this.statsAt = now;
    const decoded = this.winDecoded;
    const dropped = this.winDropped;
    const maxQueue = this.winMaxQueue;
    const avgDecodeMs = decoded > 0 ? Math.round(this.decodeSum / decoded) : 0;
    const maxDecodeMs = Math.round(this.decodeMax);
    const avgDrawMs = decoded > 0 ? Math.round(this.drawSum / decoded) : 0;
    const maxDrawMs = Math.round(this.drawMax);
    this.winDecoded = 0;
    this.winDropped = 0;
    this.winMaxQueue = 0;
    this.decodeSum = 0;
    this.decodeMax = 0;
    this.drawSum = 0;
    this.drawMax = 0;
    if (decoded === 0 && dropped === 0) return;
    this.deps.onStats?.({ decoded, dropped, maxQueue, avgDecodeMs, maxDecodeMs, avgDrawMs, maxDrawMs });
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
