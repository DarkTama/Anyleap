import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FlexHomeNotice } from "./FlexHomeNotice";
import type { FlexHomeState } from "@/lib/types";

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

async function render(state: FlexHomeState) {
  const onChooseApp = vi.fn();
  const onGetCompanion = vi.fn();
  const onUseMirror = vi.fn();
  await act(async () => {
    root.render(
      <FlexHomeNotice
        state={state}
        onChooseApp={onChooseApp}
        onGetCompanion={onGetCompanion}
        onUseMirror={onUseMirror}
      />,
    );
  });
  return { onChooseApp, onGetCompanion, onUseMirror };
}

const buttons = () => Array.from(host.querySelectorAll("button"));
const actionButtons = () =>
  buttons().filter((b) => b.getAttribute("aria-label") !== "Dismiss");
const dismissButton = () =>
  host.querySelector<HTMLButtonElement>('button[aria-label="Dismiss"]');

describe("FlexHomeNotice", () => {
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

  it("shows the missing Companion reason, both buttons and a Dismiss button", async () => {
    const callbacks = await render("missingCompanion");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(host.textContent).toMatch(/Companion/);
    expect(actionButtons().map((b) => b.textContent)).toEqual([
      "Choose an app",
      "Get the Companion",
    ]);
    expect(dismissButton()?.textContent).toBe("Dismiss");
    await act(async () => actionButtons()[0].click());
    expect(callbacks.onChooseApp).toHaveBeenCalledTimes(1);
    await act(async () => actionButtons()[1].click());
    expect(callbacks.onGetCompanion).toHaveBeenCalledTimes(1);
    expect(callbacks.onUseMirror).not.toHaveBeenCalled();
    await act(async () => dismissButton()?.click());
    expect(host.querySelector('[role="alert"]')).toBeNull();
  });

  it("shows Use Mirror instead when the phone refused the start", async () => {
    const callbacks = await render("refused");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(actionButtons().map((b) => b.textContent)).toEqual([
      "Choose an app",
      "Use Mirror instead",
    ]);
    await act(async () => actionButtons()[1].click());
    expect(callbacks.onUseMirror).toHaveBeenCalledTimes(1);
    expect(callbacks.onGetCompanion).not.toHaveBeenCalled();
  });

  it("shows only Choose an app when AnyFlex did not open", async () => {
    await render("failed");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(actionButtons().map((b) => b.textContent)).toEqual(["Choose an app"]);
  });

  it("shows a new state again after a dismissal", async () => {
    await render("failed");
    await act(async () => dismissButton()?.click());
    expect(host.querySelector('[role="alert"]')).toBeNull();
    await render("refused");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
  });
});
