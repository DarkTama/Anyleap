import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ScreenDecoder } from "./screenDecoder";

const CONFIG = 1n << 62n;
const KEY = 1n << 61n;
// Start code, a parameter set (type 7, High profile 4.0), then another unit.
const SPS = [0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0xac, 0, 0, 0, 1, 0x68, 0xee];

function packet(flags: bigint, pts: number, payload: number[]): ArrayBuffer {
  const out = new Uint8Array(8 + payload.length);
  new DataView(out.buffer).setBigUint64(0, flags | BigInt(pts));
  out.set(payload, 8);
  return out.buffer;
}
const config = (sps = SPS) => packet(CONFIG, 0, sps);
const key = (pts: number) => packet(KEY, pts, [9, pts % 256]);
const delta = (pts: number) => packet(0n, pts, [8, pts % 256]);

/** As strict as the real one: closed after an error, a key frame first after `configure`. */
class FakeDecoder {
  static all: FakeDecoder[] = [];
  state = "unconfigured";
  codecs: string[] = [];
  chunks: { type: string; timestamp: number; data: number[] }[] = [];
  decodeQueueSize = 0;
  ondequeue: (() => void) | null = null;
  private needKey = true;
  constructor(readonly init: { output: (f: unknown) => void; error: (e: Error) => void }) {
    FakeDecoder.all.push(this);
  }
  configure(c: { codec: string }) {
    if (this.state === "closed") throw new Error("closed");
    this.state = "configured";
    this.needKey = true;
    this.codecs.push(c.codec);
  }
  decode(chunk: { type: string; timestamp: number; data: Uint8Array }) {
    if (this.state !== "configured") throw new Error(this.state);
    if (this.needKey && chunk.type !== "key") throw new Error("a key frame is required");
    this.needKey = false;
    this.chunks.push({ type: chunk.type, timestamp: chunk.timestamp, data: [...chunk.data] });
    this.decodeQueueSize++;
  }
  close() {
    if (this.state === "closed") throw new Error("closed");
    this.state = "closed";
  }
  /** The decoder takes `n` chunks off its queue, with no output. */
  take(n = this.decodeQueueSize) {
    this.decodeQueueSize -= n;
    this.ondequeue?.();
  }
  fail() {
    this.state = "closed";
    this.decodeQueueSize = 0;
    this.init.error(new Error("bad data"));
  }
}

