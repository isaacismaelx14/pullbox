/**
 * Walks one probe-cache scenario and prints what each step answered.
 *
 * Spawned once per scenario: YTDLP_BIN freezes when src/lib/jobs.ts loads, and
 * the cache itself is a module-level Map that a second scenario would inherit.
 *
 * Two things are faked, and only these two. yt-dlp is a shell stub that counts
 * its own runs, because a cache is observable only through the calls it does
 * not make. And the clock is a function of that count:
 *
 *     now = base + waited + probeMs * runsSoFar
 *
 * which is counted on disk on every Date.now(). That is not a
 * flourish: it means the clock has moved on by the time a probe resolves, so a
 * scenario can tell whether an entry is stamped with the moment the probe was
 * asked or the moment it answered. A frozen clock cannot see the difference,
 * and the difference is a whole probe's worth of time to live.
 */
import { readdirSync } from "node:fs";

const scenario = JSON.parse(process.argv[2]);
const counter = process.env.STUB_COUNTER_DIR;
const { base, probeMs } = scenario.clock;

let waited = 0;
const runs = () => {
  try {
    return readdirSync(counter).length;
  } catch {
    return 0;
  }
};
Date.now = () => base + waited + probeMs * runs();

const { cachedProbe } = await import("../../../src/lib/probe-cache.ts");

const answers = [];
const ask = async (url, source) => {
  try {
    const value = await cachedProbe(url, source ?? null);
    return { title: value.title };
  } catch {
    // Whose message this is belongs to jobs, not to the cache; what the cache
    // owes is that a failure leaves nothing behind.
    return { failed: true };
  }
};

for (const step of scenario.steps) {
  if (step.waitMs !== undefined) {
    waited += step.waitMs;
    continue;
  }

  if (step.fill) {
    for (let index = 0; index < step.fill.count; index += 1) {
      await ask(`${step.fill.prefix}${index}`, step.fill.source);
    }
    answers.push({ filled: step.fill.count, runs: runs() });
    continue;
  }

  if (step.parallel) {
    // Both started before either is awaited: there is no single-flight here,
    // and a port that added one would be a different program.
    const started = step.parallel.map((call) => ask(call.url, call.source));
    const settled = await Promise.all(started);
    answers.push({
      // Sorted: which of two concurrent stub runs reaches the counter first
      // is not something either language decides the same way, and what the
      // scenario is asking is how many ran at all.
      parallel: settled.sort((left, right) =>
        JSON.stringify(left).localeCompare(JSON.stringify(right)),
      ),
      runs: runs(),
    });
    continue;
  }

  answers.push({ ...(await ask(step.url, step.source)), runs: runs() });
}

process.stdout.write(JSON.stringify({ answers }));
