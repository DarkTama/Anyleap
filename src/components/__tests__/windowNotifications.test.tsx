/** SPEC-38 Part B: Rust shows the Windows notifications; the window only keeps the lists. */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const listeners = new Map<string, Set<(e: { payload: unknown }) => void>>();
const sent = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => {
    throw new Error(`no answer for ${cmd}`);
  }),
  convertFileSrc: (p: string) => p,
}));
vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async (name: string, cb: (e: { payload: unknown }) => void) => {
    const set = listeners.get(name) ?? new Set();
    listeners.set(name, set.add(cb));
    return () => set.delete(cb);
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    label: "main",
    isVisible: async () => false,
    isFocused: async () => false,
    isMaximized: async () => false,
    onResized: async () => () => {},
    onFocusChanged: async () => () => {},
    onCloseRequested: async () => () => {},
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ label: "main" }),
  WebviewWindow: { getAll: async () => [], getByLabel: async () => null },
}));
vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(async () => true),
  requestPermission: vi.fn(async () => "granted"),
  sendNotification: (n: unknown) => sent(n),
}));

import App from "@/App";
import { useAppStore } from "@/store/useAppStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  listeners.clear();
  sent.mockClear();
  useAppStore.setState({
    appPrefs: { ...useAppStore.getState().appPrefs, desktopNotifications: true },
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root.render(<App />));
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const push = async (name: string, payload: unknown) => {
  expect(listeners.get(name)?.size).toBeGreaterThan(0);
  await act(async () => {
    listeners.get(name)!.forEach((cb) => cb({ payload }));
  });
};

describe("the window and notifications", () => {
  it("keeps a pushed list and sends no notification for it", async () => {
    const note = (key: string) => ({
      key,
      package: "com.example.chat",
      appLabel: "Example",
      title: "Sam",
      text: "hello",
      postedUnix: 1,
      dismissable: true,
    });
    await act(async () => {
      useAppStore.setState({
        appPrefs: { ...useAppStore.getState().appPrefs, desktopNotifications: true },
      });
    });
    await push("phone-notifications", { serial: "S1", items: [note("a")] });
    await push("phone-notifications", { serial: "S1", items: [note("a"), note("b")] });
    expect(usePhoneHubStore.getState().notificationsBySerial.S1).toHaveLength(2);
    expect(sent).not.toHaveBeenCalled();
  });

  it("toasts in the window and sends no notification for what a phone sent", async () => {
    await push("phone-link-received", {
      deviceId: "d",
      phoneName: "Phone",
      kind: "files",
      saved: 2,
      total: 2,
      folder: "C:/in",
      first: "C:/in/x.txt",
      fallback: null,
    });
    expect(container.textContent).toContain("2 files from Phone. Saved in C:/in");
    expect(sent).not.toHaveBeenCalled();
  });
});
