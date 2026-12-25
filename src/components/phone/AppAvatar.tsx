import { useContext } from "react";
import { getAppAvatar } from "@/lib/notificationTidy";
import { IconSerial, useAppIcon } from "./useAppIcon";

export interface AppAvatarProps {
  label: string;
  packageName: string;
  sizeClass?: string;
}

export function AppAvatar({
  label,
  packageName,
  sizeClass = "h-6 w-6 text-[11px]",
}: AppAvatarProps) {
  const { letter, bg, fg } = getAppAvatar(label, packageName);
  const { box, src } = useAppIcon(useContext(IconSerial), packageName);
  return (
    <span
      ref={box}
      aria-hidden="true"
      style={src ? undefined : { backgroundColor: bg, color: fg }}
      className={`flex ${sizeClass} shrink-0 items-center justify-center overflow-hidden rounded-md border border-ink-700 font-bold`}
    >
      {src ? <img src={src} alt="" className="h-full w-full object-cover" /> : letter}
    </span>
  );
}
