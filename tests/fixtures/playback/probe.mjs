/**
 * Walks one playback scenario and prints what it answered.
 *
 * Spawned once per scenario, because the ffprobe binary freezes when
 * src/lib/compress.ts loads. ffprobe itself is a stub the harness wrote,
 * carrying the scenario's answers inline, one per file name, so a file can
 * read as h264 in an mp4 or as nothing readable at all without being real
 * media.
 *
 * A range question needs no file and no stub: it is a header and a size.
 */
import fs from "node:fs/promises";
import path from "node:path";

const scenario = JSON.parse(process.argv[2]);
const root = process.env.PULLBOX_PLAYBACK_DIR;

const absolute = (spelled) =>
  spelled.replace("{{root}}", root).split("/").join(path.sep);

for (const spelled of scenario.folders ?? []) {
  await fs.mkdir(absolute(spelled), { recursive: true });
}

for (const [spelled, file] of Object.entries(scenario.files ?? {})) {
  const target = absolute(spelled);
  await fs.mkdir(path.dirname(target), { recursive: true });
  await fs.writeFile(target, (file.fill ?? "x").repeat(file.bytes ?? 1));
}

const playback = await import("../../../src/lib/playback.ts");

let answer;
if (scenario.ask === "range") {
  const range = playback.parseByteRange(scenario.header ?? null, scenario.size);
  answer = { range };
} else if (scenario.ask === "plan") {
  answer = { plan: await playback.planPlayback(absolute(scenario.file)) };
} else if (scenario.ask === "direct" || scenario.ask === "transcode") {
  const query =
    scenario.segment === undefined
      ? ""
      : `?seg=${encodeURIComponent(scenario.segment)}`;
  const request = new Request(`http://localhost/stream${query}`, {
    headers: scenario.header ? { range: scenario.header } : {},
  });
  const response = await playback.playbackResponse(
    request,
    absolute(scenario.file),
  );
  // The playlist's own lines point back at the path the player is reading
  // from, which is this one.
  answer = {
    status: response.status,
    headers: Object.fromEntries(
      [...response.headers.entries()].map(([name, value]) => [
        name.toLowerCase(),
        value,
      ]),
    ),
    body: await response.text(),
  };
} else {
  throw new Error(`the probe does not know how to ask "${scenario.ask}"`);
}

process.stdout.write(JSON.stringify(answer));
// A re-encoding scenario leaves an encoder running, and a spawned child holds
// this process open. Nothing is waiting on it: the answer is already out.
process.exit(0);
