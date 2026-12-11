/**
 * Answers one question about src/lib/tools.ts and prints it as JSON.
 *
 * Spawned once per scenario because TOOLS_DIR and OVERRIDES are module
 * constants evaluated at import time: setting the environment and calling a
 * function cannot work, the value froze when the module loaded. A fresh
 * process is the only way to vary the environment.
 */
const ask = process.argv[2];
const tools = await import("../../../src/lib/tools.ts");

let answer;
if (ask === "TOOLS") {
  answer = tools.TOOLS;
} else if (ask === "TOOLS_DIR") {
  answer = tools.TOOLS_DIR;
} else if (ask.startsWith("managedPath:")) {
  answer = tools.managedPath(ask.slice("managedPath:".length));
} else if (ask === "ensureToolsOnPath") {
  tools.ensureToolsOnPath();
  answer = process.env.PATH ?? "";
} else if (ask.startsWith("resolveTool:")) {
  answer = await tools.resolveTool(ask.slice("resolveTool:".length));
} else if (ask.startsWith("toolState:")) {
  answer = await tools.toolState(ask.slice("toolState:".length));
} else {
  throw new Error(`the probe does not know how to answer "${ask}"`);
}

process.stdout.write(JSON.stringify(answer));
