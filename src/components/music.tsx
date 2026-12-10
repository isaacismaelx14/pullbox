"use client";

import {
  ArrowClockwiseIcon,
  CheckIcon,
  FolderOpenIcon,
  ImageIcon,
  MagnifyingGlassIcon,
  MusicNoteIcon,
  PencilSimpleIcon,
  PauseIcon,
  PlayIcon,
  BroomIcon,
  SparkleIcon,
  SpinnerGapIcon,
  TrashIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useRefreshOnFocus } from "./use-refresh-on-focus";
import type { AudioTags, MusicTrack } from "@/lib/music";
import type { Suggestion } from "@/lib/musicbrainz";
import { formatBytes, formatDuration } from "@/lib/validate";
import { isPlatformCategory, parseTrackName } from "@/lib/track-name";
import { toPlayerTrack, useMusicPlayer } from "./music-player";
import { Sheet } from "./sheet";
import { Field, inputClass, Skeleton } from "./ui";

/** The five fields, in the order someone reads a record sleeve. */
const FIELDS: { key: keyof AudioTags; label: string; hint?: string }[] = [
  { key: "title", label: "Title" },
  { key: "artist", label: "Artist" },
  { key: "album", label: "Album" },
  { key: "year", label: "Year", hint: "Four digits." },
  { key: "genre", label: "Genre" },
];

/** An editor works on strings; the file stores absences. */
type Draft = Record<keyof AudioTags, string>;

function toDraft(tags: AudioTags): Draft {
  return {
    title: tags.title ?? "",
    artist: tags.artist ?? "",
    album: tags.album ?? "",
    year: tags.year ?? "",
    genre: tags.genre ?? "",
  };
}

function messageOf(error: unknown, fallback: string): string {
  return error instanceof Error && error.message ? error.message : fallback;
}

async function failureOf(
  response: Response,
  fallback: string,
): Promise<string> {
  const body = (await response.json().catch(() => ({}))) as { error?: unknown };
  return typeof body.error === "string" ? body.error : fallback;
}

/* -------------------------------------------------------------------------- */
/* Data                                                                       */
/* -------------------------------------------------------------------------- */

type LibraryState =
  | { status: "loading" }
  | { status: "error"; message: string }
  | { status: "ready"; tracks: MusicTrack[] };

/**
 * Returns the next state instead of applying it, so the request itself holds
 * no React state and can be called from an effect and from a button alike.
 */
async function requestTracks(): Promise<LibraryState> {
  try {
    const response = await fetch("/api/music", { cache: "no-store" });
    if (!response.ok) {
      throw new Error(await failureOf(response, "Could not read the library."));
    }
    const body = (await response.json()) as { tracks: MusicTrack[] };
    return { status: "ready", tracks: body.tracks };
  } catch (error) {
    return {
      status: "error",
      message: messageOf(error, "Could not read the library."),
    };
  }
}

/**
 * Read on demand rather than streamed: a tag only ever changes because someone
 * in this window changed it, so there is nothing to listen for.
 */
function useLibrary() {
  const [state, setState] = useState<LibraryState>({ status: "loading" });

  useEffect(() => {
    let alive = true;
    void requestTracks().then((next) => {
      // An unmounted tool must not reopen with the answer to an old request.
      if (alive) setState(next);
    });
    return () => {
      alive = false;
    };
  }, []);

  /**
   * The focus path: re-reads without the skeleton, because the list is
   * already on screen and should not blink every time the window is clicked.
   */
  const sync = useCallback(() => {
    void requestTracks().then((next) => {
      if (next.status === "ready") setState(next);
    });
  }, []);

  useRefreshOnFocus(sync);

  /** The button's path: it owns the skeleton, the first load does not. */
  const load = useCallback(() => {
    setState({ status: "loading" });
    void requestTracks().then(setState);
  }, []);

  /** A saved track replaces itself in place, so the list never reorders. */
  const replace = useCallback((updated: MusicTrack) => {
    setState((current) =>
      current.status === "ready"
        ? {
            status: "ready",
            tracks: current.tracks.map((track) =>
              track.id === updated.id ? updated : track,
            ),
          }
        : current,
    );
  }, []);

  return { state, load, replace };
}

