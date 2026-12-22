/**
 * A ZIP writer, byte by byte, shared by the fixtures that need an archive.
 *
 * Hand-built rather than produced by `zip(1)` because no archiver emits an
 * unsupported compression method or a ZIP64 sentinel on request, and those are
 * the branches worth pinning — and because the difference between an entry's
 * local and central extra field has to be deliberate rather than an accident
 * of whichever zip version happened to build it.
 *
 * Extracted from tests/fixtures/zip/make-fixtures.mjs when the tool-install
 * fixtures needed an archive of their own; regenerating the zip cases after
 * the move produced a byte-identical file.
 */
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

export { STORED, DEFLATED, entry, archive };