describe("screen decoder", () => {
  let taken: number[];
  let drawn: unknown[];
  let screen: ScreenDecoder;
  const dec = () => FakeDecoder.all[FakeDecoder.all.length - 1];

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal(
      "EncodedVideoChunk",
      class {
        constructor(init: object) {
          Object.assign(this, init);
        }
      },
    );
    FakeDecoder.all = [];
    taken = [];
    drawn = [];
    screen = new ScreenDecoder({
      Decoder: FakeDecoder as unknown as typeof VideoDecoder,
      draw: (f) => drawn.push(f),
      taken: (pts) => taken.push(pts),
    });
  });
  afterEach(() => {
    screen.close();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("names the codec from the parameter set and puts it in front of a key frame", () => {
    screen.push(config());
    screen.push(key(1));
    screen.push(delta(2));
    expect(dec().codecs).toEqual(["avc1.640028"]);
    expect(dec().chunks).toEqual([
      { type: "key", timestamp: 1, data: [...SPS, 9, 1] },
      { type: "delta", timestamp: 2, data: [8, 2] },
    ]);
  });

  it("ignores a configuration without a parameter set", () => {
    screen.push(config([1, 2, 3]));
    screen.push(config([0, 0, 1, 0x67]));
    screen.push(key(1));
    expect(dec()?.chunks ?? []).toEqual([]);
    // Thrown away, and said so: the phone would else wait for this picture for ever.
    expect(taken).toEqual([1]);
  });

  it("decodes nothing before the first key frame, and reports what it threw away", () => {
    screen.push(config());
    screen.push(delta(1));
    expect(FakeDecoder.all).toHaveLength(0);
    expect(taken).toEqual([1]);
    screen.push(key(2));
    expect(dec().chunks.map((c) => c.timestamp)).toEqual([2]);
  });

  it("starts again at the next key frame after an error", () => {
    screen.push(config());
    screen.push(key(1));
    screen.push(delta(2));
    dec().fail();
    // What the dead decoder held counts as taken.
    expect(taken).toEqual([2]);
    vi.advanceTimersByTime(100);
    screen.push(delta(3));
    expect(taken).toEqual([2, 3]);
    screen.push(key(4));
    expect(FakeDecoder.all).toHaveLength(2);
    expect(dec().codecs).toEqual(["avc1.640028"]);
    expect(dec().chunks).toEqual([{ type: "key", timestamp: 4, data: [...SPS, 9, 4] }]);
  });

  it("starts again after a chunk the decoder refuses", () => {
    screen.push(config());
    screen.push(key(1));
    const first = dec();
    first.decode = () => {
      throw new Error("no");
    };
    screen.push(delta(2));
    screen.push(key(3));
    expect(first.state).toBe("closed");
    expect(dec().chunks.map((c) => c.timestamp)).toEqual([3]);
  });

  it("takes a new configuration in the middle of a stream", () => {
    screen.push(config());
    screen.push(key(1));
    const turned = [0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 1];
    screen.push(config(turned));
    screen.push(delta(2));
    screen.push(key(3));
    expect(dec().codecs).toEqual(["avc1.640028", "avc1.42c01f"]);
    expect(dec().chunks.map((c) => c.timestamp)).toEqual([1, 3]);
    expect(dec().chunks[1].data).toEqual([...turned, 9, 3]);
  });

  it("says a picture is taken when the decoder's queue has taken it, output or not", () => {
    screen.push(config());
    screen.push(key(1));
    screen.push(delta(2));
    expect(taken).toEqual([]);
    dec().take(1);
    expect(taken).toEqual([1]);
    vi.advanceTimersByTime(100);
    dec().take();
    expect(taken).toEqual([1, 2]);
  });

  it("reports at most every 100 ms and never loses the last one", () => {
    screen.push(config());
    screen.push(key(1));
    dec().take();
    for (let pts = 2; pts <= 6; pts++) {
      vi.advanceTimersByTime(10);
      screen.push(delta(pts));
      dec().take();
    }
    expect(taken).toEqual([1]);
    vi.advanceTimersByTime(60);
    expect(taken).toEqual([1, 6]);
  });

  it("does not wait for a timer that is late", () => {
    screen.push(config());
    screen.push(key(1));
    dec().take();
    screen.push(delta(2));
    dec().take();
    // A hidden window: the clock moves, the timer has not run.
    vi.setSystemTime(Date.now() + 500);
    screen.push(delta(3));
    dec().take();
    expect(taken).toEqual([1, 3]);
    vi.advanceTimersByTime(1000);
    expect(taken).toEqual([1, 3]);
  });

  it("lets go of a decoder that falls behind and starts again at the next key frame", () => {
    screen.push(config());
    screen.push(key(1));
    for (let pts = 2; pts <= 8; pts++) screen.push(delta(pts));
    const first = dec();
    expect(first.decodeQueueSize).toBe(8);
    // The next picture would wait behind eight chunks in the decoder: dropped, and the decoder
    // is let go, so what waits is not shown late.
    screen.push(delta(9));
    expect(first.state).toBe("closed");
    expect(taken).toEqual([8]);
    vi.advanceTimersByTime(100);
    expect(taken).toEqual([8, 9]);
    // Nothing before a key frame opens a new decoder; the key frame brings the configuration.
    screen.push(delta(10));
    expect(FakeDecoder.all).toHaveLength(1);
    screen.push(key(11));
    expect(FakeDecoder.all).toHaveLength(2);
    expect(dec().codecs).toEqual(["avc1.640028"]);
    expect(dec().chunks).toEqual([{ type: "key", timestamp: 11, data: [...SPS, 9, 11] }]);
  });

  it("draws each frame and closes it", () => {
    screen.push(config());
    screen.push(key(1));
    const frame = { close: vi.fn() };
    dec().init.output(frame);
    expect(drawn).toEqual([frame]);
    expect(frame.close).toHaveBeenCalled();
  });

  it("closes the decoder and reports no more", () => {
    screen.push(config());
    screen.push(key(1));
    dec().take();
    screen.push(delta(2));
    dec().take();
    screen.close();
    vi.advanceTimersByTime(1000);
    expect(dec().state).toBe("closed");
    expect(taken).toEqual([1]);
  });
});
