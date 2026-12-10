"use client";

import { XIcon } from "@phosphor-icons/react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useId, useRef, type ReactNode } from "react";
import { IconButton } from "./ui";

/**
 * A window inside the window.
 *
 * Every tool here had grown its own way of showing a second layer of work —
 * an accordion that pushed the list down, a row of switches parked above the
 * content, a hand-rolled full-screen div. They behaved differently, none of
 * them trapped focus, and only one closed on Escape. This is the one answer:
 * work that is not the list itself opens over it, with a title that says what
 * it is and one way out.
 */
export function Sheet({
  open,
  onClose,
  title,
  subtitle,
  leading,
  footer,
  children,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  subtitle?: string;
  /** Shown before the title: a cover, an icon, anything that identifies it. */
  leading?: ReactNode;
  footer?: ReactNode;
  children: ReactNode;
}) {
  const reduce = useReducedMotion();
  const panelRef = useRef<HTMLDivElement | null>(null);
  const restoreRef = useRef<HTMLElement | null>(null);
  const titleId = useId();

  useEffect(() => {
    if (!open) return;

    // Where the keyboard was before this took over, so it can be given back.
    restoreRef.current = document.activeElement as HTMLElement | null;
    panelRef.current?.focus();

    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        onClose();
        return;
      }

      if (event.key !== "Tab") return;

      // Tab must not wander into the list underneath, which is still in the
      // document and still focusable.
      const focusable = panelRef.current?.querySelectorAll<HTMLElement>(
        'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      );
      if (!focusable || focusable.length === 0) return;

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;

      if (event.shiftKey && active === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      restoreRef.current?.focus?.();
    };
  }, [open, onClose]);

  return (
    <AnimatePresence>
      {open ? (
        <motion.div
          className="fixed inset-0 z-50 flex flex-col"
          initial={reduce ? { opacity: 0 } : { opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.18 }}
        >
          {/* Dimming what is behind says this is a layer, not a new place. */}
          <button
            type="button"
            aria-label="Close"
            tabIndex={-1}
            onClick={onClose}
            className="absolute inset-0 bg-black/55 backdrop-blur-[2px]"
          />

          <motion.div
            ref={panelRef}
            role="dialog"
            aria-modal="true"
            aria-labelledby={titleId}
            tabIndex={-1}
            initial={reduce ? false : { y: 18, scale: 0.985 }}
            animate={{ y: 0, scale: 1 }}
            exit={reduce ? {} : { y: 12, opacity: 0 }}
            transition={{ duration: 0.26, ease: [0.16, 1, 0.3, 1] }}
            className="relative mx-auto mt-[6vh] flex max-h-[88vh] w-[min(640px,calc(100%-32px))] flex-col overflow-hidden rounded-card border border-line bg-canvas shadow-2xl shadow-black/40 outline-none"
          >
            <header className="flex items-center gap-3 border-b border-line px-5 py-4">
              {leading}
              <div className="min-w-0 flex-1">
                <h2
                  id={titleId}
                  className="truncate text-[15px] font-medium text-ink"
                >
                  {title}
                </h2>
                {subtitle ? (
                  <p className="truncate text-[13px] text-muted">{subtitle}</p>
                ) : null}
              </div>
              <IconButton label="Close" onClick={onClose}>
                <XIcon size={16} />
              </IconButton>
            </header>

            <div className="min-h-0 flex-1 overflow-y-auto px-5 py-5">
              {children}
            </div>

            {footer ? (
              <footer className="border-t border-line bg-surface/40 px-5 py-3.5">
                {footer}
              </footer>
            ) : null}
          </motion.div>
        </motion.div>
      ) : null}
    </AnimatePresence>
  );
}
