/**
 * Answers one question about src/lib/gallery.ts or src/lib/video-encoder.ts
 * and prints it as JSON.
 *
 * Spawned once per scenario, for two reasons. GALLERY_BIN and the cookie
 * browser are module constants evaluated at import time, so the environment
 * cannot be varied inside one process. And pickVideoEncoder memoises its
 * answer in a module variable, so a second scenario in the same process would
 * read the first one's encoder instead of probing again.
 *
 * Both modules reach the outside world through one spawn each, answered here
 * by a stub on PATH rather than by the real gallery-dl or ffmpeg. The stub is
 * what makes the interesting cases reachable at all: a post whose first row is
 * gallery-dl's own error, or a build that lists an encoder it cannot run.
 */
const ask = process.argv[2];
const payload = process.argv[3] ? JSON.parse(process.argv[3]) : null;

const fail = (error) => ({
  threw: error instanceof Error ? error.message : String(error),
});

/**
 * One answer, whichever way it went. The memo scenarios ask twice and have to
 * report both answers even when the first one threw: a probe that failed must
 * not be remembered, and the only way to see that is to ask again.
 */
const settle = async (make) => {
  try {
    return { ok: await make() };
  } catch (error) {
    return fail(error);
  }
};

let answer;
try {
  if (ask === "usesGallery") {
    const gallery = await import("../../../src/lib/gallery.ts");
    answer = { ok: gallery.usesGallery(payload.source) };
  } else if (ask === "downloadArgs") {
    const gallery = await import("../../../src/lib/gallery.ts");
    answer = {
      ok: gallery.downloadArgs(payload.url, payload.nums, payload.dir),
    };
  } else if (ask === "galleryBin") {
    const gallery = await import("../../../src/lib/gallery.ts");
    answer = { ok: gallery.GALLERY_BIN };
  } else if (ask === "listItems") {
    const gallery = await import("../../../src/lib/gallery.ts");
    answer = { ok: await gallery.listItems(payload.url) };
  } else if (ask === "pickVideoEncoder") {
    const encoder = await import("../../../src/lib/video-encoder.ts");
    answer = { ok: await encoder.pickVideoEncoder() };
  } else if (ask === "pickTwice") {
    const encoder = await import("../../../src/lib/video-encoder.ts");
    answer = {
      ok: [
        await settle(() => encoder.pickVideoEncoder()),
        await settle(() => encoder.pickVideoEncoder()),
      ],
    };
  } else if (ask === "pickResetPick") {
    const encoder = await import("../../../src/lib/video-encoder.ts");
    const first = await settle(() => encoder.pickVideoEncoder());
    encoder.resetVideoEncoder();
    answer = { ok: [first, await settle(() => encoder.pickVideoEncoder())] };
  } else {
    throw new Error(`the probe does not know how to answer "${ask}"`);
  }
} catch (error) {
  answer = fail(error);
}

process.stdout.write(JSON.stringify(answer));
