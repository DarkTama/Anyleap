import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FlexHomeOverlay } from "./FlexHomeOverlay";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

async function render(state: Parameters<typeof FlexHomeOverlay>[0]["state"], props = {}) {
  const onChooseApp = vi.fn();
  const onGetCompanion = vi.fn();
  const onUseMirror = vi.fn();
  await act(async () => {
    root.render(
      <FlexHomeOverlay
        state={state}
        onChooseApp={onChooseApp}
        onGetCompanion={onGetCompanion}
        onUseMirror={onUseMirror}
        {...props}
      />,
    );
  });
  return { onChooseApp, onGetCompanion, onUseMirror };
}

const buttons = () => Array.from(host.querySelectorAll("button"));

describe("FlexHomeOverlay", () => {
  it("renders nothing when ready", async () => {
    await render("ready");
    expect(host.textContent).toBe("");
    expect(buttons()).toHaveLength(0);
  });

  it("shows Opening AnyFlex on the phone without buttons", async () => {
    await render("opening");
    expect(host.querySelector('[role="status"]')?.textContent).toBe(
      "Opening AnyFlex on the phone",
    );
    expect(buttons()).toHaveLength(0);
  });

  it("shows the missing Companion reason and both buttons", async () => {
    const callbacks = await render("missingCompanion");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(host.textContent).toMatch(/Companion/);
    const labels = buttons().map((b) => b.textContent);
    expect(labels).toEqual(["Choose an app", "Get the Companion"]);
    await act(async () => buttons()[0].click());
    expect(callbacks.onChooseApp).toHaveBeenCalledTimes(1);
    await act(async () => buttons()[1].click());
    expect(callbacks.onGetCompanion).toHaveBeenCalledTimes(1);
    expect(callbacks.onUseMirror).not.toHaveBeenCalled();
  });

  it("shows Use Mirror instead when the phone refused the start", async () => {
    const callbacks = await render("refused");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(buttons().map((b) => b.textContent)).toEqual([
      "Choose an app",
      "Use Mirror instead",
    ]);
    await act(async () => buttons()[1].click());
    expect(callbacks.onUseMirror).toHaveBeenCalledTimes(1);
    expect(callbacks.onGetCompanion).not.toHaveBeenCalled();
  });

  it("shows only Choose an app when AnyFlex did not open", async () => {
    await render("failed");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(buttons().map((b) => b.textContent)).toEqual(["Choose an app"]);
  });
});
