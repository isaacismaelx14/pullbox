"use client";

import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { formatDuration } from "@/lib/validate";
import type { VersionKind } from "@/lib/youtube-versions";

/**
 * "Clip", never "Video": the format row further down already uses that word
 * for a video FILE, and one word answering two different questions in the same
 * panel is what made this unreadable. A music video is a clip in ordinary
 * speech, so nothing is lost by naming it that.
 */
const LABELS: Record<VersionKind, string> = { song: "Song", video: "Clip" };

/** Song first, because it is the recording the other one is derived from. */
const ORDER: readonly VersionKind[] = ["song", "video"];

const FADE = { duration: 0.18, ease: [0.16, 1, 0.3, 1] } as const;

/**
 * Which of the two YouTube uploads of one recording to take: the label master
 * or the official clip. It lives in the identity card, with the thumbnail and
 * the title, because it answers *what* is being downloaded — the bars below
 * answer *how*, and looking like one of them is what made the panel confusing.
 *
 * Three states, one height: the hint while the lookup is in flight, the chips
 * when there is another upload, and nothing at all — the usual answer.
 */
export function VersionRow({
  pending,
  current,
  currentDuration,
  counterpartDuration,
  disabled,
  onSwitch,
}: {
  /** Whether the lookup for the link in the field is still in flight. */
  pending: boolean;
  /** Which of the two the link is, or null when there is no other upload. */
  current: VersionKind | null;
  currentDuration: number | null;
  counterpartDuration: number | null;
  disabled?: boolean;
  onSwitch: () => void;
}) {
  const reduce = useReducedMotion();

  return (
    // 30px is exactly one chip: a 16px line box, py-1.5 and the border. The
    // row claims that height as soon as the lookup is asked for, so the chips,
    // the hint and the usual nothing all land in space already set aside.
    <div className="flex min-h-[30px] items-center">
      <AnimatePresence initial={false} mode="wait">
        {current !== null ? (
          <motion.div
            key="chips"
            initial={reduce ? false : { opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={FADE}
          >
            <VersionChips
              current={current}
              // The runtimes are the honest tell for what the clip adds, so
              // each name carries its own. Either side can report none, and a
              // name is still a name without it.
              songSeconds={
                current === "song" ? currentDuration : counterpartDuration
              }
              clipSeconds={
                current === "video" ? currentDuration : counterpartDuration
              }
              disabled={disabled}
              onSwitch={onSwitch}
            />
          </motion.div>
        ) : pending ? (
          // Four quiet seconds read as a minute. Kept short enough to stay on
          // one line at 320px, so the row can never grow a second one.
          <motion.p
            key="hint"
            initial={reduce ? false : { opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={FADE}
            className="text-[12.5px] text-muted"
          >
            Checking for the other version…
          </motion.p>
        ) : null}
      </AnimatePresence>
    </div>
  );
}

function VersionChips({
  current,
  songSeconds,
  clipSeconds,
  disabled,
  onSwitch,
}: {
  current: VersionKind;
  songSeconds: number | null;
  clipSeconds: number | null;
  disabled?: boolean;
  onSwitch: () => void;
}) {
  return (
    <div
      role="radiogroup"
      aria-label="Which upload to download"
      className="flex items-center gap-1.5"
    >
      {ORDER.map((kind) => {
        const active = kind === current;
        const runtime = formatDuration(
          kind === "song" ? songSeconds : clipSeconds,
        );
        return (
          <button
            key={kind}
            type="button"
            role="radio"
            aria-checked={active}
            disabled={disabled}
            onClick={() => {
              // Pressing the option already in effect is not a change.
              if (!active) onSwitch();
            }}
            className={[
              "rounded-control border px-2 py-1.5 text-[12px] leading-4 font-medium transition-colors",
              "disabled:cursor-not-allowed disabled:opacity-55",
              active
                ? "border-accent bg-surface-2 text-ink"
                : "border-line text-muted hover:border-muted hover:text-ink",
            ].join(" ")}
          >
            {LABELS[kind]}
            {runtime ? (
              <span className="ml-1.5 font-mono text-[11px] text-muted">
                {runtime}
              </span>
            ) : null}
          </button>
        );
      })}
    </div>
  );
}
