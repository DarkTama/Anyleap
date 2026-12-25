import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mockState = vi.fn();
const mockSet = vi.fn();
vi.mock("@/lib/tauri", () => ({
  autostartState: () => mockState(),
  autostartSet: (on: boolean) => mockSet(on),
}));

import { AutostartRow } from "../AutostartRow";

describe("Start with Windows", () => {
  let container: HTMLDivElement;
  let root: Root;

  const render = async () => {
    await act(async () => root.render(<AutostartRow />));
  };
  const toggle = () => container.querySelector<HTMLButtonElement>('[role="switch"]')!;
  const click = async () => {
    await act(async () => toggle().click());
  };

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    mockState.mockReset().mockResolvedValue({ enabled: false, disabledByWindows: false });
    mockSet.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("is off by default and shows what switching on does", async () => {
    await render();
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    expect(container.textContent).toContain("Start with Windows");
    expect(container.textContent).toContain("AnyLeap starts in the tray when you sign in.");
  });

  it("switches the entry and shows what the registry then says", async () => {
    mockSet.mockResolvedValue({ enabled: true, disabledByWindows: false });
    await render();
    await click();
    expect(mockSet).toHaveBeenCalledWith(true);
    expect(toggle().getAttribute("aria-checked")).toBe("true");
  });

  it("says when Windows turned it off, and switching on clears that", async () => {
    mockState.mockResolvedValue({ enabled: true, disabledByWindows: true });
    mockSet.mockResolvedValue({ enabled: true, disabledByWindows: false });
    await render();
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    expect(container.textContent).toContain("Turned off in Windows Startup apps");
    expect(mockSet).not.toHaveBeenCalled();
    await click();
    expect(mockSet).toHaveBeenCalledWith(true);
    expect(toggle().getAttribute("aria-checked")).toBe("true");
  });

  it("keeps the switch and shows the error when the change fails", async () => {
    mockSet.mockRejectedValue("Writing the registry failed");
    await render();
    await click();
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "Writing the registry failed",
    );
  });
});
