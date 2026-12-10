import { installTools, subscribeInstall } from "@/lib/tool-install";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Starts the download and streams its progress.
 *
 * Server-sent events over the POST response rather than a separate channel:
 * there is exactly one consumer, the screen that asked for it, and a second
 * round trip to find out how the first one is going buys nothing.
 */
export async function POST() {
  const encoder = new TextEncoder();

  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      let closed = false;
      const send = (event: string, data: unknown) => {
        if (closed) return;
        try {
          controller.enqueue(
            encoder.encode(
              `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`,
            ),
          );
        } catch {
          closed = true;
        }
      };

      const unsubscribe = subscribeInstall((progress) =>
        send("progress", progress),
      );

      installTools()
        .then((result) => send("done", result))
        .catch((error: unknown) =>
          send("failed", {
            message: error instanceof Error ? error.message : String(error),
          }),
        )
        .finally(() => {
          unsubscribe();
          closed = true;
          try {
            controller.close();
          } catch {
            // Already gone because the page navigated away mid-download.
          }
        });
    },
  });

  return new Response(stream, {
    headers: {
      "Content-Type": "text/event-stream",
      "Cache-Control": "no-cache, no-transform",
      Connection: "keep-alive",
    },
  });
}
