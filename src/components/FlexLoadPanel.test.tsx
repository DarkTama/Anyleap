import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FlexLoadMeterButton, FlexLoadPanel } from "./FlexLoadPanel";
import type { FlexLoadSample, FlexTask } from "@/lib/types";

describe("FlexLoadPanel", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  it("shows en dashes when no readings exist", () => {
    const onToggle = vi.fn();
    act(() => {
      root.render(
        <div>
          <FlexLoadMeterButton sample={null} open={false} onToggle={onToggle} />
          <FlexLoadPanel
            sample={null}
            tasks={[{ task: 1, package: "com.example.notes", front: true }]}
            labels={{ "com.example.notes": "Notes" }}
            onClosePanel={vi.fn()}
            onCloseApp={vi.fn()}
          />
        </div>,
      );
    });
    const meter = host.querySelector<HTMLButtonElement>('button[aria-expanded="false"]')!;
    expect(meter.getAttribute("aria-label")).toBe("Phone load: –, –");
    expect(host.textContent).toContain("Composing and video encoding by Android count as rest of the phone.");
    const cells = Array.from(host.querySelectorAll("tbody tr td")).map((td) => td.textContent?.trim());
    expect(cells[1]).toBe("–");
    expect(cells[2]).toBe("–");
  });

  it("shows warning naming the biggest app, sorts rows by memory, and closes on Escape", () => {
    const tasks: FlexTask[] = [
      { task: 1, package: "com.example.notes", front: false },
      { task: 2, package: "com.example.video", front: true },
    ];
    const sample: FlexLoadSample = {
      cpuAppsPercent: 14.2,
      cpuAnyleapPercent: 3.7,
      cpuRestPercent: 46,
      cpuTotalPercent: 63.9,
      memAppsMb: 900,
      memAnyleapMb: 265,
      memRestMb: 5500,
      memFreeMb: 795,
      memTotalMb: 7460,
      apps: [
        { package: "com.example.notes", cpuPercent: 0.2, memMb: 180 },
        { package: "com.example.video", cpuPercent: 14, memMb: 720 },
      ],
      anyleapCpuPercent: 3.7,
      anyleapMemMb: 265,
      batteryLevel: 69,
      batteryStatus: "discharging",
      batteryCurrentMa: 1180,
      temperatureC: 41,
      thermalStatus: "moderate",
      memoryWarning: true,
      topMemoryApp: "com.example.video",
    };
    const onClosePanel = vi.fn();
    const onCloseApp = vi.fn();
    act(() => {
      root.render(
        <div>
          <FlexLoadMeterButton sample={sample} open={true} onToggle={vi.fn()} />
          <FlexLoadPanel
            sample={sample}
            tasks={tasks}
            labels={{ "com.example.notes": "Notes", "com.example.video": "Video" }}
            onClosePanel={onClosePanel}
            onCloseApp={onCloseApp}
          />
        </div>,
      );
    });

    const meter = host.querySelector<HTMLButtonElement>('button[aria-expanded="true"]')!;
    expect(meter.className).toContain("text-status-warning");
    expect(host.textContent).toContain("The phone has 795 MB of memory left.");
    expect(host.textContent).toContain("Video uses the most.");
    expect(host.textContent).toContain("69%, using 1180 mA");
    expect(host.textContent).toContain("41 °C, moderate");

    const rows = Array.from(host.querySelectorAll("tbody tr"));
    expect(rows[0].textContent).toContain("Video");
    expect(rows[1].textContent).toContain("Notes");
    expect(rows[2].textContent).toContain("Picture to PC");

    act(() => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Close Video"]')!.click();
    });
    expect(onCloseApp).toHaveBeenCalledWith(2);

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onClosePanel).toHaveBeenCalledTimes(1);
  });

  it("reports its height below the picture and its width beside it", () => {
    const onSize = vi.fn();
    const rect = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue({ width: 500, height: 392 } as DOMRect);
    const panel = (narrow: boolean) => (
      <FlexLoadPanel
        sample={null}
        tasks={[]}
        narrow={narrow}
        onClosePanel={() => {}}
        onCloseApp={() => {}}
        onSize={onSize}
      />
    );
    try {
      act(() => root.render(panel(true)));
      expect(onSize).toHaveBeenLastCalledWith(0, 392);
      // The layout changes while the panel is open.
      act(() => root.render(panel(false)));
      expect(onSize).toHaveBeenLastCalledWith(500, 0);
      act(() => root.render(<div />));
      expect(onSize).toHaveBeenLastCalledWith(0, 0);
    } finally {
      rect.mockRestore();
    }
  });

  it("gives two open windows of one app one set of numbers", () => {
    const onCloseApp = vi.fn();
    const sample = {
      apps: [{ package: "com.example.docs", cpuPercent: 7, memMb: 512 }],
    } as unknown as FlexLoadSample;
    act(() =>
      root.render(
        <FlexLoadPanel
          sample={sample}
          tasks={[
            { task: 1, package: "com.example.docs", front: true },
            { task: 2, package: "com.example.docs", front: false },
          ]}
          onClosePanel={() => {}}
          onCloseApp={onCloseApp}
        />,
      ),
    );
    const body = host.querySelector("tbody")!;
    expect(body.textContent!.split("512 MB")).toHaveLength(2);
    const close = body.querySelectorAll<HTMLButtonElement>('button[aria-label="Close Docs"]');
    expect(close).toHaveLength(2);
    act(() => close[1].click());
    expect(onCloseApp).toHaveBeenCalledWith(2);
  });
});
