"use client";

import { CheckIcon } from "@phosphor-icons/react";
import { FOCUSES } from "./tools";
import type { Focus } from "@/lib/preferences";

/**
 * The three answers, and what each one does.
 *
 * The first run and the switcher in Tools are the same control in two places,
 * so they are one component: the wording cannot drift between where the
 * question is asked and where the answer is changed, and a choice is never
 * offered without the line saying what it changes. A segmented control would
 * be tidier, but "Everything" does not fit in a third of a narrow window.
 */
export function FocusChoices({
  value,
  onPick,
  pending,
  labelledBy,
}: {
  /** Null on the first run, when nothing has been picked yet. */
  value: Focus | null;
  onPick: (focus: Focus) => void;
  /** The answer being written. One in flight disables the rest. */
  pending: Focus | null;
  /** Id of the visible heading, so the group is not labelled twice. */
  labelledBy: string;
}) {
  const saving = pending !== null;

  return (
    <ul
      role="group"
      aria-labelledby={labelledBy}
      className="flex flex-col gap-2.5"
    >
      {FOCUSES.map(({ value: option, label, Icon, line }) => {
        const current = option === value;
        const busy = option === pending;
        return (
          <li key={option}>
            <button
              type="button"
              onClick={() => onPick(option)}
              disabled={saving}
              aria-current={current ? "true" : undefined}
              aria-busy={busy || undefined}
              className={[
                "flex w-full items-start gap-3.5 rounded-card border bg-surface p-3.5 text-left transition-colors",
                "disabled:cursor-not-allowed",
                current || busy
                  ? "border-accent"
                  : "border-line hover:border-muted disabled:opacity-55",
              ].join(" ")}
            >
              <span
                aria-hidden
                className={[
                  "mt-px shrink-0",
                  current || busy ? "text-accent" : "text-muted",
                ].join(" ")}
              >
                <Icon size={19} />
              </span>

              <span className="flex min-w-0 flex-1 flex-col gap-1">
                <span className="text-[14px] font-medium tracking-tight text-ink">
                  {label}
                </span>
                <span className="text-[13px] leading-snug text-muted">
                  {busy ? "Saving…" : line}
                </span>
              </span>

              {current && !busy ? (
                <span aria-hidden className="mt-px shrink-0 text-accent">
                  <CheckIcon size={15} weight="bold" />
                </span>
              ) : null}
            </button>
          </li>
        );
      })}
    </ul>
  );
}
