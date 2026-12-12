/**
 * Walks one hls scenario and prints what it answered.
 *
 * Spawned once per scenario, because this module keeps its sessions for the
 * life of the process and the ffmpeg binary freezes when src/lib/compress.ts
 * loads.
 *
 * Two things are patched before the module is imported, and only these two.
 * The clock, so the sixty-second wait for a first segment can be reached
 * without waiting sixty seconds — the deadline and the loop both read it, so
 * moving it forward between the two is what a timeout is. And the timer the
 * idle sweep runs on, which is captured rather than left to fire on its own,
 * so a scenario can say when it runs instead of waiting a minute for it.
 *
 * Both are arguments on the Rust side. A module there is not re-evaluated by a
 * dev-server reload, so the clock and the sweep can simply be handed in.
 */
import fs from "node:fs/promises";
import path from "node:path";

const scenario = JSON.parse(process.argv[2]);
const root = process.env.PULLBOX_HLS_DIR;
const runs = process.env.STUB_RUNS;

const base = 1700000000000;
let moved = 0;
let callsLeft = null;
let jumpBy = 0;

const realNow = Date.now;
Date.now = () => {
  if (callsLeft !== null) {
    if (callsLeft === 0) {
      moved += jumpBy;
      callsLeft = null;
    } else {
      callsLeft -= 1;
    }
  }
  return base + moved;
};

/** The sweep's own callback, held rather than scheduled. */
let sweepCallback = null;
globalThis.setInterval = (fn) => {
  sweepCallback = fn;
  return { unref: () => {} };
};
globalThis.clearInterval = () => {
  sweepCallback = null;
};

const hls = await import("../../../src/lib/hls.ts");

const tidy = (text) =>
  String(text).split(root).join("{{root}}").split(path.sep).join("/");

/** Polls, because the session's own clean-up does not wait to be watched. */
async function goneWithin(target, ms) {
  const deadline = realNow() + ms;
  for (;;) {
    try {
      await fs.stat(target);
    } catch {
      return true;
    }
    if (realNow() >= deadline) return false;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
}

const answers = [];
let session = null;

for (const step of scenario.steps) {
  if (step.args) {
    answers.push(
      hls
        .hlsArgs({
          filePath: step.args.file,
          videoBitrateKbps: step.args.kbps,
          dir: step.args.dir,
        })
        .map(tidy),
    );
  } else if (step.arm) {
    callsLeft = step.arm.afterCalls;
    jumpBy = step.arm.byMs;
  } else if (step.advance !== undefined) {
    moved += step.advance;
  } else if (step.ensure) {
    try {
      session = await hls.ensureSession({
        filePath: path.join(root, step.ensure.file),
        videoBitrateKbps: step.ensure.kbps,
      });
      // Not merely that a playlist exists: that it names a segment. That is
      // the promise — a player sent here finds something to play.
      const playlist = await fs
        .readFile(path.join(session.dir, "index.m3u8"), "utf8")
        .catch(() => "");
      answers.push({
        started: true,
        playlistNamesSegment: playlist.includes(".ts"),
      });
    } catch (error) {
      answers.push({
        started: false,
        error: error instanceof Error ? error.message : String(error),
      });
    }
  } else if (step.write !== undefined) {
    await fs.writeFile(path.join(session.dir, "index.m3u8"), step.write);
    answers.push({ written: true });
  } else if (step.writeSegment) {
    await fs.writeFile(
      path.join(session.dir, step.writeSegment.name),
      step.writeSegment.bytes,
    );
    answers.push({ written: true });
  } else if (step.readPlaylist) {
    // Moved by a millisecond first, so that "was it counted as use" can be
    // answered by the timestamp changing rather than by reaching in and
    // clearing it. Both languages do this, and the same millisecond lands in
    // both.
    moved += 1;
    const before = session.lastAccess;
    const text = await hls.readPlaylist(session, step.readPlaylist.streamPath);
    answers.push({ text, touched: session.lastAccess !== before });
  } else if (step.readSegment) {
    moved += 1;
    const before = session.lastAccess;
    const bytes = await hls.readSegment(session, step.readSegment.name);
    answers.push({
      bytes: bytes === null ? null : Buffer.from(bytes).toString("utf8"),
      length: bytes === null ? null : bytes.byteLength,
      touched: session.lastAccess !== before,
    });
  } else if (step.sweep) {
    if (!sweepCallback) throw new Error("nothing ever scheduled a sweep");
    sweepCallback();
    answers.push({ swept: true });
  } else if (step.untilEncoderStops) {
    // Polled rather than slept through: that the encoder stopped is what
    // matters, not how long the stub took to arrange it.
    const stopped = () => session.child.exitCode !== null;
    const deadline = realNow() + 3000;
    while (!stopped() && realNow() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    answers.push({ stopped: stopped(), failed: session.failed });
  } else if (step.sessions) {
    answers.push({
      live: globalThis.__pullboxHls?.sessions.size ?? 0,
    });
  } else if (step.dirGone) {
    answers.push({ gone: await goneWithin(session.dir, 2000) });
  } else if (step.runs) {
    answers.push({ runs: (await fs.readdir(runs)).length });
  } else if (step.argv) {
    const text = await fs.readFile(
      path.join(runs, String(step.argv.run), "argv"),
      "utf8",
    );
    answers.push(
      text
        .split("\n")
        .filter((line) => line.length > 0)
        .map((line) =>
          tidy(line).replace(
            /pullbox-hls\/[0-9a-f-]{36}/,
            "pullbox-hls/{{id}}",
          ),
        ),
    );
  } else {
    throw new Error(`the probe does not know the step ${JSON.stringify(step)}`);
  }
}

process.stdout.write(JSON.stringify(answers));
// The sessions hold lingering stubs, and nothing is waiting on them.
process.exit(0);
