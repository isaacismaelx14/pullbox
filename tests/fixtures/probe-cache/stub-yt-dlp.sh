#!/bin/sh
# Stands in for yt-dlp in metadata mode, and claims a number for each run.
#
# The count is the whole point: a cache is only observable through the calls it
# does not make. Each run also answers with a title carrying its own number, so
# a cached answer can be told from a fresh one with the same arguments.
#
# The number is claimed by creating a directory, not by appending to a file and
# counting the lines: appending and counting are two steps, and two runs at
# once both counted two. mkdir fails if the name is taken, in one step, so a
# concurrent pair cannot claim the same number.
n=1
while ! mkdir "$STUB_COUNTER_DIR/$n" 2>/dev/null; do
  n=$((n + 1))
done

if [ -n "$STUB_FAIL_ON" ] && [ "$n" = "$STUB_FAIL_ON" ]; then
  printf 'ERROR: this call was told to fail\n' >&2
  exit 1
fi

printf '{"title":"probe-%s"}\n' "$n"
