"use client";

import { motion, useReducedMotion } from "motion/react";
import type { ReactNode } from "react";

export function Field({
  label,
  htmlFor,
  hint,
  error,
  children,
}: {
  label: string;
  htmlFor: string;
  hint?: string;
  error?: string | null;
  children: ReactNode;
}) {
  return (
    <div className="flex flex-col gap-2">
      <label
        htmlFor={htmlFor}
        className="text-[13px] font-medium tracking-tight text-ink"
      >
        {label}
      </label>
      {children}
      {error ? (
        <p role="alert" className="text-[13px] leading-snug text-danger">
          {error}
        </p>
      ) : hint ? (
        <p className="text-[13px] leading-snug text-muted">{hint}</p>
      ) : null}
    </div>
  );
}

export const inputClass =
  "bg-surface-2 border-line text-ink placeholder:text-muted rounded-control w-full border px-3.5 py-2.5 text-[15px] outline-none transition-colors focus:border-accent disabled:opacity-55";

export function Segmented<T extends string>({
  name,
  value,
  onChange,
  options,
  disabled,
  labelledBy,
}: {
  name: string;
  value: T;
  onChange: (value: T) => void;
  options: { value: T; label: string }[];
  disabled?: boolean;
  /** Id of the visible heading, so the group is not labelled twice. */
  labelledBy?: string;
}) {
  return (
    <div
      role="radiogroup"
      aria-label={labelledBy ? undefined : name}
      aria-labelledby={labelledBy}
      className="grid gap-1 rounded-control border border-line bg-surface-2 p-1"
      style={{
        gridTemplateColumns: `repeat(${Math.min(options.length, 4)}, minmax(0, 1fr))`,
      }}
    >
      {options.map((option) => {
        const active = option.value === value;
        return (
          <button
            key={option.value}
            type="button"
            role="radio"
            aria-checked={active}
            disabled={disabled}
            onClick={() => onChange(option.value)}
            className={[
              "rounded-[7px] px-3 py-2 text-[13px] font-medium transition-colors",
              "disabled:cursor-not-allowed disabled:opacity-55",
              active
                ? "bg-accent text-accent-ink"
                : "text-muted hover:bg-surface hover:text-ink",
            ].join(" ")}
          >
            {option.label}
          </button>
        );
      })}
    </div>
  );
}

export function ProgressBar({
  percent,
  indeterminate,
}: {
  percent: number | null;
  indeterminate?: boolean;
}) {
  const reduce = useReducedMotion();
  const value = Math.max(0, Math.min(100, percent ?? 0));

  if (indeterminate || percent === null) {
    return (
      <div
        role="progressbar"
        aria-label="Working"
        className="h-1.5 w-full overflow-hidden rounded-full bg-surface-2"
      >
        <motion.div
          className="h-full w-1/3 rounded-full bg-accent"
          animate={reduce ? { opacity: 0.6 } : { x: ["-100%", "300%"] }}
          transition={
            reduce
              ? { duration: 0 }
              : { duration: 1.4, repeat: Infinity, ease: "easeInOut" }
          }
        />
      </div>
    );
  }

  return (
    <div
      role="progressbar"
      aria-valuenow={Math.round(value)}
      aria-valuemin={0}
      aria-valuemax={100}
      className="h-1.5 w-full overflow-hidden rounded-full bg-surface-2"
    >
      {/* Animating transform keeps this off the layout path. */}
      <motion.div
        className="h-full w-full origin-left rounded-full bg-accent"
        initial={false}
        animate={{ scaleX: value / 100 }}
        transition={
          reduce ? { duration: 0 } : { duration: 0.35, ease: "easeOut" }
        }
      />
    </div>
  );
}

export function Skeleton({ className = "" }: { className?: string }) {
  return (
    <div
      className={`relative overflow-hidden rounded-[8px] bg-surface-2 ${className}`}
    >
      <div className="absolute inset-0 -translate-x-full animate-[shimmer_1.4s_infinite] bg-gradient-to-r from-transparent via-line/60 to-transparent" />
      <style>{`@keyframes shimmer{100%{transform:translateX(100%)}}`}</style>
    </div>
  );
}

/**
 * The quiet square icon control both players use, so the music bar and the
 * video window read as one family rather than two components that happen to
 * sit in the same app.
 */
export function IconButton({
  label,
  onClick,
  disabled,
  className = "",
  children,
}: {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      aria-label={label}
      title={label}
      className={[
        "rounded-control text-muted hover:bg-surface-2 hover:text-ink",
        "flex size-8 shrink-0 items-center justify-center transition",
        "disabled:pointer-events-none disabled:opacity-35",
        className,
      ].join(" ")}
    >
      {children}
    </button>
  );
}
