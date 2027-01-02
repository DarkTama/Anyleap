import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FlexTaskbar, displayAppName, isTaskbarCompact } from "./FlexTaskbar";
import type { FlexTask } from "@/lib/types";

function makeTasks(count: number, frontIndex = 0, namePrefix = "com.example.app"): FlexTask[] {
  return Array.from({ length: count }, (_, i) => ({
    task: i + 1,
    package: `${namePrefix}${i + 1}`,
    front: i === frontIndex,
  }));
}

describe("FlexTaskbar", () => {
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

  it("shows No apps open with 0 apps and highlights Home", () => {
    const onHome = vi.fn();
    const onAllApps = vi.fn();
    act(() => {
      root.render(
        <FlexTaskbar
          tasks={[]}
          onHome={onHome}
          onAllApps={onAllApps}
          onSwitch={vi.fn()}
          onClose={vi.fn()}
        />,
      );
    });
    expect(host.textContent).toContain("No apps open");
    const home = host.querySelector<HTMLButtonElement>('button[aria-label="Home"]')!;
    const allApps = host.querySelector<HTMLButtonElement>('button[aria-label="All apps"]')!;
    expect(home.className).toContain("text-gold-400");
    act(() => home.click());
    act(() => allApps.click());
    expect(onHome).toHaveBeenCalledTimes(1);
    expect(onAllApps).toHaveBeenCalledTimes(1);
  });

  it("shows full name, front marker, and close button with 1 app and long names", () => {
    const longPkg = "com.example.superlongapplicationidentifier";
    const longLabel = "Extremely Long Productivity Application Name That Should Truncate";
    const onSwitch = vi.fn();
    const onClose = vi.fn();
    act(() => {
      root.render(
        <FlexTaskbar
          tasks={[{ task: 7, package: longPkg, front: true }]}
          labels={{ [longPkg]: longLabel }}
          onHome={vi.fn()}
          onAllApps={vi.fn()}
          onSwitch={onSwitch}
          onClose={onClose}
        />,
      );
    });
    const appBtn = host.querySelector<HTMLButtonElement>(`button[aria-label="${longLabel}"]`)!;
    expect(appBtn.getAttribute("aria-current")).toBe("true");
    expect(appBtn.getAttribute("title")).toBe(longLabel);
    expect(appBtn.querySelector("span.truncate")?.textContent).toBe(longLabel);
    const closeBtn = host.querySelector<HTMLButtonElement>(
      `button[aria-label="Close ${longLabel}"]`,
    )!;
    expect(closeBtn).not.toBeNull();
    act(() => appBtn.click());
    expect(onSwitch).toHaveBeenCalledWith(7, false);
    act(() => closeBtn.click());
    expect(onClose).toHaveBeenCalledWith(7);
  });

  it("switches to compact icon-only mode with 12 apps and shows close only on the front app", () => {
    const tasks = makeTasks(12, 5);
    const labels = Object.fromEntries(tasks.map((t) => [t.package, `App ${t.task}`]));
    expect(isTaskbarCompact(4, false)).toBe(false);
    expect(isTaskbarCompact(5, false)).toBe(true);
    expect(isTaskbarCompact(1, true)).toBe(true);

    act(() => {
      root.render(
        <FlexTaskbar
          tasks={tasks}
          labels={labels}
          onHome={vi.fn()}
          onAllApps={vi.fn()}
          onSwitch={vi.fn()}
          onClose={vi.fn()}
        />,
      );
    });

    const row = host.querySelector('[data-compact="true"]')!;
    expect(row).not.toBeNull();
    // Only the front app (task 6) shows its close button; names stay as tooltips/aria-labels.
    const closeButtons = host.querySelectorAll('button[aria-label^="Close "]');
    expect(closeButtons).toHaveLength(1);
    expect(closeButtons[0].getAttribute("aria-label")).toBe("Close App 6");
    expect(host.querySelector('button[aria-label="App 1"]')?.getAttribute("title")).toBe("App 1");
    expect(host.querySelector('button[aria-label="App 12"]')?.getAttribute("title")).toBe(
      "App 12",
    );
    expect(host.textContent).not.toContain("App 1");
  });

  it("supports middle-click close and keyboard navigation on every button", () => {
    const tasks = makeTasks(2, 0);
    const labels = {
      [tasks[0].package]: "Browser",
      [tasks[1].package]: "Messages",
    };
    const onSwitch = vi.fn();
    const onClose = vi.fn();
    act(() => {
      root.render(
        <FlexTaskbar
          tasks={tasks}
          labels={labels}
          onHome={vi.fn()}
          onAllApps={vi.fn()}
          onSwitch={onSwitch}
          onClose={onClose}
        />,
      );
    });

    // Every interactive control is a native focusable button with type="button".
    const buttons = Array.from(host.querySelectorAll("button"));
    expect(buttons.length).toBe(6); // Home, All apps, 2 apps, 2 close buttons
    for (const btn of buttons) {
      expect(btn.type).toBe("button");
      expect(btn.tabIndex).toBeGreaterThanOrEqual(0);
    }

    // Focus the second app and confirm it receives focus cleanly.
    const messagesBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Messages"]')!;
    act(() => messagesBtn.focus());
    expect(document.activeElement).toBe(messagesBtn);

    // Middle-click on Messages closes task 2 without switching.
    const rowItem = host.querySelector<HTMLDivElement>('[data-task-id="2"]')!;
    act(() => {
      rowItem.dispatchEvent(new MouseEvent("auxclick", { button: 1, bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledWith(2);
    expect(onSwitch).not.toHaveBeenCalled();

    expect(displayAppName("com.example.notes")).toBe("Notes");
    expect(displayAppName("com.example.notes", { "com.example.notes": "My Notes" })).toBe(
      "My Notes",
    );
  });

  it("reports whether Home, All apps, or Switch was triggered by mouse or keyboard", () => {
    const onHome = vi.fn();
    const onAllApps = vi.fn();
    const onSwitch = vi.fn();
    act(() => {
      root.render(
        <FlexTaskbar
          tasks={makeTasks(1, 0)}
          labels={{ "com.example.app1": "Docs" }}
          onHome={onHome}
          onAllApps={onAllApps}
          onSwitch={onSwitch}
          onClose={vi.fn()}
        />,
      );
    });
    const home = host.querySelector<HTMLButtonElement>('button[aria-label="Home"]')!;
    const allApps = host.querySelector<HTMLButtonElement>('button[aria-label="All apps"]')!;
    const docs = host.querySelector<HTMLButtonElement>('button[aria-label="Docs"]')!;
    act(() => {
      home.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
      allApps.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 }));
      docs.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    });
    expect(onHome).toHaveBeenCalledWith(true);
    expect(onAllApps).toHaveBeenCalledWith(false);
    expect(onSwitch).toHaveBeenCalledWith(1, true);
  });
});
