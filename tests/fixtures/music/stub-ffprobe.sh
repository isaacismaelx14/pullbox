#!/bin/sh
# Stands in for ffprobe. Answers from STUB_PROBE, or from STUB_PROBE2 on the
# second call onwards, which is how "the cache read it once" is told apart from
# "the cache read it twice".
if [ -n "$STUB_ARGV_FILE" ]; then
  for arg in "$@"; do printf '%s\n' "$arg" >> "$STUB_ARGV_FILE"; done
  printf -- '---\n' >> "$STUB_ARGV_FILE"
fi

counter="${STUB_ARGV_FILE:-/dev/null}.probes"
if [ -f "$counter" ] && [ -n "$STUB_PROBE2" ]; then
  printf '%s' "$STUB_PROBE2"
  exit "${STUB_PROBE_EXIT2:-0}"
fi
[ "$counter" != "/dev/null" ] && : > "$counter"

[ -n "$STUB_PROBE_STDERR" ] && printf '%b\n' "$STUB_PROBE_STDERR" >&2
printf '%s' "$STUB_PROBE"
exit "${STUB_PROBE_EXIT:-0}"
