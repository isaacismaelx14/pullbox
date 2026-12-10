"use client";

import { useState } from "react";
import { ProgressBar } from "./ui";
import type { InstallProgress } from "@/lib/tool-install";
import type { ToolReport } from "@/lib/tools";

const PHASE_WORDS: Record<InstallProgress["phase"], string> = {
  download: "Downloading",
  verify: "Checking it arrived intact",
  extract: "Unpacking",
  done: "Done",
};

function megabytes(bytes: number): string {
  return `${Math.round(bytes / 1_048_576)} MB`;
}

const SOURCE_WORDS: Record<string, string> = {
  missing: "not found",
  managed: "fetched by Pullbox",
  system: "already installed",
};

/**
 * Reads the progress stream the install route writes.
 *
 * Server-sent events are line-oriented and arrive in whatever chunks the
 * network felt like, so the tail of a partial event is carried over to the
 * next read rather than parsed and thrown away.
 */
async function* readEvents(
  body: ReadableStream<Uint8Array>,
): AsyncGenerator<{ event: string; data: unknown }> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";

  for (;;) {
    const { done, value } = await reader.read();
    if (done) return;
    buffer += decoder.decode(value, { stream: true });

    let split = buffer.indexOf("\n\n");
    while (split !== -1) {
      const block = buffer.slice(0, split);
      buffer = buffer.slice(split + 2);
      split = buffer.indexOf("\n\n");

      let event = "message";
      let data = "";
      for (const line of block.split("\n")) {
        if (line.startsWith("event: ")) event = line.slice(7);
        else if (line.startsWith("data: ")) data = line.slice(6);
      }
      if (data) {
        try {
          yield { event, data: JSON.parse(data) };
        } catch {
          // A half-written frame is not worth failing the install over.
        }
      }
    }
  }
}

/** The install, its progress and its failure, shared by the first-run screen
 * and the panel in Tools so the two can never drift apart. */
export function useToolInstall(onDone: () => void) {
  const [progress, setProgress] = useState<InstallProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function install() {
    setBusy(true);
    setError(null);
    setProgress(null);
    try {
      const response = await fetch("/api/tools/install", { method: "POST" });
      if (!response.ok || !response.body) {
        throw new Error("Pullbox could not start the download.");
      }
      for await (const { event, data } of readEvents(response.body)) {
        if (event === "progress") setProgress(data as InstallProgress);
        if (event === "failed") {
          throw new Error((data as { message: string }).message);
        }
        if (event === "done") {
          onDone();
          return;
        }
      }
      // The stream ended without saying either way, which means the server
      // went away mid-download rather than finishing quietly.
      throw new Error("The download stopped before it finished.");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  }

  return { progress, error, busy, install };
}

export function ToolRows({ report }: { report: ToolReport }) {
  return (
    <ul className="flex flex-col gap-px overflow-hidden rounded-card border border-line bg-line">
      {report.tools.map((tool) => (
        <li
          key={tool.tool}
          className="flex items-center justify-between gap-3 bg-surface px-3.5 py-3"
        >
          <span className="font-mono text-[13px] text-ink">{tool.tool}</span>
          <span className="truncate text-[12.5px] text-muted">
            {SOURCE_WORDS[tool.source]}
          </span>
        </li>
      ))}
    </ul>
  );
}

export function InstallProgressLine({
  progress,
}: {
  progress: InstallProgress;
}) {
  const percent =
    progress.phase === "download" && progress.total > 0
      ? (progress.received / progress.total) * 100
      : null;

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-baseline justify-between gap-3">
        <span className="text-[13px] text-ink">
          {PHASE_WORDS[progress.phase]} {progress.label}
        </span>
        <span className="text-[12.5px] text-muted tabular-nums">
          {progress.phase === "download" && progress.total > 0
            ? `${megabytes(progress.received)} of ${megabytes(progress.total)}`
            : `step ${progress.step} of ${progress.steps}`}
        </span>
      </div>
      <ProgressBar percent={percent} />
    </div>
  );
}

/**
 * The same machinery inside Tools, where the reason to press it is different:
 * not that something is missing, but that yt-dlp has gone stale. The sites it
 * reads keep changing, so a copy that worked last month can simply stop, and
 * fetching a current one is the fix.
 */
export function ExternalToolsSection({
  report,
  onRefresh,
  headingId,
}: {
  report: ToolReport;
  onRefresh: () => void;
  headingId: string;
}) {
  const { progress, error, busy, install } = useToolInstall(onRefresh);
  const anyMissing = report.tools.some((tool) => tool.source === "missing");

  return (
    <section className="flex flex-col gap-2.5">
      <h3
        id={headingId}
        className="text-[13px] font-medium tracking-tight text-ink"
      >
        Downloader and encoder
      </h3>
      <p className="text-[13px] leading-snug text-muted">
        {anyMissing
          ? "Pullbox cannot download or convert anything until these are present."
          : "Fetching a fresh yt-dlp is the fix when a site that used to work stops. Pullbox keeps its own copies, which take precedence over anything installed system-wide."}
      </p>

      <ToolRows report={report} />

      {progress ? <InstallProgressLine progress={progress} /> : null}

      {report.supported ? (
        <button
          type="button"
          onClick={() => void install()}
          disabled={busy}
          aria-describedby={headingId}
          className="flex h-10 items-center justify-center rounded-control border border-line bg-surface-2 text-[13px] font-medium text-ink transition-colors hover:bg-surface disabled:opacity-60"
        >
          {busy
            ? "Fetching…"
            : anyMissing
              ? "Get what is missing"
              : "Fetch current copies"}
        </button>
      ) : (
        <p className="text-[13px] leading-snug text-muted">
          Nobody publishes builds for {report.platform}; install these through
          your package manager.
        </p>
      )}

      {error ? (
        <p role="alert" className="text-[13px] leading-snug text-danger">
          {error}
        </p>
      ) : null}
    </section>
  );
}
