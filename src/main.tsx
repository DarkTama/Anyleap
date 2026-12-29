import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ControlWindow } from "./components/ControlWindow";
import { EmbeddedMirrorWindow } from "./components/EmbeddedMirrorWindow";
import { ScreenWindow } from "./components/ScreenWindow";
import { FlexLinkWindow } from "./components/FlexLinkWindow";
import { DesktopHudWindow } from "./components/desktop/DesktopHudWindow";
import { TransferBarWindow } from "./components/desktop/TransferBarWindow";
import type { SessionMode } from "./lib/types";
import type { DisplayMode } from "./lib/modeSettings";
import "./index.css";

// The floating control window loads the same bundle with ?control=1&serial=…
const params = new URLSearchParams(window.location.search);
const controlSerial = params.get("control") ? params.get("serial") : null;
const mirrorSerial = params.get("mirror") ? params.get("serial") : null;
const controlFlex = params.get("flex") === "1";
const mirrorMode = (params.get("mode") as SessionMode) || undefined;
const mirrorFlex = params.get("flex") === "1";
const rawPreset = params.get("preset");
const presetMode: DisplayMode | undefined =
  rawPreset === "mirror" || rawPreset === "flex" || rawPreset === "hifi" ? rawPreset : undefined;
// SPEC-43: the view-only screen of a phone, by its Companion id.
const screenDevice = params.get("screen");
// SPEC-45: Flex through the phone helper, by the phone's Companion id.
const flexDevice = params.get("flexlink");
const isHudWindow = params.get("kvm_hud") === "1";
const isTransferBarWindow = params.get("kvm_transfer_bar") === "1";

// Transparent background for floating windows
if (controlSerial || isHudWindow || isTransferBarWindow) {
  document.documentElement.style.background = "transparent";
  document.body.style.background = "transparent";
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {isTransferBarWindow ? (
      <TransferBarWindow />
    ) : isHudWindow ? (
      <DesktopHudWindow />
    ) : flexDevice ? (
      <FlexLinkWindow deviceId={flexDevice} name={params.get("name") || "the phone"} />
    ) : screenDevice ? (
      <ScreenWindow
        deviceId={screenDevice}
        name={params.get("name") || "the phone"}
        sound={params.get("sound") !== "0"}
      />
    ) : mirrorSerial ? (
      <EmbeddedMirrorWindow
        serial={mirrorSerial}
        initialMode={mirrorMode}
        flexDisplay={mirrorFlex}
        displayMode={presetMode}
      />
    ) : controlSerial ? (
      <ControlWindow
        serial={controlSerial}
        flexDisplay={controlFlex}
        displayMode={presetMode}
      />
    ) : (
      <App />
    )}
  </React.StrictMode>,
);