/* -------------------------------------------------------------------------- */
/* Pieces                                                                     */
/* -------------------------------------------------------------------------- */

/**
 * Remounted by its key whenever the cover changes, which is what resets the
 * broken flag: an effect watching the nonce would be a render spent undoing
 * state this component should never have carried across two pictures.
 */
function CoverArt({
  trackId,
  hasCover,
  nonce,
  className,
}: {
  trackId: string;
  hasCover: boolean;
  /** Bumped after a cover change, so the browser fetches the new picture. */
  nonce: number;
  className: string;
}) {
  const [broken, setBroken] = useState(false);

  if (!hasCover || broken) {
    return (
      <div
        className={`bg-surface-2 flex items-center justify-center ${className}`}
      >
        <MusicNoteIcon size={18} className="text-muted" />
      </div>
    );
  }

  return (
    // Served straight off disk by a local route, so the image optimiser has
    // nothing to add and would only keep a second copy of every cover.
    // eslint-disable-next-line @next/next/no-img-element
    <img
      src={`/api/music/${trackId}/cover?v=${nonce}`}
      alt=""
      onError={() => setBroken(true)}
      className={`bg-surface-2 object-cover ${className}`}
    />
  );
}

/** Says what the container will keep, before anything has been typed into it. */
function CapabilityNote({ note }: { note: string }) {
  return (
    <p className="border-line bg-surface-2 text-muted rounded-control flex gap-2 border p-2.5 text-[12.5px] leading-snug">
      <WarningCircleIcon size={15} className="mt-px shrink-0" />
      <span>{note}</span>
    </p>
  );
}

function SuggestionRow({
  suggestion,
  onApply,
}: {
  suggestion: Suggestion;
  onApply: (suggestion: Suggestion, withCover: boolean) => void;
}) {
  const [coverBroken, setCoverBroken] = useState(false);
  // The archive answers 404 for a release nobody has scanned, so whether a
  // cover exists is only known once the browser has tried to load it.
  const showCover = suggestion.coverUrl !== null && !coverBroken;

  return (
    <li className="border-line bg-surface-2 rounded-control flex items-center gap-2.5 border p-2">
      {showCover ? (
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={suggestion.coverUrl ?? ""}
          alt=""
          loading="lazy"
          onError={() => setCoverBroken(true)}
          className="h-10 w-10 shrink-0 rounded-[6px] object-cover"
        />
      ) : (
        <div className="bg-surface flex h-10 w-10 shrink-0 items-center justify-center rounded-[6px]">
          <ImageIcon size={14} className="text-muted" />
        </div>
      )}

      <div className="min-w-0 flex-1">
        <p className="text-ink truncate text-[13px] font-medium">
          {suggestion.title}
        </p>
        <p className="text-muted truncate text-[12px]">
          {[suggestion.artist, suggestion.album, suggestion.year]
            .filter(Boolean)
            .join(" · ") || "No credits listed"}
        </p>
      </div>

      <button
        type="button"
        onClick={() => onApply(suggestion, false)}
        className="border-line text-ink hover:border-muted shrink-0 rounded-[8px] border px-2.5 py-1.5 text-[12.5px] font-medium transition-colors"
      >
        Use
      </button>
      {showCover ? (
        <button
          type="button"
          onClick={() => onApply(suggestion, true)}
          className="border-line text-ink hover:border-muted shrink-0 rounded-[8px] border px-2.5 py-1.5 text-[12.5px] font-medium transition-colors"
        >
          Use + cover
        </button>
      ) : null}
    </li>
  );
}

/* -------------------------------------------------------------------------- */
/* Editor                                                                     */
/* -------------------------------------------------------------------------- */

type Busy = "save" | "cover" | "lookup";

type CoverChange = { url: string } | { file: File } | { remove: true };

/**
 * Everything the editor knows and every request it makes, kept out of the
 * markup: the sheet draws the fields in its body and the actions in its
 * footer, two subtrees that have to share one draft.
 */
