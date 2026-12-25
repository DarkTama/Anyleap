import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppAvatar } from "../AppAvatar";
import { IconSerial } from "../useAppIcon";

const mockPhoneAppIcon = vi.fn();
vi.mock("@/services/phoneHubService", () => ({
  phoneAppIcon: (...args: unknown[]) => mockPhoneAppIcon(...args),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("AppAvatar", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    mockPhoneAppIcon.mockReset();
    container = document.createElement("div");
    root = createRoot(container);
  });
  afterEach(() => act(() => root.unmount()));

  const show = (serial: string | undefined, pkg: string) =>
    act(async () =>
      root.render(
        <IconSerial.Provider value={serial}>
          <AppAvatar label="Chat" packageName={pkg} />
        </IconSerial.Provider>,
      ),
    );

  it("shows the letter until the icon is there, in a box of the same size", async () => {
    let answer!: (icon: string) => void;
    mockPhoneAppIcon.mockReturnValue(new Promise<string>((r) => (answer = r)));
    await show("companion-a", "app.example.one");
    expect(container.textContent).toBe("C");
    const size = container.firstElementChild!.className;
    await act(async () => answer("data:image/png;base64,AA"));
    expect(container.querySelector("img")!.getAttribute("src")).toBe("data:image/png;base64,AA");
    expect(container.firstElementChild!.className).toBe(size);
  });

  it("keeps the letter for an app without an icon and does not ask on each render", async () => {
    mockPhoneAppIcon.mockResolvedValue(null);
    await show("companion-a", "app.example.none");
    await show("companion-a", "app.example.none");
    expect(container.textContent).toBe("C");
    expect(mockPhoneAppIcon).toHaveBeenCalledTimes(1);
  });

  it("asks nobody in an offline view", async () => {
    await show(undefined, "app.example.two");
    expect(container.textContent).toBe("C");
    expect(mockPhoneAppIcon).not.toHaveBeenCalled();
  });
});
