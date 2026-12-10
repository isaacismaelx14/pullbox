"use client";

import {
  ArchiveBoxIcon,
  ArrowRightIcon,
  CaretDownIcon,
  CheckCircleIcon,
  FileIcon,
  FilmReelIcon,
  FolderOpenIcon,
  FoldersIcon,
  ImageIcon,
  MusicNotesIcon,
  SpinnerGapIcon,
  VideoIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MoveResult, OrganizeKind, PlanEntry } from "@/lib/organize";
import { formatBytes } from "@/lib/validate";
import { ProgressBar, Skeleton } from "./ui";

/**
 * Labels live here rather than beside the folder names in lib/organize, which
 * reaches for ffprobe and the filesystem and so can never be imported into a
 * client component. Only the types cross that line, and types are erased.
 */
const KIND_LABELS: Record<OrganizeKind, string> = {
  music: "Music",
  movie: "Movies",
  video: "Video",
  image: "Images",
  archive: "Archives",
  other: "Other",
};

const KIND_ICONS: Record<OrganizeKind, typeof MusicNotesIcon> = {
  music: MusicNotesIcon,
  movie: FilmReelIcon,
  video: VideoIcon,
  image: ImageIcon,
  archive: ArchiveBoxIcon,
  other: FileIcon,
};

/** The order folders are shown in, so the list never reshuffles under the eye. */
const KIND_ORDER: readonly OrganizeKind[] = [
  "music",
  "movie",
  "video",
  "image",
  "archive",
  "other",
];

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : "Something went wrong.";
}

/**
 * Reading the plan changes nothing on disk, so it can be asked for as often as
 * the user changes their mind. It is a POST only because it carries overrides.
 */
async function fetchPlan(
  overrides: Record<string, OrganizeKind>,
): Promise<PlanEntry[]> {
  const res = await fetch("/api/organize/plan", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ overrides }),
  });
  const data = await res.json();
  if (!res.ok) throw new Error(data.error ?? "Could not read the files.");
  return data.entries as PlanEntry[];
}

/* -------------------------------------------------------------------------- */
/* Pieces                                                                     */
/* -------------------------------------------------------------------------- */

function KindPicker({
  id,
  value,
  disabled,
  onChange,
}: {
  id: string;
  value: OrganizeKind;
  disabled?: boolean;
  onChange: (kind: OrganizeKind) => void;
}) {
  return (
    <select
      id={id}
      value={value}
      disabled={disabled}
      aria-label="Folder for this file"
      onChange={(event) => onChange(event.target.value as OrganizeKind)}
      className="bg-surface-2 border-line text-ink rounded-control focus:border-accent shrink-0 border px-2 py-1 text-[12.5px] outline-none transition-colors disabled:opacity-55"
    >
      {KIND_ORDER.map((kind) => (
        <option key={kind} value={kind}>
          {KIND_LABELS[kind]}
        </option>
      ))}
    </select>
  );
}

