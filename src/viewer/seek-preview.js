// 画像スライダーの吹き出し（#ib-tip）に出すサムネイルプレビューの読み込み・キャッシュ管理

import { extOf, MIME, toBytes } from "./media-types.js";

// 書庫内画像は元解像度のまま保持せず、吹き出し用の小さなサムネイルへ縮小してキャッシュする
// （Retina 2x でも 160px 表示が鮮明になる大きさ）
export const THUMB_MAX_PX = 320;
export const THUMB_CACHE_MAX = 80;
// スライダー上を素早く通過したときに、途中のページを無駄に展開・デコードしないための待ち時間
export const PREVIEW_DEBOUNCE_MS = 60;

// 吹き出しに並べるエントリ（左から右の順）。
// 本モードで右開きのときは、見開きと同じく後のページを左・前のページを右に置く
export function previewEntries(images, target, showingBook, bookBinding) {
  if (target < 0 || target >= images.length) return [];
  if (!showingBook) return [images[target]];
  const entries = images.slice(target, target + 2);
  return entries.length > 1 && bookBinding === "right" ? [entries[1], entries[0]] : entries;
}

// 同一オリジンの blob URL（書庫から取り出した画像）を canvas で縮小し、
// 軽量なサムネイルの blob URL を返す
function defaultMakeThumbnail(srcUrl, maxPx = THUMB_MAX_PX) {
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.decoding = "async";
    image.onload = () => {
      const w = image.naturalWidth;
      const h = image.naturalHeight;
      if (!w || !h) {
        reject(new Error("サムネイルのサイズを取得できません"));
        return;
      }
      const scale = Math.min(1, maxPx / Math.max(w, h));
      const tw = Math.max(1, Math.round(w * scale));
      const th = Math.max(1, Math.round(h * scale));
      const canvas = document.createElement("canvas");
      canvas.width = tw;
      canvas.height = th;
      const ctx = canvas.getContext("2d");
      if (!ctx) {
        reject(new Error("サムネイルを描画できません"));
        return;
      }
      // 透過画像でも吹き出しの暗い背景になじむよう下地を塗る
      ctx.fillStyle = "#141418";
      ctx.fillRect(0, 0, tw, th);
      ctx.drawImage(image, 0, 0, tw, th);
      canvas.toBlob(
        (blob) => {
          if (!blob) {
            reject(new Error("サムネイルを生成できません"));
            return;
          }
          resolve(URL.createObjectURL(blob));
        },
        "image/jpeg",
        0.82
      );
    };
    image.onerror = () => reject(new Error("サムネイルの読み込みに失敗しました"));
    image.src = srcUrl;
  });
}

export function createSeekPreview({
  invoke,
  convertFileSrc,
  getArchivePath,
  peekBlobUrl,
  getShownEntries,
  makeThumbnail = defaultMakeThumbnail,
  debounceMs = PREVIEW_DEBOUNCE_MS,
  cacheMax = THUMB_CACHE_MAX,
}) {
  // 書庫の縮小サムネイルキャッシュ（entry -> blob URL、挿入順 = LRU 順）
  const thumbCache = new Map();
  // 生成中のエントリ（entry -> Promise<string>）。同じページの重複展開を避ける
  const thumbLoading = new Map();
  // ローカルファイルで一度プレビューしたパス（次回以降は待たずに即表示する）
  const seenLocal = new Set();
  // 書庫やフォルダの切り替え・再読み込みで増やし、古い読み込み結果を捨てる
  let generation = 0;
  // 最新のホバー要求の番号。別のページへ移ったり隠れたりしたら古い結果を反映しない
  let requestToken = 0;
  let debounceTimer = null;

  function clearTimer() {
    if (debounceTimer !== null) {
      clearTimeout(debounceTimer);
      debounceTimer = null;
    }
  }

  function trimThumbCache() {
    for (const [entry, url] of thumbCache) {
      if (thumbCache.size <= cacheMax) break;
      URL.revokeObjectURL(url);
      thumbCache.delete(entry);
    }
  }

  function clear() {
    clearTimer();
    requestToken++;
    generation++;
    for (const url of thumbCache.values()) URL.revokeObjectURL(url);
    thumbCache.clear();
    thumbLoading.clear();
    seenLocal.clear();
  }

  function cancel() {
    clearTimer();
    requestToken++;
  }

  function evict(entry) {
    const cached = thumbCache.get(entry);
    if (cached) {
      URL.revokeObjectURL(cached);
      thumbCache.delete(entry);
    }
    seenLocal.delete(entry);
  }

  function isReady(entries) {
    if (!entries.length) return false;
    if (getArchivePath()) {
      return entries.every((entry) => thumbCache.has(entry));
    }
    const shown = getShownEntries();
    return entries.every((entry) => seenLocal.has(entry) || shown.includes(entry));
  }

  function resolveArchiveThumb(entry) {
    const cached = thumbCache.get(entry);
    if (cached) {
      // LRU 更新
      thumbCache.delete(entry);
      thumbCache.set(entry, cached);
      return Promise.resolve(cached);
    }
    const loading = thumbLoading.get(entry);
    if (loading) return loading;

    const archive = getArchivePath();
    const gen = generation;
    const promise = (async () => {
      // 本体のキャッシュにすでにあるページ（表示中や先読み済み）は再展開しない
      let srcUrl = peekBlobUrl ? peekBlobUrl(entry) : null;
      let ownTempUrl = false;
      if (!srcUrl) {
        const data = await invoke("read_archive_image", { archive, entry });
        if (gen !== generation) {
          throw new Error("書庫が切り替わったためサムネイル読み込みを取りやめました");
        }
        const bytes = toBytes(data);
        srcUrl = URL.createObjectURL(new Blob([bytes], { type: MIME[extOf(entry)] ?? "" }));
        ownTempUrl = true;
      }
      let thumbUrl;
      try {
        thumbUrl = await makeThumbnail(srcUrl, THUMB_MAX_PX);
      } finally {
        // 元画像の一時 URL はサムネイル化が終わったらすぐ解放し、メモリを圧迫しない
        if (ownTempUrl) URL.revokeObjectURL(srcUrl);
      }
      if (gen !== generation) {
        URL.revokeObjectURL(thumbUrl);
        throw new Error("書庫が切り替わったためサムネイルを破棄しました");
      }
      thumbCache.set(entry, thumbUrl);
      trimThumbCache();
      return thumbUrl;
    })().finally(() => {
      if (thumbLoading.get(entry) === promise) thumbLoading.delete(entry);
    });

    thumbLoading.set(entry, promise);
    return promise;
  }

  function resolveEntry(entry) {
    if (!getArchivePath()) {
      seenLocal.add(entry);
      return Promise.resolve(convertFileSrc(entry));
    }
    return resolveArchiveThumb(entry);
  }

  function request(entries, onReady) {
    clearTimer();
    const token = ++requestToken;
    if (!entries.length) return;

    const run = () => {
      Promise.all(entries.map((entry) => resolveEntry(entry).catch(() => null))).then((urls) => {
        if (token !== requestToken) return;
        onReady(urls);
      });
    };

    if (isReady(entries) || debounceMs <= 0) {
      run();
    } else {
      debounceTimer = setTimeout(() => {
        debounceTimer = null;
        run();
      }, debounceMs);
    }
  }

  return {
    clear,
    cancel,
    evict,
    isReady,
    request,
  };
}
