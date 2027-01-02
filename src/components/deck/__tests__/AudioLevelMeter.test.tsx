import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { AudioLevelMeter } from "../AudioLevelMeter";

const zeros = () => Array<number>(20).fill(0);

describe("AudioLevelMeter", () => {
  let root: Root;
  let box: HTMLDivElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    box = document.createElement("div");
    document.body.appendChild(box);
    root = createRoot(box);
  });

  afterEach(() => {
    act(() => root.unmount());
    box.remove();
  });

  const render = (levels: number[]) => {
    act(() => root.render(<AudioLevelMeter levels={levels} />));
  };
  const bars = () => Array.from(box.querySelectorAll<HTMLDivElement>("[data-level]"));

  it("draws 20 muted bars and reports Quiet at silence", () => {
    render(zeros());
    const all = bars();
    expect(all).toHaveLength(20);
    expect(all.every((b) => b.dataset.level === "0")).toBe(true);
    expect(all.every((b) => b.className.includes("bg-ink-700"))).toBe(true);
    expect(box.textContent).toContain("Quiet");
    expect(box.textContent).toContain("0%");
    expect(box.querySelector('[role="meter"]')!.getAttribute("aria-valuenow")).toBe("0");
    expect(box.querySelector('[data-testid="audio-level-live-dot"]')).toBeNull();
    expect(box.innerHTML).not.toContain("animate-");
  });

  it("uses gold for normal signal levels and shows the live dot from 5", () => {
    const levels = zeros();
    levels[18] = 1;
    levels[19] = 42;
    render(levels);
    const all = bars();
    expect(all[18].className).toContain("bg-gold-400");
    expect(all[19].className).toContain("bg-gold-400");
    expect(all[19].dataset.level).toBe("42");
    expect(box.textContent).toContain("Signal");
    expect(box.textContent).toContain("42%");
    expect(box.querySelector('[data-testid="audio-level-live-dot"]')).not.toBeNull();
    expect(all[0].className).toContain("motion-reduce:transition-none");
  });

  it("treats a quiet nonzero level below 5 as Quiet but still gold", () => {
    const levels = zeros();
    levels[19] = 3;
    render(levels);
    expect(box.textContent).toContain("Quiet");
    expect(box.querySelector('[data-testid="audio-level-live-dot"]')).toBeNull();
    expect(bars()[19].className).toContain("bg-gold-400");
  });

  it("highlights clipping at 90 and above in red", () => {
    const levels = zeros();
    levels[18] = 89;
    levels[19] = 90;
    render(levels);
    const all = bars();
    expect(all[18].className).toContain("bg-gold-400");
    expect(all[19].className).toContain("bg-status-danger");
    expect(box.textContent).toContain("Clipping");
    expect(box.querySelector('[data-testid="audio-level-live-dot"]')!.className).toContain(
      "bg-status-danger",
    );
  });

  it("pads short histories and only draws the last 20 samples", () => {
    render(Array.from({ length: 25 }, (_, i) => i * 4));
    const all = bars();
    expect(all).toHaveLength(20);
    expect(all[0].dataset.level).toBe("20");
    expect(all[19].dataset.level).toBe("96");
    render([100, 50]);
    const padded = bars();
    expect(padded[0].dataset.level).toBe("0");
    expect(padded[17].dataset.level).toBe("0");
    expect(padded[18].dataset.level).toBe("100");
    expect(padded[19].dataset.level).toBe("50");
  });
});
