"use client";

import { useId } from "react";
import { FocusChoices } from "./focus-choices";
import type { Focus } from "@/lib/preferences";

/**
 * The one question Pullbox asks before it shows anything.
 *
 * It is a question about the nav, not about the app: every tool is in every
 * answer. Saying so plainly matters more than the question itself — nobody
 * picks confidently if they think the other two are being thrown away.
 */
export function FocusOnboarding({
  onPick,
  pending,
  error,
}: {
  onPick: (focus: Focus) => void;
  /** The answer being written, so the one that was pressed says so. */
  pending: Focus | null;
  error: string | null;
}) {
  const headingId = useId();

  return (
    <main className="flex w-full flex-1 flex-col items-center justify-center px-5 py-12 sm:px-8">
      <div className="flex w-full max-w-md flex-col gap-6">
        <div className="flex flex-col gap-2">
          <span className="text-[13px] font-medium tracking-tight text-muted">
            Pullbox
          </span>
          <h1
            id={headingId}
            className="text-[26px] leading-tight font-semibold tracking-tight text-ink"
          >
            What are you here for?
          </h1>
          <p className="text-[13.5px] leading-relaxed text-muted">
            Pullbox does all of it either way. Your answer only decides which
            tools sit in the nav — the rest wait in Tools, one click away.
            Nothing is removed, and you can change this whenever you like.
          </p>
        </div>

        <FocusChoices
          value={null}
          onPick={onPick}
          pending={pending}
          labelledBy={headingId}
        />

        {error ? (
          <p role="alert" className="text-[13px] leading-snug text-danger">
            {error}
          </p>
        ) : null}
      </div>
    </main>
  );
}
