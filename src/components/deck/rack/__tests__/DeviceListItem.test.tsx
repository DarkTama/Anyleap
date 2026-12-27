import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceListItem } from "../DeviceListItem";

describe("DeviceListItem", () => {
  let container: HTMLDivElement;
  let root: Root;
  const onSelect = vi.fn();
  const onRename = vi.fn();
  const run = vi.fn();

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  const click = (name: string) =>
    act(() =>
      [...container.querySelectorAll("button")]
        .find((b) => (b.getAttribute("aria-label") ?? b.textContent) === name)!
        .click(),
    );

  it("shows a chip for each path, renames, and runs its one action without selecting", () => {
    act(() =>
      root.render(
        <DeviceListItem
          name="Desk"
          realName="Model A"
          nickname="Desk"
          isSelected
          companion
          debugging
          running={["flex", "mirror"]}
          reconnecting={false}
          pairAgain={false}
          foreignDebugger={false}
          battery={{ level: 80, charging: true }}
          action={{ label: "Stop", stop: true, run }}
          busy={false}
          onSelect={onSelect}
          onRename={onRename}
        />,
      ),
    );
    for (const text of ["Desk", "Model A", "Companion", "Debugging", "80%"]) {
      expect(container.textContent).toContain(text);
    }
    expect(container.textContent).not.toContain("Offline");
    expect(container.textContent!.match(/Mirroring/g)).toHaveLength(1);
    click("Stop");
    expect(run).toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    click("Rename Desk");
    click("Save nickname");
    expect(onRename).toHaveBeenCalledWith("Desk");
  });

  it("says Offline without a path and has no action", () => {
    act(() =>
      root.render(
        <DeviceListItem
          name="Phone"
          nickname=""
          isSelected={false}
          companion={false}
          debugging={false}
          running={[]}
          reconnecting
          pairAgain
          foreignDebugger={false}
          battery={null}
          action={null}
          busy={false}
          onSelect={onSelect}
          onRename={onRename}
        />,
      ),
    );
    for (const text of ["Offline", "Reconnecting…", "Pair again"]) {
      expect(container.textContent).toContain(text);
    }
    expect(container.querySelectorAll("button")).toHaveLength(2);
  });
});
