/**
 * An ffprobe that answers from a fixture rather than from the file.
 *
 * The answers are written into the script instead of being read from
 * somewhere at run time, so one stub is one scenario and there is nothing to
 * get stale. The Rust side writes the same script from the same JSON, which is
 * what keeps the two languages reading the same files the same way.
 */
const quote = (value) => `'${String(value).replace(/'/g, "'\\''")}'`;

export function ffprobeStub(probes) {
  const arms = Object.entries(probes ?? {}).map(
    ([name, answer]) =>
      `  ${quote(name)}) printf '%s' ${quote(JSON.stringify(answer))} ;;`,
  );
  return [
    "#!/bin/sh",
    "# Stands in for ffprobe. The path is the last argument, after the --.",
    'for last in "$@"; do :; done',
    'case "${last##*/}" in',
    ...arms,
    "  # Nothing canned for this file, so ffprobe refuses it and the caller is",
    "  # left with the name to go on.",
    "  *) exit 1 ;;",
    "esac",
    "",
  ].join("\n");
}
