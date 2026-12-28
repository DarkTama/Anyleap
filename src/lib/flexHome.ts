/** SPEC-46: what the Flex window says when AnyFlex cannot open. */
import type { FlexHomeState } from "./types";

export type FlexHomeButtonId = "chooseApp" | "getCompanion" | "useMirror";

export interface FlexHomeButton {
  id: FlexHomeButtonId;
  label: string;
}

export interface FlexHomeCopy {
  kind: "opening" | "problem";
  title?: string;
  text: string;
  buttons: FlexHomeButton[];
}

/** Pure copy decision: what the window shows for a known Flex home state. */
export function flexHomeCopy(state: FlexHomeState): FlexHomeCopy | null {
  switch (state) {
    case "ready":
      return null;
    case "opening":
      return {
        kind: "opening",
        text: "Opening AnyFlex on the phone",
        buttons: [],
      };
    case "missingCompanion":
      return {
        kind: "problem",
        title: "AnyFlex is not on the phone",
        text: "AnyFlex comes with the AnyLeap Companion. Install or update the Companion on the phone, or choose an app to open on this display.",
        buttons: [
          { id: "chooseApp", label: "Choose an app" },
          { id: "getCompanion", label: "Get the Companion" },
        ],
      };
    case "refused":
      return {
        kind: "problem",
        title: "The phone refused to open AnyFlex",
        text: "The phone refused to open AnyFlex on the Flex display. Choose an app to open on this display, or use Mirror instead.",
        buttons: [
          { id: "chooseApp", label: "Choose an app" },
          { id: "useMirror", label: "Use Mirror instead" },
        ],
      };
    case "failed":
      return {
        kind: "problem",
        title: "AnyFlex did not open",
        text: "The Flex display stayed empty. Choose an app to open on this display.",
        buttons: [{ id: "chooseApp", label: "Choose an app" }],
      };
  }
}
