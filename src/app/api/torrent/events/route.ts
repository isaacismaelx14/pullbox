import { engineErrorStatus, snapshot, type Snapshot } from "@/lib/torrent";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** Fast enough to read as live, slow enough not to hammer the engine. */
const POLL_MS = 800;

/** Keeps an idle connection from being dropped between polls. */
const HEARTBEAT_MS = 15_000;

/**
 * One stream for the whole list, rather than one per torrent as the Downloader
 * does. A torrent's useful state is its place in a swarm, which only makes
 * sense next to the others, and a user with ten torrents should not be holding
 * ten connections open.
 *
 * The engine has no change notification of its own, so this polls it and
 * forwards each snapshot. The payload is the same shape the GET route returns,
 * so the client has one parser.
 */
export async function GET(request: Request) {
  const encoder = new TextEncoder();

  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      let closed = false;
      let poll: ReturnType<typeof setInterval> | null = null;
      let heartbeat: ReturnType<typeof setInterval> | null = null;

      const close = () => {
        if (closed) return;
        closed = true;
        if (poll) clearInterval(poll);
        if (heartbeat) clearInterval(heartbeat);
        try {
          controller.close();
        } catch {
          // Already closed by the runtime.
        }
      };

      const send = (payload: Snapshot | { error: string; status: number }) => {
        if (closed) return;
        try {
          controller.enqueue(
            encoder.encode(`data: ${JSON.stringify(payload)}\n\n`),
          );
        } catch {
          close();
        }
      };

      let inFlight = false;
      const tick = async () => {
        // A slow engine must not queue up requests behind itself.
        if (closed || inFlight) return;
        inFlight = true;
        try {
          send(await snapshot());
        } catch (error) {
          // Reported rather than thrown: the panel shows the engine as absent
          // and keeps the stream open so it recovers on its own if it returns.
          send(engineErrorStatus(error));
        } finally {
          inFlight = false;
        }
      };

      void tick();
      poll = setInterval(() => void tick(), POLL_MS);
      heartbeat = setInterval(() => {
        if (closed) return;
        try {
          controller.enqueue(encoder.encode(": keep-alive\n\n"));
        } catch {
          close();
        }
      }, HEARTBEAT_MS);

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
