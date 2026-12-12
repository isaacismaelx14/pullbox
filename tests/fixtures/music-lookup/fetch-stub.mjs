/**
 * A network that answers from the scenario instead of from the internet.
 *
 * Installed on `globalThis` before the module under test is imported, which is
 * the whole reason these modules need no seam of their own: they call `fetch`
 * by its global name at the moment of the call, so replacing it reaches them
 * without a line of their source moving.
 *
 * Every request is recorded. For these three modules the request IS most of
 * the behaviour — which host, which query, which headers, how many calls and
 * in what order — so a fixture that only checked the parsed answer would be
 * missing the half that can leak a user's data or get the client blocked.
 */
export function installFetch(answers) {
  const sent = [];

  globalThis.fetch = async (url, options = {}) => {
    const spelled = String(url);
    const headers = Object.fromEntries(
      Object.entries(options.headers ?? {}).map(([name, value]) => [
        name.toLowerCase(),
        String(value),
      ]),
    );
    sent.push({ url: spelled, headers });

    const answer = (answers ?? []).find((candidate) =>
      spelled.includes(candidate.match),
    );
    if (!answer) {
      // Not a 404: nothing asked for this, and a scenario that reaches an
      // endpoint it never described is a scenario with a hole in it.
      throw new Error(`nothing stubbed for ${spelled}`);
    }
    if (answer.refuse) {
      throw new TypeError("fetch failed");
    }

    // `fill` is how a body larger than a cap is sent without a fixture having
    // to carry it: twelve megabytes of the same byte is a number, not data.
    const body = answer.fill
      ? Buffer.alloc(answer.fill.count, answer.fill.byte ?? 0)
      : answer.bytes === undefined
        ? (answer.body ?? "")
        : Buffer.from(answer.bytes, "base64");

    return new Response(answer.status === 204 ? null : body, {
      status: answer.status ?? 200,
      headers: answer.headers ?? {},
    });
  };

  return sent;
}

/**
 * A clock the scenario moves, and a `setTimeout` that moves it rather than
 * waiting. The rate limiter is built out of both, so this is the only way to
 * watch a one-request-per-second budget being spent without spending the
 * seconds.
 */
export function installClock(start) {
  let now = start;
  const rests = [];

  Date.now = () => now;
  globalThis.setTimeout = (run, delay = 0) => {
    rests.push(delay);
    now += delay;
    // Still a task rather than a call, so the awaiting code resumes the way
    // it would have.
    queueMicrotask(run);
    return 0;
  };

  return {
    rests,
    at: () => now,
    advance: (by) => {
      now += by;
    },
  };
}
