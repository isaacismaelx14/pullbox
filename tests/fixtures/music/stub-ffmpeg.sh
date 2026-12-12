#!/bin/sh
# Stands in for ffmpeg, in the two roles music.ts asks of it.
#
# Reading a cover is the call carrying `image2pipe`: it writes STUB_COVER to
# stdout, where the value is a printf format string, so a scenario can spell
# the magic bytes of a real image without carrying binary through JSON.
#
# Writing tags is the call carrying `-metadata`: the file it is meant to leave
# behind is the last argument, and STUB_WRITTEN_BYTES says how big to make it.
# Zero means the file is created empty, which is its own scenario, and an
# absent value means no file at all.
if [ -n "$STUB_ARGV_FILE" ]; then
  for arg in "$@"; do printf '%s\n' "$arg" >> "$STUB_ARGV_FILE"; done
  printf -- '---\n' >> "$STUB_ARGV_FILE"
fi

reading=""
writing=""
target=""
for arg in "$@"; do
  [ "$arg" = "image2pipe" ] && reading="yes"
  [ "$arg" = "-metadata" ] && writing="yes"
  target="$arg"
done

if [ -n "$reading" ]; then
  [ -n "$STUB_COVER_STDERR" ] && printf '%b\n' "$STUB_COVER_STDERR" >&2
  # A cover larger than the reader's ceiling, for the one scenario about it.
  # Zeros rather than a format string, because the size is the whole point.
  if [ -n "$STUB_COVER_MEGABYTES" ]; then
    dd if=/dev/zero bs=1048576 count="$STUB_COVER_MEGABYTES" 2>/dev/null
    exit 0
  fi
  # shellcheck disable=SC2059
  [ -n "$STUB_COVER" ] && printf "$STUB_COVER"
  exit "${STUB_COVER_EXIT:-0}"
fi

if [ -n "$writing" ]; then
  [ -n "$STUB_WRITE_STDERR" ] && printf '%b\n' "$STUB_WRITE_STDERR" >&2
  if [ -n "$STUB_WRITTEN_BYTES" ] && [ -n "$target" ]; then
    dd if=/dev/zero of="$target" bs=1 count=0 \
      seek="$STUB_WRITTEN_BYTES" 2>/dev/null
  fi
  exit "${STUB_WRITE_EXIT:-0}"
fi

exit 0
