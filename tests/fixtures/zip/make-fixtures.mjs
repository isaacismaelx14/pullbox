/**
 * Builds the ZIP fixtures byte by byte and writes tests/fixtures/zip/cases.json.
 *
 * Hand-built rather than produced by `zip(1)` for three reasons. No archiver
 * emits an unsupported compression method or a ZIP64 sentinel on request, and
 * those are the branches worth pinning. The difference between an entry's
 * local and central extra field has to be deliberate: real archivers happen to
 * produce one, so a fixture that relied on that would pin an accident of
 * whichever zip version built it. And carrying the archives as base64 in JSON
 * keeps them reviewable as text instead of as a binary blob nobody can read in
 * a diff.
 *
 * Offsets below are the ones src/lib/zip.ts reads, and are written out so a
 * reader can check them against the format rather than trust the code.
 */
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";

const LOCAL_SIG = 0x04034b50;
const CENTRAL_SIG = 0x02014b50;
const EOCD_SIG = 0x06054b50;

const STORED = 0;
const DEFLATED = 8;

const u16 = (value) => {
  const b = Buffer.alloc(2);
  b.writeUInt16LE(value);
  return b;
};
const u32 = (value) => {
  const b = Buffer.alloc(4);
  b.writeUInt32LE(value >>> 0);
  return b;
};

