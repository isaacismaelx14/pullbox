import {
  ensureCompressReady,
  getCompressJob,
  subscribeCompress,
  toCompressView,
  type CompressJobView,
  type CompressStatus,
} from "@/lib/compress";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const TERMINAL: CompressStatus[] = ["done", "error", "ready"];

export async function GET(
  request: Request,
  context: RouteContext<"/api/compress/[id]/events">,
) {
  await ensureCompressReady();
  const { id } = await context.params;
  const job = getCompressJob(id);

  if (!job) {
    return new Response("Unknown file.", { status: 404 });
  }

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

      const send = (view: CompressJobView) => {
        if (closed) return;
        try {
          controller.enqueue(
            encoder.encode(`data: ${JSON.stringify(view)}\n\n`),
          );
        } catch {
          close();
        }
      };

      send(toCompressView(job));
      // "ready" only ends the stream when nothing has been started yet, which
      // is the state a freshly uploaded file sits in.
      if (TERMINAL.includes(job.status)) {
        close();
        return;
      }

      unsubscribe = subscribeCompress(id, (view) => {
        send(view);
        if (view.status === "done" || view.status === "error") close();
      });

      // Keeps intermediaries from dropping the connection during a long encode.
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
