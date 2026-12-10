"use client";

import { ToolboxIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { FocusOnboarding } from "./focus-onboarding";
import { MusicPlayerProvider } from "./music-player";
import { ToolSetup } from "./tool-setup";
import { ToolsSheet } from "./tools-sheet";
import { NAV_TOOLS, TOOLS, TOOL_ORDER, ToolPanel, type Tool } from "./tools";
import { PlayerProvider } from "./video-player";
import type { Focus } from "@/lib/preferences";
import type { ToolReport } from "@/lib/tools";

/**
 * The window.
 *
 * The focus arrives from the server already answered, so the first paint has
 * the right nav and a configured install never flashes the question. Nothing
 * here reads the preference again on mount.
 */
export function AppShell({
  initialFocus,
  initialTools,
}: {
  initialFocus: Focus | null;
  initialTools: ToolReport;
}) {
  const [focus, setFocus] = useState<Focus | null>(initialFocus);
  /**
   * The tools are separate programs that share a window, not tabs over one
   * document, so only the active one is mounted. None holds state another
   * needs.
   */
  const [tool, setTool] = useState<Tool>("download");
  const [toolsOpen, setToolsOpen] = useState(false);
  /** The answer being written, which is also what disables the controls. */
  const [pending, setPending] = useState<Focus | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function commitFocus(next: Focus) {
    setPending(next);
    setError(null);
    try {
      const res = await fetch("/api/preferences", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ focus: next }),
      });
      if (!res.ok) throw new Error("The write was refused.");
      // Moved only once it is on disk. A nav that disagreed with the file
      // would come back wrong on the next launch with nothing to explain it.
      setFocus(next);
    } catch {
      setError("Could not save that. Nothing changed — try again.");
    } finally {
      setPending(null);
    }
  }

  const [tools, setTools] = useState(initialTools);
  /** Pressing past the setup screen is remembered for this run only: the next
   * launch asks again, because the programs are still missing. */
  const [skippedSetup, setSkippedSetup] = useState(false);

  /** Asked again after an install, rather than assumed: the only thing that
   * settles whether a program is usable is running it. */
  async function refreshTools() {
    try {
      const res = await fetch("/api/tools");
      if (!res.ok) throw new Error("unavailable");
      setTools((await res.json()) as ToolReport);
    } catch {
      // The install itself reported success, so do not trap anyone here over
      // a failed status read.
      setSkippedSetup(true);
    }
  }

  if (focus === null) {
    return (
      <FocusOnboarding
        onPick={(next) => void commitFocus(next)}
        pending={pending}
        error={error}
      />
    );
  }

  // After the focus question, not before it: that one is instant and about
  // identity, while this one wants the network.
  if (!tools.ready && !skippedSetup) {
    return (
      <ToolSetup
        report={tools}
        onReady={() => void refreshTools()}
        onSkip={() => setSkippedSetup(true)}
      />
    );
  }

  const navTools = NAV_TOOLS[focus];
  /**
   * A tool opened from Tools joins the nav while it is open. The focus still
   * decides the nav at rest, but nobody should be looking at a tool with
   * nothing in the window saying where they are.
   */
  const visibleTools = navTools.includes(tool) ? navTools : [...navTools, tool];
  const sheetTools = TOOL_ORDER.filter((value) => !navTools.includes(value));

  return (
    // One player overlay above every tool, so none has to carry its own.
    // The music bar wraps it in turn: its <audio> must outlive every panel
    // switch, so it sits above the tool that is being swapped underneath.
    <MusicPlayerProvider>
      <PlayerProvider>
        <header className="sticky top-0 z-20 border-b border-line bg-canvas/85 backdrop-blur-md">
          <div className="mx-auto flex h-16 max-w-3xl items-center justify-between gap-3 px-5 sm:px-8">
            <span className="shrink-0 text-[15px] font-semibold tracking-tight text-ink">
              Pullbox
            </span>

            <div className="flex min-w-0 items-center gap-2">
              <div
                role="radiogroup"
                aria-label="Tool"
                className="flex min-w-0 gap-1 rounded-control border border-line bg-surface-2 p-1"
              >
                {visibleTools.map((value) => {
                  const { label, Icon } = TOOLS[value];
                  const active = value === tool;
                  return (
                    <button
                      key={value}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      aria-label={label}
                      onClick={() => setTool(value)}
                      className={[
                        "flex items-center gap-1.5 rounded-[7px] px-2 py-1.5 text-[13px] font-medium transition-colors sm:px-2.5",
                        active
                          ? "bg-accent text-accent-ink"
                          : "text-muted hover:bg-surface hover:text-ink",
                      ].join(" ")}
                    >
                      <Icon size={15} weight={active ? "bold" : "regular"} />
                      {/* The tools do not fit as words on a narrow window, and
                        the icons carry the meaning; the label stays for screen
                        readers either way. */}
                      <span className="hidden md:inline">{label}</span>
                    </button>
                  );
                })}
              </div>

              {/* No aria-haspopup here: macOS maps "dialog" to
                  AXPopUpButton, which announces this as a menu control it
                  is not. aria-expanded already says it opens something. */}
              <button
                type="button"
                aria-label="Tools"
                aria-expanded={toolsOpen}
                onClick={() => setToolsOpen(true)}
                className="flex h-9 shrink-0 items-center gap-1.5 rounded-control border border-line bg-surface-2 px-2.5 text-[13px] font-medium text-muted transition-colors hover:bg-surface hover:text-ink"
              >
                <ToolboxIcon size={15} />
                <span className="hidden md:inline">Tools</span>
              </button>
            </div>
          </div>
        </header>

        {/* Full width and no padding of its own: each tool carries its own
          column, and the downloads bar needs the whole page to stick across. */}
        <main className="flex w-full flex-1 flex-col">
          <ToolPanel tool={tool} focus={focus} />
        </main>

        <footer className="border-t border-line">
          <div className="mx-auto max-w-3xl px-5 py-6 text-[12.5px] text-muted sm:px-8">
            {TOOLS[tool].footer}
          </div>
        </footer>

        <ToolsSheet
          open={toolsOpen}
          onClose={() => setToolsOpen(false)}
          tools={sheetTools}
          activeTool={tool}
          onOpenTool={(next) => {
            setTool(next);
            setToolsOpen(false);
          }}
          focus={focus}
          onChangeFocus={(next) => void commitFocus(next)}
          focusPending={pending}
          focusError={error}
          toolReport={tools}
          onRefreshToolReport={() => void refreshTools()}
        />
      </PlayerProvider>
    </MusicPlayerProvider>
  );
}
