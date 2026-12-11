import { ensureReady, listJobs, subscribeAll, type JobView } from "@/lib/jobs";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * One connection for the whole queue.
 *
 * The per-job route is still the right shape for a window watching a single
 * download, but it cannot be the shape for a window watching a list: a browser
 * will hold six connections to this origin and no more, so a stream each would
 * strand most of the queue and the page's own requests behind it.
 *
 * Unlike that route this one never closes itself. A finished job is news like
 * any other, and the connection stays up for whatever is queued next.
 */
export async function GET(request: Request) {
  await ensureReady();

  const encoder = new TextEncoder();

  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      let closed = false;
      let unsubscribe: (() => void) | null = null;
      let heartbeat: ReturnType<typeof setInterval> | null = null;

      const close = () => {
        if (closed) return;
        closed = true;
        unsubscribe?.();
        if (heartbeat) clearInterval(heartbeat);
        try {
          controller.close();
        } catch {
          // Already closed by the runtime.
        }
      };

      const send = (view: JobView) => {
        if (closed) return;
        try {
          controller.enqueue(
            encoder.encode(`data: ${JSON.stringify(view)}\n\n`),
          );
        } catch {
          close();
        }
      };

      // The current state first, so a window that has just connected is not
      // waiting on the next change to learn what is already running.
      for (const job of listJobs()) send(job);

      unsubscribe = subscribeAll(send);

      // Keeps intermediaries from dropping an idle connection during long muxes.
      heartbeat = setInterval(() => {
        if (closed) return;
        try {
          controller.enqueue(encoder.encode(": keep-alive\n\n"));
        } catch {
          close();
        }
      }, 15_000);

      request.signal.addEventListener("abort", close);
    },
  });

  return new Response(stream, {
    headers: {
      "Content-Type": "text/event-stream; charset=utf-8",
      "Cache-Control": "no-cache, no-transform",
      Connection: "keep-alive",
    },
  });
}
