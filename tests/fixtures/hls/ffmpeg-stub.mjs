/**
 * An ffmpeg that writes a playlist instead of encoding anything.
 *
 * One stub is one scenario, with the behaviour written into the script, and
 * the Rust side writes the same script from the same JSON — which is what
 * keeps both languages talking to the same encoder.
 *
 * Every run claims its number by making a directory. Appending to a file and
 * counting the lines is two steps, and two runs at once both counted two.
 */
const quote = (value) => `'${String(value).replace(/'/g, "'\\''")}'`;

/**
 * `write`     the playlist text to leave behind, with {{seg}} standing for a
 *             segment this stub also writes.
 * `exit`      the status to leave with. Omitted, the stub lingers instead, as
 *             a real encode would while it still has work to do.
 * `exitAfter` seconds to linger before leaving with `exit`.
 */
export function ffmpegStub(behaviour = {}) {
  const lines = [
    "#!/bin/sh",
    "# Stands in for ffmpeg. The playlist path is the last argument.",
    'for last in "$@"; do :; done',
    'dir=$(dirname "$last")',
    "n=1",
    'while ! mkdir "$STUB_RUNS/$n" 2>/dev/null; do n=$((n + 1)); done',
    'printf \'%s\\n\' "$@" > "$STUB_RUNS/$n/argv"',
  ];

  if (behaviour.header !== undefined) {
    // A playlist with no segment named in it yet, which is what a real encode
    // leaves behind for its first moment. Whoever is waiting has to keep
    // waiting: there is nothing on disk to play.
    lines.push(`printf '%s' ${quote(behaviour.header)} > "$last"`);
    lines.push(`sleep ${Number(behaviour.segmentAfter ?? 0.3)}`);
  }
  if (behaviour.write !== undefined) {
    lines.push(
      `printf '%s' ${quote("x".repeat(behaviour.segmentBytes ?? 8))} > "$dir/seg00000.ts"`,
      `printf '%s' ${quote(behaviour.write)} > "$last"`,
    );
  }
  if (behaviour.exitAfter !== undefined) {
    lines.push(`sleep ${Number(behaviour.exitAfter)}`);
  }
  if (behaviour.exit !== undefined) {
    lines.push(`exit ${Number(behaviour.exit)}`);
  }
  // Nothing more to do and nothing said about leaving: linger, as an encoder
  // with work left would. The session's own teardown ends it.
  lines.push("sleep 120", "");
  return lines.join("\n");
}