function EntryRow({
  entry,
  checked,
  busy,
  onToggle,
  onKindChange,
}: {
  entry: PlanEntry;
  checked: boolean;
  busy: boolean;
  onToggle: (id: string, next: boolean) => void;
  onKindChange: (id: string, kind: OrganizeKind) => void;
}) {
  const selectable = !entry.blocked && !entry.settled;

  return (
    <li className="border-line flex items-start gap-3 border-t px-3.5 py-3 first:border-t-0">
      <input
        type="checkbox"
        id={`organize-${entry.id}`}
        checked={checked}
        disabled={!selectable || busy}
        onChange={(event) => onToggle(entry.id, event.target.checked)}
        className="accent-accent mt-0.5 size-4 shrink-0 disabled:opacity-40"
      />

      <div className="min-w-0 flex-1">
        <label
          htmlFor={`organize-${entry.id}`}
          className="text-ink block truncate text-[13.5px] font-medium"
          title={entry.title}
        >
          {entry.title}
        </label>

        <p className="text-muted mt-0.5 text-[12px] leading-snug">
          {entry.evidence}
          {entry.overridden ? " · you set this" : ""}
          {entry.fileSize ? ` · ${formatBytes(entry.fileSize)}` : ""}
        </p>

        {entry.blocked ? (
          <p className="text-danger mt-1 flex items-start gap-1.5 text-[12px] leading-snug">
            <WarningCircleIcon
              size={13}
              className="mt-px shrink-0"
              aria-hidden
            />
            {entry.blocked}
          </p>
        ) : entry.settled ? (
          <p className="text-muted mt-1 flex items-center gap-1.5 font-mono text-[11.5px]">
            <CheckCircleIcon
              size={13}
              className="text-accent shrink-0"
              aria-hidden
            />
            Already here
          </p>
        ) : (
          <>
            <p className="text-muted mt-1 flex min-w-0 items-center gap-1.5 font-mono text-[11.5px]">
              <span className="truncate" title={entry.from}>
                {entry.from}
              </span>
              <ArrowRightIcon size={12} className="shrink-0" aria-hidden />
              <span className="text-ink truncate" title={entry.to}>
                {entry.to}
              </span>
            </p>
            {entry.filed ? (
              <p className="text-muted mt-1 text-[11.5px] leading-snug">
                Already filed somewhere else. Tick it only if you want it moved
                again.
              </p>
            ) : null}
          </>
        )}
      </div>

      {entry.blocked ? null : (
        <KindPicker
          id={`organize-kind-${entry.id}`}
          value={entry.kind}
          disabled={busy}
          onChange={(kind) => onKindChange(entry.id, kind)}
        />
      )}
    </li>
  );
}

function FolderGroup({
  kind,
  entries,
  selected,
  busy,
  onToggle,
  onKindChange,
  onToggleAll,
}: {
  kind: OrganizeKind;
  entries: PlanEntry[];
  selected: Set<string>;
  busy: boolean;
  onToggle: (id: string, next: boolean) => void;
  onKindChange: (id: string, kind: OrganizeKind) => void;
  onToggleAll: (ids: string[], next: boolean) => void;
}) {
  const [open, setOpen] = useState(true);
  const Icon = KIND_ICONS[kind];

  const movable = entries.filter((entry) => !entry.blocked && !entry.settled);
  const picked = movable.filter((entry) => selected.has(entry.id)).length;
  const bodyId = `organize-group-${kind}`;

  return (
    <section className="border-line bg-surface rounded-card border">
      <div className="flex items-center gap-2.5 px-3.5 py-3">
        <Icon size={16} className="text-muted shrink-0" aria-hidden />
        <h2 className="text-ink min-w-0 flex-1 text-[13.5px] font-semibold">
          {KIND_LABELS[kind]}
          <span className="text-muted ml-2 font-mono text-[11.5px] font-normal">
            {picked > 0 ? `${picked} of ${movable.length}` : entries.length}
          </span>
        </h2>

        {movable.length > 0 ? (
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              onToggleAll(
                movable.map((entry) => entry.id),
                picked < movable.length,
              )
            }
            className="text-muted hover:text-ink rounded-[7px] px-2 py-1 text-[12px] font-medium transition-colors disabled:opacity-45"
          >
            {picked < movable.length ? "Select all" : "Clear"}
          </button>
        ) : null}

        <button
          type="button"
          aria-expanded={open}
          aria-controls={bodyId}
          onClick={() => setOpen((value) => !value)}
          className="text-muted hover:text-ink hover:bg-surface-2 shrink-0 rounded-[7px] p-1 transition-colors"
        >
          <CaretDownIcon
            size={14}
            weight="bold"
            className={`transition-transform duration-200 ${open ? "" : "-rotate-90"}`}
            aria-hidden
          />
          <span className="sr-only">
            {open ? "Collapse" : "Expand"} {KIND_LABELS[kind]}
          </span>
        </button>
      </div>

      {/* Collapsing with grid-template-rows animates to the content's own
          height in plain CSS. Motion is kept off anything that is layout. */}
      <div
        id={bodyId}
        className="grid transition-[grid-template-rows] duration-200 ease-out"
        style={{ gridTemplateRows: open ? "1fr" : "0fr" }}
      >
        <div className="overflow-hidden">
          <ul className="border-line border-t">
            {entries.map((entry) => (
              <EntryRow
                key={entry.id}
                entry={entry}
                checked={selected.has(entry.id)}
                busy={busy}
                onToggle={onToggle}
                onKindChange={onKindChange}
              />
            ))}
          </ul>
        </div>
      </div>
    </section>
  );
}

