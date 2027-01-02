import { NO_ADB_OPEN } from "@/lib/appIcons";
import { flexWay } from "@/lib/deviceOffers";
import { isCompanionSerial, isLinkOnly } from "@/lib/deviceStatus";
import type { DeviceInfo, OpenAppOutcome } from "@/lib/types";

/** Why **Open** cannot work for this phone now, or null: it works by `adb`, or in a Flex through
 * the phone helper (SPEC-45). */
export function openBlocked(serial: string | null | undefined, devices: DeviceInfo[]): string | null {
  if (!isLinkOnly(serial, devices)) return null;
  if (isCompanionSerial(serial!)) {
    const way = flexWay(false, devices.find((d) => d.serial === serial)?.companion);
    if (way.via === "helper") return null;
    if (way.via === "missing") return way.note;
  }
  return NO_ADB_OPEN;
}

/** Past-tense status text describing where an app was opened. */
export function describeOpenApp(label: string, outcome?: OpenAppOutcome): string {
  switch (outcome) {
    case "flex":
      return `Opened ${label} in your Flex window`;
    case "mirror":
      return `Opened ${label} on the phone (mirror)`;
    case "newWindow":
      return `Opened ${label} in a new window`;
    default:
      return `Opened ${label}`;
  }
}
