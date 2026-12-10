import { AppShell } from "@/components/app-shell";
import { readPreferences } from "@/lib/preferences";
import { toolReport } from "@/lib/tools";

/**
 * The focus lives in a file that is written while the app is running, so this
 * page cannot be prerendered at build time — that would bake in whatever was
 * on disk on the build machine, which is nothing.
 */
export const dynamic = "force-dynamic";

/**
 * A server shell over a client window, for two reasons: the nav depends on an
 * answer kept on disk, and whether the external programs are present can only
 * be settled by trying to run them. Read in the browser either would arrive a
 * frame late, and every launch would flash the wrong nav — or the first-run
 * question — at someone who answered it months ago.
 */
export default async function Home() {
  const [{ focus }, tools] = await Promise.all([
    readPreferences(),
    toolReport(),
  ]);
  return <AppShell initialFocus={focus} initialTools={tools} />;
}
