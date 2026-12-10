import {
  ensureReady,
  getJob,
  subscribe,
  toView,
  type JobStatus,
  type JobView,
} from "@/lib/jobs";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const TERMINAL: JobStatus[] = ["done", "error", "canceled"];

export async function GET(
  request: Request,
  context: RouteContext<"/api/jobs/[id]/events">,
) {
  await ensureReady();
  const { id } = await context.params;
  const job = getJob(id);

  if (!job) {
    return new Response("Unknown job.", { status: 404 });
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

      send(toView(job));
      if (TERMINAL.includes(job.status)) {
        close();
        return;
      }

      unsubscribe = subscribe(id, (view) => {
        send(view);
        if (TERMINAL.includes(view.status)) close();
      });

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
