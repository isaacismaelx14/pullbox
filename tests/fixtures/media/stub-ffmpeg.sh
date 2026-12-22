#!/bin/sh
# Stands in for ffmpeg, answering the two questions video-encoder.ts asks.
#
# -encoders lists what the build was compiled with. Everything else is the
# one-frame probe, which is answered by whether the encoder named after -c:v
# appears in STUB_WORKS. Those two answers being separately controllable is the
# point: it is the only way to reach the case the module exists for, a build
# that advertises an encoder the machine cannot actually run.
for arg in "$@"; do
  if [ "$arg" = "-encoders" ]; then
    [ -n "$STUB_LIST_FAILS" ] && exit 1
    printf '%s\n' "$STUB_ENCODERS"
    exit 0
  fi
done

want=""
take=""
for arg in "$@"; do
  if [ -n "$take" ]; then want="$arg"; take=""; continue; fi
  [ "$arg" = "-c:v" ] && take="yes"
done

if [ -n "$STUB_ARGV_FILE" ]; then printf '%s\n' "$want" >> "$STUB_ARGV_FILE"; fi

for ok in $STUB_WORKS; do
  [ "$ok" = "$want" ] && exit 0
done
printf 'Unknown encoder %s\n' "$want" >&2
exit 1
