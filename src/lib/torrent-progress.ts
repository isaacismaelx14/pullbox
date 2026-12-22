import type { TorrentView } from "./api-types";

export function torrentPercent(view: TorrentView): number | null {
  if (view.totalBytes <= 0) return null;
  return Math.min(100, (view.progressBytes / view.totalBytes) * 100);
}

export function torrentEta(view: TorrentView): number | null {
  if (view.finished || view.downloadBps <= 0) return null;
  const left = view.totalBytes - view.progressBytes;
  if (left <= 0) return null;
  return left / view.downloadBps;
}
