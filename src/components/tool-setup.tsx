"use client";

import {
  InstallProgressLine,
  ToolRows,
  useToolInstall,
} from "./tool-install-ui";
import type { ToolReport } from "@/lib/tools";

/**
 * The screen that offers to fetch yt-dlp and ffmpeg.
 *
 * Shown only when one of them is genuinely absent, so anyone who installed
 * them through Homebrew or their package manager never meets it.
 */
export function ToolSetup({
  report,
  onReady,
  onSkip,
}: {
  report: ToolReport;
  onReady: () => void;
  onSkip: () => void;
}) {
  const { progress, error, busy, install } = useToolInstall(onReady);
  const allMissing = report.tools.every((tool) => tool.source === "missing");

  return (
    <main className="flex w-full flex-1 flex-col items-center justify-center px-5 py-12 sm:px-8">
      <div className="flex w-full max-w-md flex-col gap-6">
        <div className="flex flex-col gap-2">
          <span className="text-[13px] font-medium tracking-tight text-muted">
            Pullbox
          </span>
          <h1 className="text-[26px] leading-tight font-semibold tracking-tight text-ink">
            Two programs do the actual work
          </h1>
          <p className="text-[13.5px] leading-relaxed text-muted">
            Pullbox drives <span className="text-ink">yt-dlp</span> and{" "}
            <span className="text-ink">ffmpeg</span>. It can fetch them now from
            the projects that publish them, check them against the checksums
            those projects sign, and keep them in a folder of its own — nothing
            is installed system-wide.
          </p>
        </div>

        <ToolRows report={report} />

        {report.supported ? (
          <div className="flex flex-col gap-3">
            {progress ? <InstallProgressLine progress={progress} /> : null}

            <button
              type="button"
              onClick={() => void install()}
              disabled={busy}
              className="flex h-11 items-center justify-center rounded-control bg-accent text-[13.5px] font-medium text-accent-ink transition-colors hover:bg-accent-hover disabled:opacity-60"
            >
              {busy
                ? "Fetching…"
                : allMissing
                  ? "Get them"
                  : "Get what is missing"}
            </button>
          </div>
        ) : (
          <p className="text-[13px] leading-relaxed text-danger">
            Nobody publishes builds for {report.platform}, so Pullbox cannot
            fetch these for you. Install yt-dlp and ffmpeg through your package
            manager and restart.
          </p>
        )}

        {error ? (
          <p role="alert" className="text-[13px] leading-snug text-danger">
            {error}
          </p>
        ) : null}

        {/* Never a dead end: the probe can be wrong about an unusual install,
            and being locked out of your own app over it would be worse than
            the per-job error this leads to. */}
        <button
          type="button"
          onClick={onSkip}
          className="self-start text-[13px] text-muted underline-offset-4 transition-colors hover:text-ink hover:underline"
        >
          Skip — I will install them myself
        </button>
      </div>
    </main>
  );
}
