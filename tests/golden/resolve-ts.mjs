/**
 * Lets Node's native TypeScript support follow this codebase's extensionless
 * relative imports ("./jobs"), which the bundler resolves but the runtime does
 * not. Without it `youtube-versions` cannot be imported outside Next at all.
 *
 * Synchronous and in-thread, so it costs nothing a loader thread would.
 */
import { registerHooks } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";

const RELATIVE = /^\.{1,2}\//;
const HAS_EXTENSION = /\.[cm]?[jt]s$/;

/** tsconfig maps `@/*` to `./src/*`, and the runtime knows nothing about it. */
const ALIAS = "@/";
const SRC = pathToFileURL(
  path.join(import.meta.dirname, "..", "..", "src") + path.sep,
).href;

registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith(ALIAS)) {
      const spelled = `${SRC}${specifier.slice(ALIAS.length)}`;
      return next(
        HAS_EXTENSION.test(spelled) ? spelled : `${spelled}.ts`,
        context,
      );
    }
    if (RELATIVE.test(specifier) && !HAS_EXTENSION.test(specifier)) {
      try {
        return next(`${specifier}.ts`, context);
      } catch {
        // Fall through: the bare specifier may resolve on its own.
      }
    }
    return next(specifier, context);
  },
});