function ConfirmPanel({
  counts,
  total,
  busy,
  onBack,
  onConfirm,
}: {
  counts: { kind: OrganizeKind; count: number; folder: string }[];
  total: number;
  busy: boolean;
  onBack: () => void;
  onConfirm: () => void;
}) {
  return (
    <div className="border-accent bg-surface rounded-card flex flex-col gap-3 border p-3.5">
      <p className="text-ink text-[14px] font-medium">
        Move {total} {total === 1 ? "file" : "files"}
      </p>

      <ul className="flex flex-col gap-1">
        {counts.map(({ kind, count, folder }) => (
          <li
            key={kind}
            className="text-muted flex items-center gap-2 font-mono text-[12.5px]"
          >
            <span className="text-ink">{count}</span>
            <ArrowRightIcon size={12} aria-hidden />
            {/* The folder is read off the plan rather than rebuilt from the
                labels here, so the preview cannot drift from the real path. */}
            <span className="min-w-0 truncate">{folder}</span>
          </li>
        ))}
      </ul>

      <p className="text-muted text-[12.5px] leading-snug">
        Files are moved inside the output folder. Nothing is deleted, nothing is
        overwritten, and a name already taken gets a number instead.
      </p>

      {busy ? <ProgressBar percent={null} indeterminate /> : null}

      <div className="flex gap-2">
        <button
          type="button"
          onClick={onBack}
          disabled={busy}
          className="border-line text-ink hover:border-muted rounded-control border px-3.5 py-2 text-[13.5px] font-medium transition-colors disabled:opacity-45"
        >
          Back
        </button>
        <button
          type="button"
          onClick={onConfirm}
          disabled={busy}
          className="bg-accent text-accent-ink rounded-control flex flex-1 items-center justify-center gap-2 px-3.5 py-2 text-[13.5px] font-semibold transition-transform active:scale-[0.98] disabled:opacity-45"
        >
          {busy ? (
            <SpinnerGapIcon size={16} className="motion-safe:animate-spin" />
          ) : (
            <FoldersIcon size={16} weight="bold" />
          )}
          {busy ? "Moving" : "Move them"}
        </button>
      </div>
    </div>
  );
}

function ReportPanel({
  results,
  onDone,
}: {
  results: MoveResult[];
  onDone: () => void;
}) {
  const moved = results.filter((result) => result.ok);
  const failed = results.filter((result) => !result.ok);

  return (
    <div className="flex flex-col gap-3">
      <div className="border-line bg-surface rounded-card border">
        <div className="flex items-center gap-2.5 px-3.5 py-3">
          {failed.length === 0 ? (
            <CheckCircleIcon size={16} weight="fill" className="text-accent" />
          ) : (
            <WarningCircleIcon
              size={16}
              weight="fill"
              className="text-danger"
            />
          )}
          <h2 className="text-ink text-[13.5px] font-semibold">
            {moved.length} moved
            {failed.length > 0 ? `, ${failed.length} left alone` : ""}
          </h2>
        </div>

        <ul className="border-line border-t">
          {results.map((result) => (
            <li
              key={result.id}
              className="border-line flex flex-col gap-1 border-t px-3.5 py-2.5 first:border-t-0"
            >
              <p className="text-ink truncate text-[13px]" title={result.title}>
                {result.title}
              </p>
              <p className="text-muted flex min-w-0 items-center gap-1.5 font-mono text-[11.5px]">
                <span className="truncate">{result.from || "unknown"}</span>
                <ArrowRightIcon size={12} className="shrink-0" aria-hidden />
                <span className={result.ok ? "text-ink truncate" : "truncate"}>
                  {result.ok ? result.to : "stayed put"}
                </span>
              </p>
              {result.error ? (
                <p className="text-danger text-[12px] leading-snug">
                  {result.error}
                </p>
              ) : null}
            </li>
          ))}
        </ul>
      </div>

      <button
        type="button"
        onClick={onDone}
        className="border-line text-ink hover:border-muted rounded-control self-start border px-3.5 py-2 text-[13.5px] font-medium transition-colors"
      >
        Back to the list
      </button>
    </div>
  );
}