function useTagEditor(
  track: MusicTrack,
  onSaved: (track: MusicTrack, coverChanged: boolean) => void,
) {
  const { relabel, refreshArtwork } = useMusicPlayer();
  const [draft, setDraft] = useState<Draft>(() => toDraft(track.tags));
  const [busy, setBusy] = useState<Busy | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [suggestions, setSuggestions] = useState<Suggestion[] | null>(null);

  /**
   * What the file now holds becomes the new starting point. Done here, in the
   * handler that caused the change, rather than in an effect watching the
   * prop: the save is an event, not a synchronisation.
   *
   * A cover change is the exception. It leaves the text on disk alone, and
   * resyncing from it would throw away the credits someone had just typed, or
   * taken from a suggestion, and not saved yet.
   */
  function accept(updated: MusicTrack, coverChanged: boolean) {
    if (!coverChanged) setDraft(toDraft(updated.tags));
    // The bar may be playing this very file, and it reads the artwork from a
    // URL that does not change on its own.
    if (coverChanged) refreshArtwork(updated.id);
    onSaved(updated, coverChanged);
  }

  function set(key: keyof AudioTags, value: string) {
    setDraft((current) => ({ ...current, [key]: value }));
  }

  async function save(event: React.FormEvent) {
    event.preventDefault();
    setBusy("save");
    setError(null);
    try {
      const response = await fetch(`/api/music/${track.id}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(draft),
      });
      if (!response.ok) {
        throw new Error(
          await failureOf(response, "Could not save those tags."),
        );
      }
      const body = (await response.json()) as { track: MusicTrack };
      accept(body.track, false);
      // The bar is showing names captured when playback started.
      const renamed = toPlayerTrack(body.track);
      relabel(renamed.id, { title: renamed.title, artist: renamed.artist });
    } catch (caught) {
      setError(messageOf(caught, "Could not save those tags."));
    } finally {
      setBusy(null);
    }
  }

  async function lookUp() {
    setBusy("lookup");
    setError(null);
    try {
      const query = new URLSearchParams();
      // With no title yet, the download's own name is the best term there is:
      // for a music video it usually reads "Artist - Track".
      query.set("track", draft.title.trim() || track.jobTitle);
      if (draft.artist.trim()) query.set("artist", draft.artist.trim());
      if (draft.album.trim()) query.set("album", draft.album.trim());

      const response = await fetch(`/api/music/lookup?${query.toString()}`);
      if (!response.ok) {
        throw new Error(await failureOf(response, "The lookup failed."));
      }
      const body = (await response.json()) as { suggestions: Suggestion[] };
      setSuggestions(body.suggestions);
    } catch (caught) {
      setError(messageOf(caught, "The lookup failed."));
    } finally {
      setBusy(null);
    }
  }

  /** Fills the form. Nothing reaches the file until Save. */
  function applySuggestion(suggestion: Suggestion, withCover: boolean) {
    setDraft((current) => ({
      ...current,
      title: suggestion.title,
      artist: suggestion.artist ?? current.artist,
      album: suggestion.album ?? current.album,
      year: suggestion.year ?? current.year,
    }));
    // The cover is the exception: it is bytes, not text, so it goes in now.
    if (withCover && suggestion.coverUrl) {
      void sendCover({ url: suggestion.coverUrl });
    }
  }

  /**
   * Rewrites the fields the way the title reads once the upload's packaging is
   * off. Offered rather than applied: it is a guess at what the file should
   * say, and the file is the user's.
   */
  function cleanUp() {
    setDraft((current) => {
      const guess = parseTrackName(
        current.title || track.jobTitle,
        current.artist || null,
      );
      const featured = guess.featured.length
        ? ` (feat. ${guess.featured.join(", ")})`
        : "";
      return {
        ...current,
        title: guess.title ? `${guess.title}${featured}` : current.title,
        artist: guess.artist ?? current.artist,
        genre: isPlatformCategory(current.genre) ? "" : current.genre,
      };
    });
  }

  function fillFromSource() {
    const source = track.sourceTags;
    if (!source) return;
    setDraft((current) => ({
      title: source.track ?? current.title,
      artist: source.artist ?? current.artist,
      album: source.album ?? current.album,
      year: source.releaseYear ? String(source.releaseYear) : current.year,
      genre: source.genre ?? current.genre,
    }));
  }

  async function sendCover(change: CoverChange) {
    setBusy("cover");
    setError(null);
    try {
      const endpoint = `/api/music/${track.id}/cover`;
      const response =
        "remove" in change
          ? await fetch(endpoint, { method: "DELETE" })
          : "file" in change
            ? await fetch(endpoint, {
                method: "PUT",
                headers: {
                  "Content-Type":
                    change.file.type || "application/octet-stream",
                },
                body: change.file,
              })
            : await fetch(endpoint, {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ url: change.url }),
              });

      if (!response.ok) {
        throw new Error(
          await failureOf(response, "Could not change the cover."),
        );
      }
      const body = (await response.json()) as { track: MusicTrack };
      accept(body.track, true);
    } catch (caught) {
      setError(messageOf(caught, "Could not change the cover."));
    } finally {
      setBusy(null);
    }
  }

  function pickCover(event: React.ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    // Cleared at once, so choosing the same file twice still fires a change.
    event.target.value = "";
    if (file) void sendCover({ file });
  }

  return {
    draft,
    busy,
    working: busy !== null,
    error,
    suggestions,
    set,
    save,
    lookUp,
    cleanUp,
    fillFromSource,
    applySuggestion,
    sendCover,
    pickCover,
  };
}

type TagEditorController = ReturnType<typeof useTagEditor>;

/** What the file says, and what the archive offers to say instead. */
function TagEditorFields({
  track,
  editor,
  formId,
}: {
  track: MusicTrack;
  editor: TagEditorController;
  /** The form is here; the button that submits it is in the sheet's footer. */
  formId: string;
}) {
  const fieldId = useId();
  const { capability } = track;

  return (
    <form id={formId} onSubmit={editor.save} className="flex flex-col gap-4">
      {capability.note ? <CapabilityNote note={capability.note} /> : null}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {FIELDS.map(({ key, label, hint }) => (
          <Field
            key={key}
            label={label}
            htmlFor={`${fieldId}-${key}`}
            hint={hint}
          >
            <input
              id={`${fieldId}-${key}`}
              value={editor.draft[key]}
              onChange={(event) => editor.set(key, event.target.value)}
              disabled={editor.working || !capability.tags}
              inputMode={key === "year" ? "numeric" : undefined}
              maxLength={key === "year" ? 4 : 300}
              autoComplete="off"
              className={inputClass}
            />
          </Field>
        ))}
      </div>

      {editor.error ? (
        <p role="alert" className="text-danger text-[13px] leading-snug">
          {editor.error}
        </p>
      ) : null}

      {editor.suggestions ? (
        editor.suggestions.length > 0 ? (
          <div className="flex flex-col gap-2">
            <p className="text-muted text-[12.5px]">
              From MusicBrainz. Choosing one fills the form; the file changes
              when you save.
            </p>
            <ul className="flex flex-col gap-1.5">
              {editor.suggestions.map((suggestion) => (
                <SuggestionRow
                  key={suggestion.id}
                  suggestion={suggestion}
                  onApply={editor.applySuggestion}
                />
              ))}
            </ul>
          </div>
        ) : (
          <p className="text-muted text-[12.5px]">
            MusicBrainz has no match for that. Try the artist on its own, or a
            shorter title.
          </p>
        )
      ) : null}
    </form>
  );
}

/** Everything that writes to the file, gathered on one shelf under the fields. */
function TagEditorActions({
  track,
  editor,
  formId,
}: {
  track: MusicTrack;
  editor: TagEditorController;
  formId: string;
}) {
  const filePicker = useRef<HTMLInputElement>(null);
  const { capability } = track;
  const { busy, working } = editor;

  return (
    <div className="flex flex-wrap gap-2">
      {/* Outside its own form, so the submit button names the form it owns. */}
      <button
        type="submit"
        form={formId}
        disabled={working || !capability.tags}
        className="bg-accent text-accent-ink rounded-control flex items-center gap-2 px-3.5 py-2 text-[13.5px] font-semibold transition-transform active:scale-[0.98] disabled:opacity-45"
      >
        {busy === "save" ? (
          <SpinnerGapIcon size={15} className="motion-safe:animate-spin" />
        ) : (
          <CheckIcon size={15} weight="bold" />
        )}
        Save tags
      </button>

      <button
        type="button"
        onClick={editor.lookUp}
        disabled={working}
        className="border-line text-ink hover:border-muted rounded-control flex items-center gap-2 border px-3 py-2 text-[13.5px] font-medium transition-colors disabled:opacity-45"
      >
        {busy === "lookup" ? (
          <SpinnerGapIcon size={15} className="motion-safe:animate-spin" />
        ) : (
          <MagnifyingGlassIcon size={15} />
        )}
        Look up
      </button>

      <button
        type="button"
        onClick={editor.cleanUp}
        disabled={working}
        className="border-line text-ink hover:border-muted rounded-control flex items-center gap-2 border px-3 py-2 text-[13.5px] font-medium transition-colors disabled:opacity-45"
      >
        <BroomIcon size={15} />
        Clean up
      </button>

      {track.sourceTags ? (
        <button
          type="button"
          onClick={editor.fillFromSource}
          disabled={working}
          className="border-line text-ink hover:border-muted rounded-control flex items-center gap-2 border px-3 py-2 text-[13.5px] font-medium transition-colors disabled:opacity-45"
        >
          <SparkleIcon size={15} />
          Fill from source
        </button>
      ) : null}

      {capability.cover ? (
        <>
          <button
            type="button"
            onClick={() => filePicker.current?.click()}
            disabled={working}
            className="border-line text-ink hover:border-muted rounded-control flex items-center gap-2 border px-3 py-2 text-[13.5px] font-medium transition-colors disabled:opacity-45"
          >
            {busy === "cover" ? (
              <SpinnerGapIcon size={15} className="motion-safe:animate-spin" />
            ) : (
              <ImageIcon size={15} />
            )}
            {track.hasCover ? "Replace cover" : "Add cover"}
          </button>
          <input
            ref={filePicker}
            type="file"
            accept="image/jpeg,image/png"
            onChange={editor.pickCover}
            className="hidden"
            aria-label="Choose a cover image"
          />
          {track.hasCover ? (
            <button
              type="button"
              onClick={() => void editor.sendCover({ remove: true })}
              disabled={working}
              className="border-line text-muted hover:text-danger hover:border-danger rounded-control flex items-center gap-2 border px-3 py-2 text-[13.5px] font-medium transition-colors disabled:opacity-45"
            >
              <TrashIcon size={15} />
              Remove cover
            </button>
          ) : null}
        </>
      ) : null}
    </div>
  );
}

/**
 * The editor as a layer over the library rather than a fold inside one card:
 * the list no longer moves when someone starts editing, and the song it is
 * about is named in the header instead of being the row that got pushed up.
 */
function TagEditorSheet({
  track,
  title,
  subtitle,
  coverNonce,
  open,
  onClose,
  onSaved,
}: {
  track: MusicTrack;
  title: string;
  subtitle?: string;
  /** Bumped by the card after a cover change, so the header picture follows. */
  coverNonce: number;
  open: boolean;
  onClose: () => void;
  onSaved: (track: MusicTrack, coverChanged: boolean) => void;
}) {
  const editor = useTagEditor(track, onSaved);
  const formId = useId();

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={title}
      subtitle={subtitle}
      leading={
        <CoverArt
          key={coverNonce}
          trackId={track.id}
          hasCover={track.hasCover}
          nonce={coverNonce}
          className="rounded-control h-10 w-10 shrink-0"
        />
      }
      footer={
        <TagEditorActions track={track} editor={editor} formId={formId} />
      }
    >
      <TagEditorFields track={track} editor={editor} formId={formId} />
    </Sheet>
  );
}

/* -------------------------------------------------------------------------- */
/* Track                                                                      */
/* -------------------------------------------------------------------------- */

function TrackRow({
  track,
  library,
  open,
  onToggle,
  onSaved,
}: {
  track: MusicTrack;
  /** The whole list, so Next and Previous walk the library, not one song. */
  library: MusicTrack[];
  open: boolean;
  onToggle: () => void;
  onSaved: (track: MusicTrack) => void;
}) {
  const { playTrack, currentId, playing } = useMusicPlayer();
  const isCurrent = currentId === track.id;
  const [coverNonce, setCoverNonce] = useState(0);
  /**
   * Counts openings, and keys the sheet. The draft has to live above the sheet
   * — body and footer are two subtrees sharing it — so remounting is what
   * gives each opening the file's own values back, rather than an effect that
   * watches `open` and undoes state the editor should never have carried.
   */
  const [session, setSession] = useState(0);
  const [revealError, setRevealError] = useState<string | null>(null);

  // The tag usually holds the upload's name. The list reads as a library, so
  // it shows the song; the editor still shows what the file really says.
  const parsed = parseTrackName(
    track.tags.title ?? track.jobTitle,
    track.tags.artist,
  );
  const heading = parsed.title || track.tags.title || track.jobTitle;
  const billed = track.tags.artist ?? parsed.artist ?? undefined;
  const credits = [
    track.tags.artist ?? parsed.artist,
    track.tags.album,
    track.tags.year,
    // "Music" is the platform's category for everything, so it tells nobody
    // anything a genre should.
    isPlatformCategory(track.tags.genre) ? null : track.tags.genre,
  ].filter(Boolean);

  const untagged =
    track.tags.title === null &&
    track.tags.artist === null &&
    track.tags.album === null;

  async function reveal() {
    setRevealError(null);
    try {
      const response = await fetch(`/api/jobs/${track.id}/reveal`, {
        method: "POST",
      });
      if (!response.ok) {
        throw new Error(
          await failureOf(response, "Could not open that folder."),
        );
      }
    } catch (error) {
      setRevealError(messageOf(error, "Could not open that folder."));
    }
  }

  function openEditor() {
    if (!open) setSession((value) => value + 1);
    onToggle();
  }

  return (
    <li className="border-line bg-surface rounded-card border p-3.5">
      <div className="flex gap-3">
        <CoverArt
          key={coverNonce}
          trackId={track.id}
          hasCover={track.hasCover}
          nonce={coverNonce}
          className="h-14 w-14 shrink-0 rounded-[8px]"
        />

        <div className="min-w-0 flex-1">
          <p
            className="text-ink truncate text-[14px] font-medium"
            title={heading}
          >
            {heading}
          </p>
          <p className="text-muted mt-1 truncate text-[12.5px]">
            {credits.length > 0 ? credits.join(" · ") : "No tags in this file"}
          </p>
          <p className="text-muted mt-0.5 flex flex-wrap gap-x-2 font-mono text-[11.5px]">
            <span>{track.fileName.split(".").pop()?.toUpperCase()}</span>
            {track.durationSeconds ? (
              <span>{formatDuration(track.durationSeconds)}</span>
            ) : null}
            {track.fileSize ? <span>{formatBytes(track.fileSize)}</span> : null}
          </p>
        </div>
      </div>

      <div className="mt-3 flex min-w-0 gap-2">
        <button
          type="button"
          onClick={() =>
            playTrack(toPlayerTrack(track), library.map(toPlayerTrack))
          }
          className="border-line text-ink hover:border-muted rounded-control flex items-center justify-center gap-2 border px-3 py-2 text-[13.5px] font-medium transition-colors"
        >
          {isCurrent && playing ? (
            <PauseIcon size={15} weight="fill" />
          ) : (
            <PlayIcon size={15} weight="fill" />
          )}
          {isCurrent ? (playing ? "Playing" : "Paused") : "Play"}
        </button>

        <button
          type="button"
          onClick={openEditor}
          className={[
            "rounded-control flex flex-1 items-center justify-center gap-2 px-3 py-2 text-[13.5px] transition-transform active:scale-[0.98]",
            // One emphasised action per card. For a file with nothing in it,
            // the edit is the whole reason this tool exists.
            untagged
              ? "bg-accent text-accent-ink font-semibold"
              : "border-line text-ink hover:border-muted border font-medium",
          ].join(" ")}
        >
          <PencilSimpleIcon size={15} weight={untagged ? "bold" : "regular"} />
          Edit tags
        </button>

        <button
          type="button"
          onClick={reveal}
          aria-label="Show in Finder"
          className="border-line text-muted hover:text-ink hover:border-muted rounded-control flex items-center justify-center border px-3 py-2 transition-colors"
        >
          <FolderOpenIcon size={16} />
        </button>
      </div>

      {revealError ? (
        <p role="alert" className="text-danger mt-2.5 text-[13px]">
          {revealError}
        </p>
      ) : null}

      <TagEditorSheet
        key={session}
        track={track}
        title={heading}
        subtitle={billed}
        coverNonce={coverNonce}
        open={open}
        onClose={onToggle}
        onSaved={(updated, coverChanged) => {
          if (coverChanged) setCoverNonce((value) => value + 1);
          onSaved(updated);
        }}
      />
    </li>
  );
}

/* -------------------------------------------------------------------------- */
/* Tool                                                                       */
/* -------------------------------------------------------------------------- */

function LibrarySkeleton() {
  return (
    <ul className="flex flex-col gap-2.5" aria-busy="true">
      {[0, 1, 2].map((row) => (
        <li
          key={row}
          className="border-line bg-surface rounded-card border p-3.5"
        >
          <div className="flex gap-3">
            <Skeleton className="h-14 w-14 shrink-0" />
            <div className="flex flex-1 flex-col gap-2 pt-1">
              <Skeleton className="h-3.5 w-1/2" />
              <Skeleton className="h-3 w-1/3" />
            </div>
          </div>
        </li>
      ))}
    </ul>
  );
}

export function Music() {
  const { state, load, replace } = useLibrary();
  const [openId, setOpenId] = useState<string | null>(null);

  return (
    <div className="mx-auto w-full max-w-3xl px-5 py-8 sm:px-8">
      <div className="flex items-start justify-between gap-3">
        <div>
          <h2 className="text-ink text-[15px] font-semibold tracking-tight">
            Music
          </h2>
          <p className="text-muted mt-1 text-[13px] leading-snug">
            Every audio download, with the tags that are actually in the file.
          </p>
        </div>
        <button
          type="button"
          onClick={load}
          disabled={state.status === "loading"}
          className="border-line text-muted hover:text-ink hover:border-muted rounded-control flex shrink-0 items-center gap-2 border px-3 py-2 text-[13px] font-medium transition-colors disabled:opacity-45"
        >
          <ArrowClockwiseIcon
            size={15}
            className={
              state.status === "loading" ? "motion-safe:animate-spin" : ""
            }
          />
          Refresh
        </button>
      </div>

      <div className="mt-5">
        {state.status === "loading" ? <LibrarySkeleton /> : null}

        {state.status === "error" ? (
          <div className="border-line bg-surface rounded-card flex flex-col items-start gap-3 border p-5">
            <p role="alert" className="text-danger text-[13.5px] leading-snug">
              {state.message}
            </p>
            <button
              type="button"
              onClick={load}
              className="border-line text-ink hover:border-muted rounded-control border px-3 py-2 text-[13.5px] font-medium transition-colors"
            >
              Try again
            </button>
          </div>
        ) : null}

        {state.status === "ready" && state.tracks.length === 0 ? (
          <div className="border-line bg-surface rounded-card flex flex-col items-start gap-2 border p-5">
            <MusicNoteIcon size={20} className="text-muted" />
            <p className="text-ink text-[13.5px] font-medium">
              No audio downloads yet.
            </p>
            <p className="text-muted text-[13px] leading-snug">
              Download something as MP3 and it lands here with its title,
              artist, album and cover already written into the file. Tags and
              covers only fit in MP3, M4A and FLAC, so a WAV arrives bare.
            </p>
          </div>
        ) : null}

        {state.status === "ready" && state.tracks.length > 0 ? (
          <ul className="flex flex-col gap-2.5">
            {state.tracks.map((track) => (
              <TrackRow
                key={track.id}
                track={track}
                library={state.tracks}
                open={openId === track.id}
                onToggle={() =>
                  setOpenId((current) =>
                    current === track.id ? null : track.id,
                  )
                }
                onSaved={replace}
              />
            ))}
          </ul>
        ) : null}
      </div>
    </div>
  );
}
