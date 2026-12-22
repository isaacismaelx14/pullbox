/**
 * Builds the bytes tests/fixtures/install/cases.json serves, and writes them
 * to tests/fixtures/install/blobs.json.
 *
 * Regenerate with: node tests/fixtures/install/make-fixtures.mjs
 *
 * Separate from cases.json so the scenarios stay hand-written and reviewable:
 * this file owns only the archives and their hashes, which is what a generator
 * is good for. Each blob carries its base64, its sha256 and its length — the
 * hash because the scenarios serve it as a checksum file, and the length
 * because a download's last progress report is pinned against it.
 */
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

import { STORED, DEFLATED, entry, archive } from "../zip/zip-writer.mjs";

const blobs = {};

/**
 * The two programs' own bytes, added as blobs of their own because the
 * scenarios pin the sha256 of what ends up on disk after extraction, and that
 * is this content rather than the archive's.
 */
const FFMPEG = "#!/bin/sh\necho ffmpeg\n";
const FFPROBE = "#!/bin/sh\necho ffprobe\n";

const add = (name, note, bytes) => {
  blobs[name] = {
    note,
    bytes: bytes.length,
    sha256: createHash("sha256").update(bytes).digest("hex"),
    base64: bytes.toString("base64"),
  };
};

/** What a single-file download looks like: the binary itself, no archive. */
add(
  "ytdlp",
  "a bare executable, the shape yt-dlp is published in",
  Buffer.from("#!/bin/sh\necho 'yt-dlp 2026.01.01'\n", "utf8"),
);

/**
 * The shape ffmpeg is published in: both programs inside one archive, under a
 * versioned directory, beside files that are not programs at all.
 *
 * The decoy is the point. `doc/ffmpeg.html` sorts before `bin/ffmpeg` here, so
 * a pattern that matched loosely would find the documentation first and
 * install an HTML file as ffmpeg.
 */
add(
  "pair",
  "two programs and a decoy, under a versioned directory",
  archive([
    entry({
      name: "ffmpeg-7.1/doc/ffmpeg.html",
      content: "<html>not a program</html>\n",
    }),
    entry({ name: "ffmpeg-7.1/bin/ffmpeg", content: FFMPEG }),
    entry({
      name: "ffmpeg-7.1/bin/ffprobe",
      content: FFPROBE,
      method: STORED,
    }),
  ]).bytes,
);

add(
  "ffmpegBin",
  "what ffmpeg's entry yields once extracted",
  Buffer.from(FFMPEG, "utf8"),
);
add(
  "ffprobeBin",
  "what ffprobe's entry yields once extracted",
  Buffer.from(FFPROBE, "utf8"),
);

/**
 * Three programs in one archive. No catalog entry publishes such a thing, and
 * the label's comma branch exists anyway: a break round found that two members
 * cannot tell `join(", ")` from any other separator, because there is only one
 * name before the last.
 */
add(
  "trio",
  "three programs, which is what the comma in a label is for",
  archive([
    entry({ name: "tools-1/bin/yt-dlp", content: "#!/bin/sh\necho yt-dlp\n" }),
    entry({ name: "tools-1/bin/ffmpeg", content: FFMPEG }),
    entry({ name: "tools-1/bin/ffprobe", content: FFPROBE, method: STORED }),
  ]).bytes,
);

add(
  "ytdlpBin",
  "what yt-dlp's entry in the trio yields",
  Buffer.from("#!/bin/sh\necho yt-dlp\n", "utf8"),
);

/** The same archive with one program missing, which has to be said out loud. */
add(
  "noProbe",
  "an archive that carries ffmpeg and no ffprobe",
  archive([
    entry({
      name: "ffmpeg-7.1/bin/ffmpeg",
      content: FFMPEG,
      method: DEFLATED,
    }),
  ]).bytes,
);

const target = path.join(import.meta.dirname, "blobs.json");
fs.writeFileSync(target, `${JSON.stringify({ blobs }, null, 2)}\n`);

for (const [name, blob] of Object.entries(blobs)) {
  console.log(
    `${name.padEnd(10)} ${String(blob.bytes).padStart(4)} bytes  ${blob.sha256.slice(0, 16)}…`,
  );
}