function Loading() {
  return (
    <div className="flex flex-col gap-3" aria-busy>
      <Skeleton className="h-11 w-full" />
      <Skeleton className="h-28 w-full" />
      <Skeleton className="h-28 w-full" />
    </div>
  );
}

function Empty() {
  return (
    <div className="border-line rounded-card flex flex-col items-center gap-2 border border-dashed px-6 py-14 text-center">
      <FolderOpenIcon size={26} className="text-muted" aria-hidden />
      <p className="text-ink text-[15px] font-medium">Nothing to file yet</p>
      <p className="text-muted max-w-sm text-[13px] leading-snug">
        Finished downloads show up here, each read with ffprobe so the folder it
        goes to comes from the file itself and not its name.
      </p>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Tool                                                                       */
/* -------------------------------------------------------------------------- */

type Stage = "review" | "confirm" | "report";

export function Organizer() {
  const [entries, setEntries] = useState<PlanEntry[] | null>(null);
  const [overrides, setOverrides] = useState<Record<string, OrganizeKind>>({});
  const [selected, setSelected] = useState<Set<string>>(new Set());

  const [loading, setLoading] = useState(true);
  const [replanning, setReplanning] = useState(false);
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [stage, setStage] = useState<Stage>("review");
  const [results, setResults] = useState<MoveResult[]>([]);

  const knownIds = useRef<Set<string>>(new Set());

  const absorb = useCallback((incoming: PlanEntry[]) => {
    // Which rows were on screen before this plan arrived. Held in a ref rather
    // than read back out of state, so a re-plan triggered by one dropdown
    // cannot race the selection it is about to rebuild.
    const known = knownIds.current;
    knownIds.current = new Set(incoming.map((entry) => entry.id));

    setEntries(incoming);

    // Anything movable and new starts picked; a row already on screen keeps
    // whatever the user decided about it.
    setSelected((current) => {
      const kept = new Set<string>();
      for (const entry of incoming) {
        if (entry.blocked || entry.settled) continue;
        // A file that has been filed once is left alone unless the user ticks
        // it again: its folder is their decision, not something to re-propose.
        if (entry.filed && !current.has(entry.id)) continue;
        if (!known.has(entry.id) || current.has(entry.id)) kept.add(entry.id);
      }
      return kept;
    });
  }, []);

  useEffect(() => {
    let alive = true;
    fetchPlan({})
      .then((incoming) => {
        if (alive) absorb(incoming);
      })
      .catch((err: unknown) => {
        if (alive) setError(messageOf(err));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [absorb]);

  /**
   * A corrected classification goes back to the server and the whole plan is
   * recomputed, so the destination on screen is the one the move will use,
   * collision suffixes and all, rather than a guess made here.
   */
  async function replan(next: Record<string, OrganizeKind>) {
    setReplanning(true);
    setError(null);
    try {
      absorb(await fetchPlan(next));
    } catch (err) {
      setError(messageOf(err));
    } finally {
      setReplanning(false);
    }
  }

  function toggle(id: string, next: boolean) {
    setSelected((current) => {
      const copy = new Set(current);
      if (next) copy.add(id);
      else copy.delete(id);
      return copy;
    });
  }

  function toggleAll(ids: string[], next: boolean) {
    setSelected((current) => {
      const copy = new Set(current);
      for (const id of ids) {
        if (next) copy.add(id);
        else copy.delete(id);
      }
      return copy;
    });
  }

  function changeKind(id: string, kind: OrganizeKind) {
    const next = { ...overrides, [id]: kind };
    setOverrides(next);
    void replan(next);
  }

  const groups = useMemo(() => {
    if (!entries) return [];
    return KIND_ORDER.map((kind) => ({
      kind,
      entries: entries.filter((entry) => entry.kind === kind),
    })).filter((group) => group.entries.length > 0);
  }, [entries]);

  const chosen = useMemo(
    () =>
      (entries ?? []).filter(
        (entry) => !entry.blocked && !entry.settled && selected.has(entry.id),
      ),
    [entries, selected],
  );

  const counts = useMemo(
    () =>
      KIND_ORDER.map((kind) => {
        const forKind = chosen.filter((entry) => entry.kind === kind);
        const sample = forKind[0]?.to ?? "";
        const cut = sample.lastIndexOf("/");
        return {
          kind,
          count: forKind.length,
          folder: cut === -1 ? sample : sample.slice(0, cut),
        };
      }).filter((group) => group.count > 0),
    [chosen],
  );

  async function apply() {
    setApplying(true);
    setError(null);

    try {
      const res = await fetch("/api/organize/apply", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          moves: chosen.map((entry) => ({ id: entry.id, kind: entry.kind })),
        }),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error ?? "Could not move the files.");

      setResults(data.results as MoveResult[]);
      setStage("report");
    } catch (err) {
      setError(messageOf(err));
    } finally {
      setApplying(false);
    }
  }

  /**
   * Back to a clean slate after a round of moves: the overrides described files
   * that have since changed place, so the next plan is read fresh rather than
   * carrying old corrections forward onto new paths.
   */
  async function finish() {
    setStage("review");
    setResults([]);
    setOverrides({});
    setSelected(new Set());
    knownIds.current = new Set();
    setLoading(true);
    setError(null);
    try {
      absorb(await fetchPlan({}));
    } catch (err) {
      setError(messageOf(err));
    } finally {
      setLoading(false);
    }
  }

  const busy = replanning || applying;

  return (
    <div className="mx-auto flex w-full max-w-xl min-w-0 flex-1 flex-col gap-4 px-5 py-16 sm:px-8 sm:py-24">
      <div className="mb-1 flex flex-col gap-2">
        <h1 className="text-ink text-[34px] leading-[1.05] font-semibold tracking-tight sm:text-[42px]">
          One folder each.
          <br />
          <span className="text-accent">Nothing lost.</span>
        </h1>
        <p className="text-muted text-[14px]">
          Every download sits in a folder of its own. Group them by what they
          actually are — read from the file, not its name.
        </p>
      </div>

      {error ? (
        <p role="alert" className="text-danger text-[13px] leading-snug">
          {error}
        </p>
      ) : null}

      {loading ? (
        <Loading />
      ) : stage === "report" ? (
        <ReportPanel results={results} onDone={() => void finish()} />
      ) : !entries || entries.length === 0 ? (
        <Empty />
      ) : (
        <>
          <div
            className={[
              "flex flex-col gap-3 transition-opacity",
              busy ? "opacity-60" : "",
            ].join(" ")}
          >
            {groups.map((group) => (
              <FolderGroup
                key={group.kind}
                kind={group.kind}
                entries={group.entries}
                selected={selected}
                busy={busy || stage === "confirm"}
                onToggle={toggle}
                onKindChange={changeKind}
                onToggleAll={toggleAll}
              />
            ))}
          </div>

          {stage === "confirm" ? (
            <ConfirmPanel
              counts={counts}
              total={chosen.length}
              busy={applying}
              onBack={() => setStage("review")}
              onConfirm={apply}
            />
          ) : (
            /* Nothing moves until this is pressed, and it only ever opens the
               preview of the plan — the move itself needs a second press. */
            <button
              type="button"
              onClick={() => setStage("confirm")}
              disabled={chosen.length === 0 || busy}
              className="bg-accent text-accent-ink rounded-control flex items-center justify-center gap-2 px-3.5 py-2.5 text-[13.5px] font-semibold transition-transform active:scale-[0.98] disabled:opacity-45"
            >
              <FoldersIcon size={16} weight="bold" />
              {chosen.length === 0
                ? "Pick what to move"
                : `Review ${chosen.length} ${chosen.length === 1 ? "move" : "moves"}`}
            </button>
          )}
        </>
      )}
    </div>
  );
}
