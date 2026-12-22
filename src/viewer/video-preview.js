// 動画シークバーの吹き出し（#vb-tip）に出すサムネイルプレビューの取得・キャッシュ管理。
// FFmpeg が設定されているときだけ動き、シークバーを素早く往復しても負荷が跳ねないよう
// 時刻の丸め・デバウンス・LRU キャッシュ・ドラッグ中のキャッシュ専用表示を組み合わせる

import { toBytes } from "./media-types.js";

// シークバーを一瞬横切っただけでは FFmpeg を起動しないよう 200ms の待ち時間を置く
export const VIDEO_PREVIEW_DEBOUNCE_MS = 200;
export const VIDEO_PREVIEW_CACHE_MAX = 40;

/**
 * 動画の長さに応じてプレビュー時刻を 1〜5 秒刻みへ丸める（キャッシュヒット率を上げる）
 * @param {number} time
 * @param {number} duration
 * @returns {number}
 */
export function quantizePreviewTime(time, duration) {
  if (!Number.isFinite(time) || time <= 0) return 0;
  const step =
    Number.isFinite(duration) && duration > 0
      ? Math.max(1, Math.min(5, Math.floor(duration / 120) || 1))
      : 1;
  const maxT = Number.isFinite(duration) && duration > 0 ? Math.max(0, duration - 0.1) : time;
  const clamped = Math.min(time, maxT);
  return Math.floor(clamped / step) * step;
}

/**
 * 動画シークバー用のサムネイルプレビュー管理を作る
 * @param {{
 *   invoke: import("../types.d.ts").TauriInvoke,
 *   isEnabled: () => boolean,
 *   debounceMs?: number,
 *   cacheMax?: number,
 *   createObjectURL?: (blob: Blob) => string,
 *   revokeObjectURL?: (url: string) => void,
 * }} options
 */
export function createVideoPreview({
  invoke,
  isEnabled,
  debounceMs = VIDEO_PREVIEW_DEBOUNCE_MS,
  cacheMax = VIDEO_PREVIEW_CACHE_MAX,
  createObjectURL = (blob) => URL.createObjectURL(blob),
  revokeObjectURL = (url) => URL.revokeObjectURL(url),
}) {
  /** @type {Map<string, string>} */
  const cache = new Map();
  /** @type {Map<string, Promise<string | null>>} */
  const inflight = new Map();
  let timer = null;
  let requestToken = 0;
  let generation = 0;
  /** @type {string | null} */
  let pendingKey = null;
  /** @type {((url: string | null) => void) | null} */
  let pendingOnReady = null;

  function touchCache(key, url) {
    if (cache.has(key)) cache.delete(key);
    cache.set(key, url);
    while (cache.size > cacheMax) {
      const oldest = cache.keys().next().value;
      if (oldest === undefined) break;
      const oldUrl = cache.get(oldest);
      cache.delete(oldest);
      if (oldUrl) revokeObjectURL(oldUrl);
    }
  }

  /** @param {string} path @param {number} bucket */
  function fetchThumb(path, bucket) {
    const key = `${path}\0${bucket}`;
    const existing = cache.get(key);
    if (existing) {
      touchCache(key, existing);
      return Promise.resolve(existing);
    }
    const running = inflight.get(key);
    if (running) return running;
    const gen = generation;
    const promise = invoke("video_thumbnail", { path, time: bucket })
      .then((raw) => {
        if (gen !== generation) return null;
        const bytes = toBytes(raw);
        if (!bytes.byteLength) return null;
        const blob = new Blob([/** @type {BlobPart} */ (bytes)], { type: "image/jpeg" });
        const url = createObjectURL(blob);
        touchCache(key, url);
        return url;
      })
      .catch(() => null)
      .finally(() => {
        if (inflight.get(key) === promise) inflight.delete(key);
      });
    inflight.set(key, promise);
    return promise;
  }

  /**
   * 指定時刻のプレビューを要求する。キャッシュ済みなら即座に onReady を呼ぶ
   * @param {{
   *   path: string,
   *   time: number,
   *   duration: number,
   *   cacheOnly?: boolean,
   *   onReady: (url: string | null) => void,
   * }} params
   */
  function request({ path, time, duration, cacheOnly = false, onReady }) {
    if (!path || !isEnabled()) {
      cancel();
      onReady(null);
      return;
    }
    const bucket = quantizePreviewTime(time, duration);
    const key = `${path}\0${bucket}`;
    const cached = cache.get(key);
    if (cached) {
      cancel();
      touchCache(key, cached);
      onReady(cached);
      return;
    }
    if (cacheOnly) {
      cancel();
      onReady(null);
      return;
    }
    // 同じ時刻バケット内でカーソルがわずかに動いたときはデバウンス待ちをリセットしない
    if (pendingKey === key && (timer !== null || inflight.has(key))) {
      pendingOnReady = onReady;
      return;
    }
    clearTimeout(timer);
    timer = null;
    const token = ++requestToken;
    pendingKey = key;
    pendingOnReady = onReady;
    onReady(null);
    timer = setTimeout(async () => {
      timer = null;
      const url = await fetchThumb(path, bucket);
      if (token !== requestToken) return;
      const cb = pendingOnReady;
      pendingKey = null;
      pendingOnReady = null;
      if (url && cb) cb(url);
    }, debounceMs);
  }

  function cancel() {
    clearTimeout(timer);
    timer = null;
    pendingKey = null;
    pendingOnReady = null;
    requestToken++;
  }

  function clear() {
    generation++;
    cancel();
    for (const url of cache.values()) revokeObjectURL(url);
    cache.clear();
    inflight.clear();
  }

  return {
    request,
    cancel,
    clear,
  };
}
