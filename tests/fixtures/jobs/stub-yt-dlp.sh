#!/bin/sh
# Stands in for yt-dlp, in both the modes jobs.ts asks of it.
#
# `-J` is the metadata probe: it answers from STUB_JSON, or from STUB_JSON2 on
# the second call, which is how the "a list of exactly one is read again" path
# is reached. Everything else is a download: it prints the lines in
# STUB_PROGRESS, one block per line with `|` standing in for a newline, and
# writes STUB_OUTPUT_NAME into the folder the -o template names.
#
# A `\n` in STUB_PROGRESS or STUB_STDERR is a real newline, spelled as an
# escape because the progress template separates its own fields with bars and a
# bar cannot mean both things at once.
#
# Every argv it is handed is recorded, because for this module the argv IS the
# behaviour: which format selector, which sort, which container, and whether a
# cookie flag could ever be injected.
if [ -n "$STUB_ARGV_FILE" ]; then
  for arg in "$@"; do printf '%s\n' "$arg" >> "$STUB_ARGV_FILE"; done
  printf -- '---\n' >> "$STUB_ARGV_FILE"
fi

probing=""
for arg in "$@"; do
  [ "$arg" = "-J" ] && probing="yes"
done

if [ -n "$probing" ]; then
  # A marker file counts the calls, so the second probe can answer differently.
  if [ -n "$STUB_ARGV_FILE" ] && [ -f "$STUB_ARGV_FILE.probed" ]; then
    [ -n "$STUB_STDERR2" ] && printf '%b\n' "$STUB_STDERR2" >&2
    [ -n "$STUB_JSON2" ] && printf '%s' "$STUB_JSON2"
    exit "${STUB_EXIT2:-0}"
  fi
  [ -n "$STUB_ARGV_FILE" ] && : > "$STUB_ARGV_FILE.probed"
  [ -n "$STUB_STDERR" ] && printf '%b\n' "$STUB_STDERR" >&2
  [ -n "$STUB_JSON" ] && printf '%s' "$STUB_JSON"
  exit "${STUB_EXIT:-0}"
fi

if [ -n "$STUB_PROGRESS" ]; then
  printf '%b\n' "$STUB_PROGRESS"
fi

[ -n "$STUB_STDERR" ] && printf '%b\n' "$STUB_STDERR" >&2

# Extra files beside the real output, written as name:bytes pairs, so the
# "largest file wins" rule has something to beat.
if [ -n "$STUB_EXTRA_FILES" ] || [ -n "$STUB_OUTPUT_NAME" ]; then
  # The folder comes from the -o template, which is the only place the job's
  # own directory appears in the argv.
  take=""
  template=""
  for arg in "$@"; do
    if [ -n "$take" ]; then template="$arg"; take=""; continue; fi
    [ "$arg" = "-o" ] && take="yes"
    [ "$arg" = "-D" ] && take="yes"
  done
  dir=$(dirname "$template")
  if [ -n "$dir" ] && [ -d "$dir" ]; then
    if [ -n "$STUB_OUTPUT_NAME" ]; then
      dd if=/dev/zero of="$dir/$STUB_OUTPUT_NAME" bs=1 count=0 \
        seek="${STUB_OUTPUT_BYTES:-1024}" 2>/dev/null
    fi
    for pair in $STUB_EXTRA_FILES; do
      name=${pair%%:*}
      bytes=${pair##*:}
      dd if=/dev/zero of="$dir/$name" bs=1 count=0 seek="$bytes" 2>/dev/null
    done
  fi
fi

exit "${STUB_EXIT:-0}"
