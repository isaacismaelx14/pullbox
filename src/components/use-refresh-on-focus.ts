import { useEffect } from "react";

/**
 * Re-reads what a panel shows whenever the window comes back to the front.
 *
 * Each tool loads its list once and then follows only its own work: the
 * downloader subscribes to the jobs it started and drops the stream when they
 * finish, and the library has nothing but its Refresh button. So a file tagged
 * in one tool, moved in another, or changed on disk outside the app stayed
 * invisible until the panel was unmounted and built again — which is why
 * leaving the tool and coming back was the only way to see it.
 *
 * `refresh` must be stable (useCallback), or the listeners re-bind every render.
 */
export function useRefreshOnFocus(refresh: () => void): void {
  useEffect(() => {
    const run = () => {
      // A focus event also arrives while the window is hidden behind another
      // space; reading only what is on screen keeps idle windows quiet.
      if (document.visibilityState === "visible") refresh();
    };

    window.addEventListener("focus", run);
    document.addEventListener("visibilitychange", run);
    return () => {
      window.removeEventListener("focus", run);
      document.removeEventListener("visibilitychange", run);
    };
  }, [refresh]);
}
