/**
 * Walks one music-lookup scenario and prints what it answered.
 *
 * Spawned once per scenario, because all three modules freeze something at
 * import: Deezer and MusicBrainz capture nothing but the agent string reads
 * the environment, the rate limiter parks itself on `globalThis`, and the
 * network and the clock both have to be replaced before any of that runs.
 */
import fs from "node:fs/promises";
import path from "node:path";

import { installClock, installFetch } from "./fetch-stub.mjs";

const scenario = JSON.parse(process.argv[2]);
const root = process.env.PULLBOX_OUTPUT_DIR;

/** Where the memo on disk lives, when a scenario seeds or reads one. */
if (scenario.cached !== undefined) {
  await fs.mkdir(root, { recursive: true });
  await fs.writeFile(
    path.join(root, "lookup-cache.json"),
    JSON.stringify(scenario.cached),
  );
}

const BASE = 1_700_000_000_000;
/** Kept before the clock is replaced, for the one wait that must be real. */
const realNow = Date.now;
const realTimeout = globalThis.setTimeout;
const clock = installClock(BASE);
const sent = installFetch(scenario.answers);

if (scenario.contact !== undefined) {
  process.env.PULLBOX_CONTACT = scenario.contact;
}

/** What went out, with the one header that identifies the client. */
const requests = () =>
  sent.map((request) => ({
    url: request.url,
    agent: request.headers["user-agent"] ?? null,
    accept: request.headers.accept ?? null,
  }));

let answer;
try {
  if (scenario.ask === "deezer") {
    const deezer = await import("../../../src/lib/deezer.ts");
    const suggestions = await deezer.searchRecordings(scenario.query);
    answer = { suggestions, requests: requests() };
  } else if (scenario.ask === "musicbrainz") {
    const mb = await import("../../../src/lib/musicbrainz.ts");
    // A list, because one lookup can never show a one-request-per-second
    // budget being spent.
    const answers = [];
    for (const query of scenario.queries ?? [scenario.query]) {
      answers.push(await mb.lookupRecordings(query));
    }
    answer = {
      suggestions: scenario.queries ? answers : answers[0],
      requests: requests(),
      rests: clock.rests,
    };
  } else if (scenario.ask === "cover") {
    const mb = await import("../../../src/lib/musicbrainz.ts");
    const cover = await mb.fetchCover(scenario.link);
    answer = {
      cover: {
        bytes: cover.bytes.length,
        contentType: cover.contentType,
      },
      requests: requests(),
    };
  } else if (scenario.ask === "lookup") {
    const lookup = await import("../../../src/lib/music-metadata.ts");
    const suggestions = await lookup.lookupRecordings(scenario.query);
    // The memo is written without being awaited: the answer is out before the
    // file is, deliberately, because a failed memo should only cost the next
    // lookup its shortcut. So this waits for it to land rather than assuming
    // it already has — and a scenario that expects no memo waits the whole
    // deadline out before saying so.
    const deadline = realNow() + 2_000;
    let memo = null;
    while (memo === null && realNow() < deadline) {
      memo = await fs
        .readFile(path.join(root, "lookup-cache.json"), "utf8")
        .then((text) => JSON.parse(text))
        .catch(() => null);
      if (memo === null)
        await new Promise((resolve) => realTimeout(resolve, 10));
    }
    answer = {
      suggestions,
      requests: requests(),
      memo: memo === null ? null : Object.keys(memo).sort(),
    };
  } else {
    throw new Error(`the probe does not know how to ask "${scenario.ask}"`);
  }
} catch (error) {
  // A refusal is an answer: these modules are as much about which failures
  // reach the caller as about which lookups succeed.
  answer = { failed: error instanceof Error ? error.message : String(error) };
  if (scenario.ask !== "lookup") answer.requests = requests();
  // The quiet asked for on the way to a refusal is part of the answer: a
  // throttle that is backed off from politely looks the same otherwise.
  if (scenario.ask === "musicbrainz") answer.rests = clock.rests;
}

process.stdout.write(JSON.stringify(answer));
process.exit(0);