const crc32 = (() => {
  const table = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  return (buffer) => {
    let c = 0xffffffff;
    for (const byte of buffer) c = table[(c ^ byte) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
})();

/**
 * One entry. `localExtra` and `centralExtra` are separate on purpose: the
 * central directory describes its own record, so a reader that takes the
 * extra length from there lands a few bytes short of the data.
 */
function entry({
  name,
  content,
  method = DEFLATED,
  localExtra = Buffer.alloc(0),
  centralExtra = Buffer.alloc(0),
  declaredCompressedSize = null,
  declaredMethod = null,
  localSignature = LOCAL_SIG,
}) {
  const body = Buffer.from(content, "utf8");
  const data = method === STORED ? body : zlib.deflateRawSync(body);
  const nameBytes = Buffer.from(name, "utf8");

  const local = Buffer.concat([
    u32(localSignature),
    u16(20), // version needed
    u16(0), // flags
    u16(declaredMethod ?? method),
    u16(0), // mtime
    u16(0), // mdate
    u32(crc32(body)),
    u32(data.length),
    u32(body.length),
    u16(nameBytes.length),
    u16(localExtra.length),
    nameBytes,
    localExtra,
    data,
  ]);

  return {
    name,
    body,
    local,
    method: declaredMethod ?? method,
    compressedSize: declaredCompressedSize ?? data.length,
    centralExtra,
    nameBytes,
    crc: crc32(body),
    uncompressedSize: body.length,
  };
}

function archive(
  entries,
  { comment = Buffer.alloc(0), directoryOffset = null } = {},
) {
  const locals = [];
  const offsets = [];
  let at = 0;
  for (const item of entries) {
    offsets.push(at);
    locals.push(item.local);
    at += item.local.length;
  }

  const centrals = entries.map((item, index) =>
    Buffer.concat([
      u32(CENTRAL_SIG),
      u16(20), // version made by
      u16(20), // version needed
      u16(0), // flags
      u16(item.method), // +10
      u16(0),
      u16(0),
      u32(item.crc),
      u32(item.compressedSize), // +20
      u32(item.uncompressedSize),
      u16(item.nameBytes.length), // +28
      u16(item.centralExtra.length), // +30
      u16(0), // comment length, +32
      u16(0), // disk start
      u16(0), // internal attrs
      u32(0), // external attrs
      u32(offsets[index]), // +42
      item.nameBytes,
      item.centralExtra,
    ]),
  );

  const directory = Buffer.concat(centrals);
  const eocd = Buffer.concat([
    u32(EOCD_SIG),
    u16(0),
    u16(0),
    u16(entries.length), // +8
    u16(entries.length), // +10
    u32(directory.length), // +12
    u32(directoryOffset ?? at), // +16
    u16(comment.length), // +20
    comment,
  ]);

  return {
    bytes: Buffer.concat([...locals, directory, eocd]),
    offsets,
  };
}

/* ------------------------------------------------------------------ */

const archives = {};

/** Two ordinary entries, one of each supported method. */
{
  const stored = entry({
    name: "notes.txt",
    content: "stored bytes\n",
    method: STORED,
  });
  const deflated = entry({
    name: "nested/greeting.txt",
    content:
      "hello from the fixture, repeated so deflate has something to do. ".repeat(
        4,
      ),
  });
  const built = archive([stored, deflated]);
  archives.plain = {
    note: "one STORED entry and one DEFLATED entry, no extra fields",
    base64: built.bytes.toString("base64"),
    entries: [stored, deflated].map((item, index) => ({
      name: item.name,
      method: item.method,
      compressedSize: item.compressedSize,
      localHeaderOffset: built.offsets[index],
    })),
    extract: Object.fromEntries(
      [stored, deflated].map((item) => [item.name, item.body.toString("utf8")]),
    ),
  };
}

/**
 * The trap src/lib/zip.ts documents: the local extra is longer than the
 * central one, so taking the length from the central record puts the read four
 * bytes short and inflate fails for reasons that look nothing like the cause.
 */
{
  const item = entry({
    name: "offset.txt",
    content: "the local extra field is longer than the central one.\n",
    localExtra: Buffer.from([
      0x55, 0x54, 0x05, 0x00, 1, 2, 3, 4, 5, 6, 7, 8, 9,
    ]),
    centralExtra: Buffer.from([0x55, 0x54, 0x01, 0x00, 1, 2, 3, 4, 5]),
  });
  const built = archive([item]);
  archives.localExtraDiffers = {
    note: "local extra is 13 bytes, central extra is 9; reading the wrong one breaks inflate",
    base64: built.bytes.toString("base64"),
    entries: [
      {
        name: item.name,
        method: item.method,
        compressedSize: item.compressedSize,
        localHeaderOffset: built.offsets[0],
      },
    ],
    extract: { [item.name]: item.body.toString("utf8") },
  };
}

/** A 300-byte archive comment, so the end record is not the last thing in the file. */
{
  const item = entry({
    name: "commented.txt",
    content: "found past the comment\n",
  });
  const built = archive([item], { comment: Buffer.alloc(300, 0x20) });
  archives.withComment = {
    note: "300 bytes of archive comment after the end record, which the scan walks back over",
    base64: built.bytes.toString("base64"),
    entries: [
      {
        name: item.name,
        method: item.method,
        compressedSize: item.compressedSize,
        localHeaderOffset: built.offsets[0],
      },
    ],
    extract: { [item.name]: item.body.toString("utf8") },
  };
}

/** No end record anywhere. */
archives.notAZip = {
  note: "plain text, no end-of-central-directory record",
  base64: Buffer.from(
    "this file is not an archive at all.\n".repeat(3),
  ).toString("base64"),
  listThrows: "this is not a zip archive",
};

/** The end record points at the ZIP64 sentinel instead of a real offset. */
{
  const item = entry({
    name: "big.txt",
    content: "pretend this archive is huge\n",
  });
  const built = archive([item], { directoryOffset: 0xffffffff });
  archives.zip64Directory = {
    note: "directory offset is all ones, which means the real value lives in a ZIP64 field",
    base64: built.bytes.toString("base64"),
    listThrows: "zip64 archives are not supported",
  };
}

/** An entry compressed with something neither branch handles. */
{
  const item = entry({
    name: "bzipped.txt",
    content: "compressed some other way\n",
    declaredMethod: 12,
  });
  const built = archive([item]);
  archives.unsupportedMethod = {
    note: "method 12 (bzip2), which this reader does not implement",
    base64: built.bytes.toString("base64"),
    entries: [
      {
        name: item.name,
        method: 12,
        compressedSize: item.compressedSize,
        localHeaderOffset: built.offsets[0],
      },
    ],
    extractThrows: { "bzipped.txt": "unsupported compression method 12" },
  };
}

/** The central directory claims more bytes than the file holds. */
{
  const item = entry({
    name: "short.txt",
    content: "the declared size is a lie\n",
    declaredCompressedSize: 9999,
  });
  const built = archive([item]);
  archives.declaredSizeTooLarge = {
    note: "central directory claims 9999 compressed bytes for a much smaller entry",
    base64: built.bytes.toString("base64"),
    entries: [
      {
        name: item.name,
        method: item.method,
        compressedSize: 9999,
        localHeaderOffset: built.offsets[0],
      },
    ],
    extractThrowsPrefix: { "short.txt": "the archive ended early at byte" },
  };
}

/** A central record whose local header signature is wrong. */
{
  const item = entry({
    name: "headerless.txt",
    content: "no local header here\n",
    localSignature: 0x01020304,
  });
  const built = archive([item]);
  archives.badLocalSignature = {
    note: "the local header signature is garbage, so the entry cannot be located",
    base64: built.bytes.toString("base64"),
    entries: [
      {
        name: item.name,
        method: item.method,
        compressedSize: item.compressedSize,
        localHeaderOffset: built.offsets[0],
      },
    ],
    extractThrows: { "headerless.txt": "no local header for headerless.txt" },
  };
}

const sha256 = ["", "hello\n", "the quick brown fox\n".repeat(100)].map(
  (content) => ({
    content,
    digest: createHash("sha256")
      .update(Buffer.from(content, "utf8"))
      .digest("hex"),
  }),
);

const out = {
  $comment: [
    "Fixtures for src/lib/zip.ts, read by both the TypeScript and the Rust suite.",
    "Regenerate with: node tests/fixtures/zip/make-fixtures.mjs",
    "",
    "Each archive carries its bytes as base64 and what the reader should make of",
    "them. `entries` is listZip's answer; `extract` maps an entry name to the",
    "exact text it yields. The *Throws keys record the message instead, because",
    "half of what this reader has to get right is refusing an archive it cannot",
    "read rather than returning something plausible.",
  ],
  archives,
  sha256,
};

const target = path.join(import.meta.dirname, "cases.json");
fs.writeFileSync(target, `${JSON.stringify(out, null, 2)}\n`);

const names = Object.keys(archives);
console.log(`${names.length} archivos: ${names.join(", ")}`);
for (const [name, spec] of Object.entries(archives)) {
  const bytes = Buffer.from(spec.base64, "base64").length;
  console.log(`  ${name.padEnd(22)} ${String(bytes).padStart(4)} bytes`);
}
console.log(`${sha256.length} casos de sha256File`);
