"use client";

import { CaretRightIcon, ToolboxIcon } from "@phosphor-icons/react";
import { useId } from "react";
import { FocusChoices } from "./focus-choices";
import { ExternalToolsSection } from "./tool-install-ui";
import { Sheet } from "./sheet";
import { TOOLS, type Tool } from "./tools";
import type { Focus } from "@/lib/preferences";
import type { ToolReport } from "@/lib/tools";

/**
 * Where the tools the focus left out of the nav live, plus the focus itself.
 *
 * The focus belongs here rather than in a settings screen of its own: this is
 * the one place someone already is when they notice the nav is not the nav
 * they want.
 */
export function ToolsSheet({
  open,
  onClose,
  tools,
  activeTool,
  onOpenTool,
  focus,
  onChangeFocus,
  toolReport,
  onRefreshToolReport,
  focusPending,
  focusError,
}: {
  open: boolean;
  onClose: () => void;
  /** The tools this focus keeps out of the nav, in the app's fixed order. */
  tools: Tool[];
  activeTool: Tool;
  onOpenTool: (tool: Tool) => void;
  focus: Focus;
  onChangeFocus: (focus: Focus) => void;
  toolReport: ToolReport;
  onRefreshToolReport: () => void;
  focusPending: Focus | null;
  focusError: string | null;
}) {
  const focusHeadingId = useId();
  const toolsHeadingId = useId();

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title="Tools"
      subtitle="Everything that is not in the nav"
      leading={
        <span aria-hidden className="text-muted">
          <ToolboxIcon size={18} />
        </span>
      }
    >
      <div className="flex flex-col gap-6">
        {tools.length > 0 ? (
          <ul className="flex flex-col gap-2.5">
            {tools.map((value) => {
              const { label, Icon, blurb } = TOOLS[value];
              const active = value === activeTool;
              return (
                <li key={value}>
                  <button
                    type="button"
                    onClick={() => onOpenTool(value)}
                    aria-current={active ? "true" : undefined}
                    className={[
                      "flex w-full items-center gap-3.5 rounded-card border bg-surface p-3.5 text-left transition-colors",
                      active
                        ? "border-accent"
                        : "border-line hover:border-muted",
                    ].join(" ")}
                  >
                    <span
                      aria-hidden
                      className={[
                        "shrink-0",
                        active ? "text-accent" : "text-muted",
                      ].join(" ")}
                    >
                      <Icon size={18} />
                    </span>

                    <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <span className="text-[14px] font-medium tracking-tight text-ink">
                        {label}
                        {active ? (
                          <span className="font-normal text-muted">
                            {" "}
                            — open
                          </span>
                        ) : null}
                      </span>
                      <span className="text-[13px] leading-snug text-muted">
                        {blurb}
                      </span>
                    </span>

                    <span aria-hidden className="shrink-0 text-muted">
                      <CaretRightIcon size={15} />
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        ) : null}

        <section className="flex flex-col gap-2.5">
          <h3
            id={focusHeadingId}
            className="text-[13px] font-medium tracking-tight text-ink"
          >
            Focus
          </h3>
          <p className="text-[13px] leading-snug text-muted">
            What sits in the nav. Switching takes effect straight away, and
            every tool stays reachable from here either way.
          </p>

          <FocusChoices
            value={focus}
            onPick={onChangeFocus}
            pending={focusPending}
            labelledBy={focusHeadingId}
          />

          {focusError ? (
            <p role="alert" className="text-[13px] leading-snug text-danger">
              {focusError}
            </p>
          ) : null}
        </section>

        <ExternalToolsSection
          report={toolReport}
          onRefresh={onRefreshToolReport}
          headingId={toolsHeadingId}
        />
      </div>
    </Sheet>
  );
}
