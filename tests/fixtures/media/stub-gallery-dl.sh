#!/bin/sh
# Stands in for gallery-dl. Records the arguments it was handed, so a scenario
# can pin that --cookies-from-browser is passed exactly when the environment
# names a browser from the allowed list, then answers whatever the scenario
# told it to answer.
if [ -n "$STUB_ARGV_FILE" ]; then
  for arg in "$@"; do printf '%s\n' "$arg" >> "$STUB_ARGV_FILE"; done
fi
[ -n "$STUB_STDOUT" ] && printf '%s' "$STUB_STDOUT"
[ -n "$STUB_STDERR" ] && printf '%s' "$STUB_STDERR" >&2
exit "${STUB_EXIT:-0}"
