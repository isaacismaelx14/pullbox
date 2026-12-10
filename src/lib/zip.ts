/**
 * Just enough of the ZIP format to pull one named file out of an archive.
 *
 * Node ships inflate but no archive reader, and the alternatives were worse
 * than eighty lines: `unzip` is not guaranteed on a minimal Linux image, GNU
 * tar cannot read zip at all, and a dependency for this would be a dependency
 * to keep patched for ever.
 *
 * Read through a file handle rather than into a Buffer: one of the archives
 * this has to open is about two hundred megabytes, and only a few of those
 * bytes are wanted.
 */
import { createHash } from "node:crypto";
import fs from "node:fs/promises";
import zlib from "node:zlib";

const END_OF_CENTRAL_DIRECTORY = 0x06054b50;
const CENTRAL_FILE_HEADER = 0x02014b50;
const LOCAL_FILE_HEADER = 0x04034b50;

/** The comment at the end can be 64 KiB, and the record itself is 22 bytes. */
const TAIL = 66 * 1024;

/** A size or offset of all-ones means the real value lives in a ZIP64 field. */
const ZIP64_SENTINEL = 0xffffffff;

const STORED = 0;
const DEFLATED = 8;

export type ZipEntry = {
  name: string;
  method: number;
  compressedSize: number;
  localHeaderOffset: number;
};

async function readAt(
  handle: fs.FileHandle,
  length: number,
  position: number,
): Promise<Buffer> {
  const buffer = Buffer.alloc(length);
  const { bytesRead } = await handle.read(buffer, 0, length, position);
  if (bytesRead !== length) {
    throw new Error(`the archive ended early at byte ${position}`);
  }
  return buffer;
}

/** Every entry in the central directory, which is the archive's own index. */
export async function listZip(handle: fs.FileHandle): Promise<ZipEntry[]> {
  const { size } = await handle.stat();
  const tailLength = Math.min(size, TAIL);
  const tail = await readAt(handle, tailLength, size - tailLength);

  let end = -1;
  for (let at = tail.length - 22; at >= 0; at--) {
    if (tail.readUInt32LE(at) === END_OF_CENTRAL_DIRECTORY) {
      end = at;
      break;
    }
  }
  if (end < 0) throw new Error("this is not a zip archive");

  const count = tail.readUInt16LE(end + 10);
  const directorySize = tail.readUInt32LE(end + 12);
  const directoryOffset = tail.readUInt32LE(end + 16);
  if (directoryOffset === ZIP64_SENTINEL) {
    throw new Error("zip64 archives are not supported");
  }

  const directory = await readAt(handle, directorySize, directoryOffset);
  const entries: ZipEntry[] = [];
  let at = 0;
  for (let n = 0; n < count; n++) {
    if (at + 46 > directory.length) break;
    if (directory.readUInt32LE(at) !== CENTRAL_FILE_HEADER) break;

    const method = directory.readUInt16LE(at + 10);
    const compressedSize = directory.readUInt32LE(at + 20);
    const nameLength = directory.readUInt16LE(at + 28);
    const extraLength = directory.readUInt16LE(at + 30);
    const commentLength = directory.readUInt16LE(at + 32);
    const localHeaderOffset = directory.readUInt32LE(at + 42);
    const name = directory.toString("utf8", at + 46, at + 46 + nameLength);

    entries.push({ name, method, compressedSize, localHeaderOffset });
    at += 46 + nameLength + extraLength + commentLength;
  }
  return entries;
}

/**
 * Writes one entry's bytes to `destination`.
 *
 * The central directory's name and extra lengths describe the directory's own
 * record, not the local one, so the local header has to be read for its own
 * lengths before the data can be located. Getting this wrong yields a file
 * offset by a few dozen bytes, which inflate then rejects for reasons that
 * look nothing like the actual mistake.
 */
export async function extractZipEntry(
  handle: fs.FileHandle,
  entry: ZipEntry,
  destination: string,
): Promise<void> {
  const header = await readAt(handle, 30, entry.localHeaderOffset);
  if (header.readUInt32LE(0) !== LOCAL_FILE_HEADER) {
    throw new Error(`no local header for ${entry.name}`);
  }
  const nameLength = header.readUInt16LE(26);
  const extraLength = header.readUInt16LE(28);
  const start = entry.localHeaderOffset + 30 + nameLength + extraLength;

  if (entry.compressedSize === ZIP64_SENTINEL) {
    throw new Error("zip64 entries are not supported");
  }
  const raw = await readAt(handle, entry.compressedSize, start);

  let bytes: Buffer;
  if (entry.method === STORED) {
    bytes = raw;
  } else if (entry.method === DEFLATED) {
    bytes = zlib.inflateRawSync(raw);
  } else {
    throw new Error(`unsupported compression method ${entry.method}`);
  }

  await fs.writeFile(destination, bytes);
}

/** The sha256 of a file, as the lowercase hex these checksum files use. */
export async function sha256File(file: string): Promise<string> {
  const hash = createHash("sha256");
  const handle = await fs.open(file, "r");
  try {
    const buffer = Buffer.alloc(1024 * 1024);
    for (;;) {
      const { bytesRead } = await handle.read(buffer, 0, buffer.length, null);
      if (bytesRead === 0) break;
      hash.update(buffer.subarray(0, bytesRead));
    }
  } finally {
    await handle.close();
  }
  return hash.digest("hex");
}
