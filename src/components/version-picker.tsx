"use client";

import { formatDuration } from "@/lib/validate";
import type { Version, VersionKind } from "@/lib/youtube-versions";
import { Segmented } from "./ui";

/** Song first, because it is the recording the other one is derived from. */
const VERSION_OPTIONS: { value: VersionKind; label: string }[] = [
  { value: "song", label: "Song" },
  { value: "video", label: "Video" },
];

/**
 * The two YouTube uploads of one recording: the label master that the Song tab
 * plays, and the clip the Video tab plays. Rendered only when the probe found
 * the other upload, which is the uncommon case — so there is no empty state
 * and no "not found" here on purpose.
 */
export function VersionPicker({
  current,
  counterpart,
  currentDuration,
  disabled,
  onSwitch,
}: {
  /** Which of the two the link in the field is. */
  current: VersionKind;
  /** The other one, already resolved to a url that can be downloaded. */
  counterpart: Version;
  currentDuration: number | null;
  disabled?: boolean;
  onSwitch: () => void;
}) {
  const songSeconds =
    current === "song" ? currentDuration : counterpart.duration;
  const videoSeconds =
    current === "video" ? currentDuration : counterpart.duration;

  // The runtimes are the honest tell for what the clip adds, so each name
  // carries its own. Either side can report none, and a label is still a label
  // without it.
  const song = formatDuration(songSeconds);
  const video = formatDuration(videoSeconds);

  return (
    <div className="flex flex-col gap-2">
      <Segmented
        name="version"
        value={current}
        onChange={(value) => {
          // Pressing the option already in effect is not a change.
          if (value !== current) onSwitch();
        }}
        options={VERSION_OPTIONS}
        disabled={disabled}
      />
      <p className="text-[12.5px] leading-snug text-muted">
        {song ? `Song ${song}` : "Song"} is the label master.{" "}
        {video ? `Video ${video}` : "Video"} is the clip, and can carry dialogue
        the song does not.
      </p>
    </div>
  );
}
