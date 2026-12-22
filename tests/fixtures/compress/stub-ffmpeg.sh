#!/bin/sh
# Stands in for ffmpeg, in both the roles compress.ts asks of it.
#
# video-encoder probes first: `-encoders` lists the build, and a one-frame
# encode says whether the named encoder actually runs. Those are answered from
# STUB_ENCODERS and STUB_WORKS, same as the media fixture's stub.
#
# The encode itself is answered from STUB_PROGRESS, one `-progress pipe:1`
# block per line with `|` standing in for the newline inside a block, and
# STUB_OUTPUT_BYTES, which decides what lands at the output path. Writing no
# file is a case of its own: ffmpeg exiting cleanly having produced nothing.
for arg in "$@"; do
  if [ "$arg" = "-encoders" ]; then
    printf '%s\n' "$STUB_ENCODERS"
    exit 0
  fi
done

# The one-frame probe passes -f null; a real encode names an output file.
probing=""
for arg in "$@"; do
  [ "$arg" = "null" ] && probing="yes"
done

if [ -n "$probing" ]; then
  want=""
  take=""
  for arg in "$@"; do
    if [ -n "$take" ]; then want="$arg"; take=""; continue; fi
    [ "$arg" = "-c:v" ] && take="yes"
  done
  for ok in $STUB_WORKS; do
    [ "$ok" = "$want" ] && exit 0
  done
  printf 'Unknown encoder %s\n' "$want" >&2
  exit 1
fi

if [ -n "$STUB_ARGV_FILE" ]; then
  for arg in "$@"; do printf '%s\n' "$arg" >> "$STUB_ARGV_FILE"; done
  printf -- '---\n' >> "$STUB_ARGV_FILE"
fi

if [ -n "$STUB_PROGRESS" ]; then
  printf '%s\n' "$STUB_PROGRESS" | while IFS= read -r block; do
    printf '%s\n' "$block" | tr '|' '\n'
  done
fi

[ -n "$STUB_STDERR" ] && printf '%s\n' "$STUB_STDERR" >&2

if [ -n "$STUB_OUTPUT_BYTES" ]; then
  # The output path is the last argument, which is where ffmpeg writes.
  for arg in "$@"; do target="$arg"; done
  dd if=/dev/zero of="$target" bs=1 count=0 seek="$STUB_OUTPUT_BYTES" 2>/dev/null
fi

exit "${STUB_EXIT:-0}"
