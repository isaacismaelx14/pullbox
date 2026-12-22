#!/bin/sh
# Stands in for ffprobe. Prints whatever the scenario put in STUB_STDOUT, which
# is the ffprobe JSON body, and records the argv it was handed so a scenario can
# pin that the file path goes after `--` and never into a shell.
if [ -n "$STUB_ARGV_FILE" ]; then
  for arg in "$@"; do printf '%s\n' "$arg" >> "$STUB_ARGV_FILE"; done
  printf -- '---\n' >> "$STUB_ARGV_FILE"
fi
[ -n "$STUB_STDERR" ] && printf '%s\n' "$STUB_STDERR" >&2
[ -n "$STUB_STDOUT" ] && printf '%s' "$STUB_STDOUT"
exit "${STUB_EXIT:-0}"
