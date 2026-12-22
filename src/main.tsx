import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { AppShell } from "./components/app-shell";
import type { Preferences, ToolReport } from "./lib/api-types";
import "./styles.css";

async function read<T>(path: string): Promise<T> {
  const response = await fetch(path);
  if (!response.ok) throw new Error(`${path} answered ${response.status}`);
  return (await response.json()) as T;
}

/**
 * Both answers are waited for before anything is drawn. The nav depends on the
 * focus and the first screen on whether the tools are there, so drawing sooner
 * would flash the wrong nav, or the first-run question, at someone who answered
 * it months ago.
 */
async function start(container: HTMLElement) {
  const root = createRoot(container);
  try {
    const [{ focus }, tools] = await Promise.all([
      read<Preferences>("/api/preferences"),
      read<ToolReport>("/api/tools"),
    ]);
    root.render(
      <StrictMode>
        <AppShell initialFocus={focus} initialTools={tools} />
      </StrictMode>,
    );
  } catch (error) {
    console.error(error);
    root.render(
      <p role="alert" className="m-auto max-w-sm p-6 text-center">
        Pullbox could not start. Quit it and open it again.
      </p>,
    );
  }
}

const container = document.getElementById("root");
if (container) void start(container);
