import { TriangleAlert } from "lucide-react";
import { useAppStore } from "@/store/useAppStore";
import { useActivityStore } from "@/stores/activityStore";
import { clockTime } from "./PhoneHeader";
import { isFailedActivity } from "./TimelinePanel";
import { CARD, HEADING } from "./ui";

/** The last three entries of this phone and how many of all of them failed; "See all" opens
 *  the whole list. */
export function RecentActivity({ ids }: { ids: Set<string> }) {
  const activities = useActivityStore((s) => s.activities);
  const setTimelineOpen = useAppStore((s) => s.setTimelineOpen);
  const ofPhone = activities.filter((a) => a.deviceId && ids.has(a.deviceId));
  const mine = ofPhone.slice(0, 3);
  const failed = ofPhone.filter(isFailedActivity).length;

  return (
    <section className="space-y-2" aria-label="Recent activity">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className={HEADING}>Recent activity</h3>
        <button
          type="button"
          className="btn-tactile cursor-pointer text-[11px] text-text-muted underline hover:text-text-strong"
          onClick={() => setTimelineOpen(true)}
        >
          See all
        </button>
        {failed > 0 && (
          <span className="rounded bg-status-danger-bg px-1.5 py-0.5 font-mono text-[11px] leading-none text-status-danger">
            {`${failed} failed`}
          </span>
        )}
      </div>
      {mine.length === 0 ? (
        <p className={`${CARD} text-xs text-text-muted`}>No activity yet</p>
      ) : (
        <ul className={`${CARD} space-y-1.5`}>
          {mine.map((item) => (
            <li key={item.id} className="flex items-baseline gap-2 text-xs text-text">
              <span className="shrink-0 font-mono text-[11px] text-text-muted">{clockTime(item.at)}</span>
              {isFailedActivity(item) && (
                <TriangleAlert
                  aria-label="Failed"
                  role="img"
                  className="h-3.5 w-3.5 shrink-0 self-center text-status-danger"
                />
              )}
              <span className="min-w-0 break-words">{item.title}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
