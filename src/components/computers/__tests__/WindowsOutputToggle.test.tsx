import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WindowsOutputToggle } from "../WindowsOutputToggle";

describe("WindowsOutputToggle (SPEC-49)", () => {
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

  const show = async (checked: boolean, sarReady: boolean, onChange = vi.fn()) => {
    await act(async () => {
      root.render(
        <WindowsOutputToggle checked={checked} sarReady={sarReady} onChange={onChange} />,
      );
    });
    return box.querySelector<HTMLInputElement>(
      'input[aria-label="Show Main PC as a Windows output device"]',
    )!;
  };

  it("enables the toggle and saves the choice when SAR is ready", async () => {
    const onChange = vi.fn();
    const input = await show(false, true, onChange);
    expect(input.disabled).toBe(false);
    expect(input.checked).toBe(false);
    expect(box.textContent).toContain("Show Main PC as a Windows output device");
    expect(box.textContent).toContain("Pick the Main PC in Windows Sound or Volume Mixer");
    act(() => input.click());
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("disables the toggle and explains the optional driver when SAR is absent", async () => {
    const onChange = vi.fn();
    const input = await show(false, false, onChange);
    expect(input.disabled).toBe(true);
    expect(box.textContent).toContain(
      "Installing the optional Synchronous Audio Router driver enables a dedicated Windows output device.",
    );
    act(() => input.click());
    expect(onChange).not.toHaveBeenCalled();
  });
});
