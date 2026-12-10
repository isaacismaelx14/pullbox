/**
 * The external programs Pullbox drives, and how it gets hold of them.
 *
 * yt-dlp and ffmpeg are not part of this repository and never will be. Telling
 * people to install them by hand is the single worst moment in using this app,
 * so the app fetches them itself, into a directory it owns, and uses those
 * copies in preference to anything on the PATH.
 *
 * Fetching rather than bundling is deliberate, for two reasons that pull the
 * same way. yt-dlp goes stale fast — the sites it reads keep changing, and a
 * copy frozen inside an installer stops working weeks after release, which
 * looks to the user like the app broke itself. And the prebuilt ffmpeg
 * everyone uses is a GPL build; shipping it inside an MIT installer would drag
 * the obligations of that licence along with it, while a copy the user's own
 * machine fetches from upstream is simply not ours to redistribute.
 */
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";

export type ToolName = "yt-dlp" | "ffmpeg" | "ffprobe";

export const TOOLS: readonly ToolName[] = ["yt-dlp", "ffmpeg", "ffprobe"];

/** Where a tool is being read from, which is what the setup screen reports. */
export type ToolSource = "managed" | "system" | "missing";

export type ToolState = {
  tool: ToolName;
  source: ToolSource;
  /** What would actually be spawned: an absolute path, or a bare name. */
  command: string;
  /** Only known for a tool that answered; the version line it printed. */
  version: string | null;
};

/**
 * Per-user application data, which is where a program's own copies of things
 * belong on each platform. Not the download folder: that one is the user's
 * library, and binaries have no business in it.
 */
function defaultToolsDir(): string {
  const home = os.homedir();
  if (process.platform === "darwin") {
    return path.join(
      home,
      "Library",
      "Application Support",
      "Pullbox",
      "tools",
    );
  }
  if (process.platform === "win32") {
    const base =
      process.env.LOCALAPPDATA ?? path.join(home, "AppData", "Local");
    return path.join(base, "Pullbox", "tools");
  }
  const base = process.env.XDG_DATA_HOME ?? path.join(home, ".local", "share");
  return path.join(base, "pullbox", "tools");
}

export const TOOLS_DIR = process.env.PULLBOX_TOOLS_DIR?.trim()
  ? process.env.PULLBOX_TOOLS_DIR.trim()
  : defaultToolsDir();

/** Windows will not execute a file without the extension, so it keeps one. */
export function managedPath(tool: ToolName): string {
  return path.join(
    TOOLS_DIR,
    process.platform === "win32" ? `${tool}.exe` : tool,
  );
}

/**
 * Puts the managed directory at the front of this process's PATH.
 *
 * This is how the fetched copies reach the thirteen places that spawn these
 * programs, without rewriting any of them. Resolution then happens in the
 * operating system at spawn time, which matters: a download that finishes
 * during a session takes effect on the next job, where a path captured in a
 * module constant would stay stale until the app was restarted.
 *
 * Prepending a directory that does not exist yet is harmless, so this runs
 * whether or not anything has been installed.
 */
export function ensureToolsOnPath(): void {
  const current = process.env.PATH ?? "";
  const already = current
    .split(path.delimiter)
    .some((part) => part === TOOLS_DIR);
  if (already) return;
  process.env.PATH = current
    ? `${TOOLS_DIR}${path.delimiter}${current}`
    : TOOLS_DIR;
}

/** An explicit path from the environment always wins over a managed copy. */
const OVERRIDES: Record<ToolName, string | undefined> = {
  "yt-dlp": process.env.PULLBOX_YTDLP,
  ffmpeg: process.env.PULLBOX_FFMPEG,
  ffprobe: process.env.PULLBOX_FFPROBE,
};

async function isExecutable(file: string): Promise<boolean> {
  try {
    const stat = await fs.stat(file);
    if (!stat.isFile()) return false;
    // Windows has no execute bit; the extension is the whole story there.
    if (process.platform === "win32") return true;
    await fs.access(file, (await import("node:fs")).constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/**
 * Resolved once per call rather than cached in a module constant, because the
 * answer changes the moment a download finishes and the next job must see it.
 */
export async function resolveTool(tool: ToolName): Promise<string> {
  const override = OVERRIDES[tool]?.trim();
  if (override) return override;

  const managed = managedPath(tool);
  if (await isExecutable(managed)) return managed;

  // Nothing of ours: fall back to the PATH, which is right for anyone who
  // installed these through Homebrew, winget or their distribution.
  return tool;
}

/**
 * Asks the program to identify itself. This doubles as the existence check:
 * a bare name that is not on the PATH fails to spawn with ENOENT, which is
 * exactly the question being asked, and no amount of path guessing answers it
 * as honestly as trying.
 */
/**
 * Per tool, because they disagree. ffmpeg and ffprobe take a single dash and
 * exit 8 on `--version`; yt-dlp takes two and exits 2 on `-version`. Using one
 * flag for all three reports whichever half is installed as missing.
 */
const VERSION_FLAG: Record<ToolName, string> = {
  "yt-dlp": "--version",
  ffmpeg: "-version",
  ffprobe: "-version",
};

function probeVersion(command: string, flag: string): Promise<string | null> {
  return new Promise((resolve) => {
    const child = spawn(command, [flag], {
      stdio: ["ignore", "pipe", "ignore"],
    });
    let out = "";
    const done = (value: string | null) => {
      child.removeAllListeners();
      child.kill();
      resolve(value);
    };
    const timer = setTimeout(() => done(null), 5_000);
    child.stdout.on("data", (chunk: Buffer) => {
      out += chunk.toString();
    });
    child.on("error", () => {
      clearTimeout(timer);
      done(null);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      done(code === 0 ? (out.split("\n")[0]?.trim() ?? null) : null);
    });
  });
}

export async function toolState(tool: ToolName): Promise<ToolState> {
  const command = await resolveTool(tool);
  const version = await probeVersion(command, VERSION_FLAG[tool]);
  const source: ToolSource =
    version === null
      ? "missing"
      : path.isAbsolute(command)
        ? "managed"
        : "system";
  return { tool, source, command, version };
}

export async function toolStates(): Promise<ToolState[]> {
  return Promise.all(TOOLS.map(toolState));
}

export type ToolReport = {
  platform: string;
  /** False where no upstream publishes builds, so the UI must not offer a
   * button that cannot possibly work. */
  supported: boolean;
  tools: ToolState[];
  ready: boolean;
};

/**
 * One answer shared by the API route and the page that renders at launch, so
 * the two can never disagree about whether this machine is ready.
 */
export async function toolReport(): Promise<ToolReport> {
  const { downloadsFor, platformKey } = await import("./tool-sources");
  const tools = await toolStates();
  return {
    platform: platformKey(),
    supported: downloadsFor() !== null,
    tools,
    ready: tools.every((tool) => tool.source !== "missing"),
  };
}
