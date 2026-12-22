import { MkvPlayer } from "./mkv-player.js";
import { mergeSettingsEvent, normalizeSettings, SETTINGS_DEFAULTS } from "./settings-defs.js";
import { resolveShortcutAction } from "./shortcut-defs.js";
import { createArchiveCache } from "./viewer/archive-cache.js";
import { audioTrackLabel, audioTrackList, selectedAudioTrack } from "./viewer/audio-tracks.js";
import { chapterMarkerRatios, chapterMenuItem, formatSeekTipText } from "./viewer/chapters.js";
import { createContextMenu } from "./viewer/context-menu.js";
import { createDeleteConfirm } from "./viewer/delete-confirm.js";
import { createMediaSessionController, detectImageMime } from "./viewer/media-session.js";
import {
  ARCHIVE_EXT_FILTER,
  AUDIO_EXT_FILTER,
  baseName,
  extOf,
  formatTime,
  hexToRgba,
  IMAGE_EXT_FILTER,
  isAudioPath,
  isVideoPath,
  MACOS_IMAGE_EXT_FILTER,
  toBytes,
  VIDEO_EXT_FILTER,
} from "./viewer/media-types.js";
import {
  createVideoSeeker,
  DEFAULT_PLAYBACK_RATE,
  formatPlaybackRate,
  isDefaultPlaybackRate,
  playbackRateMenuItem,
  stepPlaybackRate,
} from "./viewer/playback.js";
import { createSeekPreview, previewEntries } from "./viewer/seek-preview.js";
import { createSubtitleController } from "./viewer/subtitles.js";
import { positionBarTip, RANGE_THUMB_PX, rangeRatioAt, syncRangeFill } from "./viewer/tooltips.js";
import { createVideoPreview } from "./viewer/video-preview.js";
import { createWheelController, WHEEL_SEEK_S } from "./viewer/wheel.js";

// sView - minimal frameless image viewer
// withGlobalTauri: true のため window.__TAURI__ からAPIを利用（バンドラ不要）
const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen, emit } = window.__TAURI__.event;
const dialog = window.__TAURI__.dialog;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const app = document.getElementById("app");
const stage = document.getElementById("stage");
const img = /** @type {HTMLImageElement} */ (document.getElementById("image"));
const bookEl = document.getElementById("book");
const bookLeft = /** @type {HTMLImageElement} */ (document.getElementById("book-left"));
const bookRight = /** @type {HTMLImageElement} */ (document.getElementById("book-right"));
const video = /** @type {HTMLVideoElement} */ (document.getElementById("video"));
const videobar = document.getElementById("videobar");
const vbPlay = /** @type {HTMLButtonElement} */ (document.getElementById("vb-play"));
const vbMute = /** @type {HTMLButtonElement} */ (document.getElementById("vb-mute"));
const vbBack = /** @type {HTMLButtonElement} */ (document.getElementById("vb-back"));
const vbFwd = /** @type {HTMLButtonElement} */ (document.getElementById("vb-fwd"));
const vbPrev = /** @type {HTMLButtonElement} */ (document.getElementById("vb-prev"));
const vbNext = /** @type {HTMLButtonElement} */ (document.getElementById("vb-next"));
const vbSeek = /** @type {HTMLInputElement} */ (document.getElementById("vb-seek"));
const vbChapters = document.getElementById("vb-chapters");
const vbVolume = /** @type {HTMLInputElement} */ (document.getElementById("vb-volume"));
const vbTime = document.getElementById("vb-time");
const vbDuration = document.getElementById("vb-duration");
const vbRate = /** @type {HTMLButtonElement} */ (document.getElementById("vb-rate"));
const vbTip = document.getElementById("vb-tip");
const vbTipImg = /** @type {HTMLImageElement} */ (document.getElementById("vb-tip-img"));
const vbTipLabel = document.getElementById("vb-tip-label");
const ibPrev = /** @type {HTMLButtonElement} */ (document.getElementById("ib-prev"));
const ibNext = /** @type {HTMLButtonElement} */ (document.getElementById("ib-next"));
const ibSeek = /** @type {HTMLInputElement} */ (document.getElementById("ib-seek"));
const ibTip = document.getElementById("ib-tip");
const ibTipThumbs = document.getElementById("ib-tip-thumbs");
const ibTipImgA = /** @type {HTMLImageElement} */ (document.getElementById("ib-tip-img-a"));
const ibTipImgB = /** @type {HTMLImageElement} */ (document.getElementById("ib-tip-img-b"));
const ibTipLabel = document.getElementById("ib-tip-label");
const audioBox = document.getElementById("audio");
const artwork = /** @type {HTMLImageElement} */ (document.getElementById("artwork"));
const audioArt = document.getElementById("audio-art");
const audioPanel = document.getElementById("audio-panel");
const audioTitle = document.getElementById("audio-title");
const audioSub = document.getElementById("audio-sub");
const audioProgressFill = document.getElementById("audio-progress-fill");
const placeholder = document.getElementById("placeholder");
const errorBox = document.getElementById("error");
const filenameEl = document.getElementById("filename");
const counterEl = document.getElementById("counter");
const chromeEl = document.getElementById("chrome");
const ctxmenu = document.getElementById("ctxmenu");
const btnMax = /** @type {HTMLButtonElement} */ (document.getElementById("btn-max"));
const confirmEl = document.getElementById("confirm");
const confirmNameEl = document.getElementById("confirm-name");
const confirmSkipEl = /** @type {HTMLInputElement} */ (document.getElementById("confirm-skip"));
const confirmOkEl = /** @type {HTMLButtonElement} */ (document.getElementById("confirm-ok"));

// 現在の設定（settings-defs.js の既定値で開始し、読み込み後に上書きされる）
let settings = { ...SETTINGS_DEFAULTS };
// settings.json を読み終えたか。読み終える前は settings が既定値（「自由に変更」）のままなので、
// ウィンドウの枠を Rust 側へ知らせない（「メディアに合わせる」の人のウィンドウを
// 「自由に変更」の枠へ置き直してしまう）
let settingsReady = false;
let settingsLoaded = false;
/** @type {Record<string, any>} */
let startupDeltas = {};

// macOS だけ閉じるボタンを左上に置く（OS の慣習に合わせる）
const IS_MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
app.classList.toggle("mac", IS_MAC);
const IS_WINDOWS = /Win/.test(navigator.platform || navigator.userAgent);

// フォルダの場合は画像のフルパス、書庫の場合は書庫内のエントリ名（自然順ソート済み）
let images = [];
let index = -1;
// 書庫を開いている場合はそのフルパス。フォルダの場合は null
let archivePath = null;
// フォルダを開いている場合はそのフルパス（監視対象）。書庫の場合は null
let folderPath = null;
// 一覧に並べている種類（"image" / "video" / "audio"。決まっていなければ null）。
// 単体のファイルを開いたらその種類、フォルダ・書庫なら先頭のファイルの種類で、
// 読み直しても変えない
let listKind = null;
// 一覧を読んだ深さ（単体のファイルから開いたら 1 = 直下だけ、フォルダ・書庫は 3）。
// 読み直しと監視も同じ深さで行う
let listDepth = 1;
// 表示名から取り除く先頭部分（書庫では全エントリの共通フォルダ、
// フォルダをサブフォルダごと読んだときは開いたフォルダのパス）
let entryPrefix = "";
// 表示要求の世代。非同期読み込みの結果が古い場合は捨てる
let showToken = 0;
// openPath 要求の世代。前の list_images が遅れて戻ってきても上書きしない
let openToken = 0;
// 削除処理の実行中フラグ（連打・多重実行を防ぐ）
let deleting = false;
// 表示中のものが動画なら true（#image の代わりに #video を使う）
let showingVideo = false;
// 表示中のものが音楽なら true（#video で鳴らし、#audio にアートワークを出す）
let showingAudio = false;
// 動画か音楽（どちらも #video で再生し、再生操作のカードを出す）
let showingMedia = false;
// 本モード（画像を 2 ページずつ並べる）を選んでいるか。保存はせず、起動中だけ覚える。
// 画像の一覧でだけ使え、動画・音楽の一覧を開いたら解く
let bookMode = false;
// 表示中のものが本モードの見開きなら true（#image の代わりに #book を使う）。
// 見開きは images[index]（前のページ）と images[index + 1]（後のページ。最後の 1 枚なら無し）
let showingBook = false;

// 表示中のエントリ（本モードでは見開きの 1〜2 枚）
function shownEntries() {
  if (index < 0 || index >= images.length) return [];
  return showingBook ? images.slice(index, index + 2) : [images[index]];
}

// ---- 書庫内画像の遅延ロード ----
const { clearBlobCache, archiveBlobUrl, peekBlobPromise, entrySrc } = createArchiveCache({
  invoke,
  convertFileSrc,
  getArchivePath: () => archivePath,
  getShownEntries: shownEntries,
});

// ---- スライダーのサムネイルプレビュー ----
const seekPreview = createSeekPreview({
  invoke,
  convertFileSrc,
  getArchivePath: () => archivePath,
  peekBlobPromise,
  getShownEntries: shownEntries,
});

const videoPreview = createVideoPreview({
  invoke,
  isEnabled: () => showingVideo && settings.videoSeekPreview && hasFfmpegConfigured(),
});

// ---- zoom / pan state ----
// mode "fit": ウィンドウにフィット（このときステージはウィンドウドラッグ領域になる）
// mode "zoom": 拡大縮小・パン可能
let mode = "fit";
let scale = 1;
let tx = 0;
let ty = 0;

function setFitMode() {
  mode = "fit";
  img.className = "fit";
  video.className = "fit";
  artwork.className = "fit";
  for (const el of [img, bookEl]) {
    el.style.transform = "";
    el.style.position = "";
  }
  unfreezeImageSize();
  // 動画・音楽の上はクリックで再生 / 一時停止にするので、ウィンドウのドラッグ領域にしない
  // （押したまま動かしたときは自分で startWindowDrag() を呼ぶ）
  if (showingMedia) stage.removeAttribute("data-tauri-drag-region");
  else stage.setAttribute("data-tauri-drag-region", "");
  stage.classList.remove("panning");
}

// ---- ウィンドウのサイズ変更中は画像を据え置く ----
// ドラッグの間じゅう画像を拡大縮小し直すと、そのたびに描き直しになって重く、
// 絵がちらついて見える（角を引っ張って縦横が同時に変わるときに目立つ）。
// 端・角のどこを引っ張っても、マウスを離してウィンドウの大きさが決まるまでは
// 画像・動画・アートワークの大きさを変えず、離してから合わせ直す
// （ウィンドウサイズの設定によらない）
let frozenSize = false;
// 画像を切り替えて自分でウィンドウを合わせ直したあと、手で変えたのではないと
// みなす時間。この間は据え置かず、ウィンドウと一緒に画像も合わせる
const SELF_RESIZE_MS = 400;
let selfResizedAt = 0;

function freezeImageSize() {
  if (frozenSize || mode !== "fit" || !mediaSize()) return;
  const el = mediaEl();
  const rect = el.getBoundingClientRect();
  if (!rect.width || !rect.height) return;
  el.style.width = `${rect.width}px`;
  el.style.height = `${rect.height}px`;
  el.classList.add("frozen");
  frozenSize = true;
}

function unfreezeImageSize() {
  frozenSize = false;
  for (const el of [img, video, artwork, bookEl]) {
    el.style.width = "";
    el.style.height = "";
    el.classList.remove("frozen");
  }
  layoutArtwork();
  layoutBook();
}

// アートワークの箱を、実際に描かれる絵の大きさにする。
// object-fit のままだと箱が枠いっぱいに広がり、角の丸めが絵ではなく箱に掛かってしまう
function layoutArtwork() {
  if (!showingAudio || frozenSize) return;
  const { naturalWidth: w, naturalHeight: h } = artwork;
  const pad = getComputedStyle(audioArt);
  const boxW = audioArt.clientWidth - parseFloat(pad.paddingLeft) - parseFloat(pad.paddingRight);
  const boxH = audioArt.clientHeight - parseFloat(pad.paddingTop) - parseFloat(pad.paddingBottom);
  if (!w || !h || !artwork.complete || boxW <= 0 || boxH <= 0) {
    artwork.style.width = "";
    artwork.style.height = "";
    return;
  }
  const s = Math.min(boxW / w, boxH / h);
  artwork.style.width = `${w * s}px`;
  artwork.style.height = `${h * s}px`;
}

// ---- 本モードの見開き ----
// 表示する 2 ページ（最後の 1 枚だけのときは 1 ページ）の要素
function bookPages() {
  return [bookLeft, bookRight].filter((el) => !el.hidden);
}

// 見開きの実寸。2 ページを高い方のページの高さにそろえて横に並べた大きさ。
// 最後の 1 ページだけのときも、もう 1 ページ分（同じ幅）の空きを含めた見開きの大きさにする
// （1 ページだけをウィンドウいっぱいに大きく出さず、見開きのまま片側を空ける）。
// まだ読み込めていなければ null
function bookSize() {
  const pages = bookPages();
  if (!pages.length || pages.some((el) => !el.complete || !el.naturalWidth)) return null;
  const height = Math.max(...pages.map((el) => el.naturalHeight));
  const width = pages.reduce((sum, el) => sum + (el.naturalWidth * height) / el.naturalHeight, 0);
  return { width: pages.length === 1 ? width * 2 : width, height };
}

// 見開きの箱の大きさを決める（中のページは高さ 100% で、縦横比のまま幅が決まる）。
// フィット表示ならウィンドウに収まる大きさ、拡大中は実寸にして倍率は transform で掛ける
function layoutBook() {
  if (!showingBook || frozenSize) return;
  const size = bookSize();
  if (!size) {
    // 読み込み中。実寸のままだとウィンドウからはみ出して見えるので、何も出さない
    bookEl.style.width = "0px";
    bookEl.style.height = "0px";
    return;
  }
  const s =
    mode === "zoom"
      ? 1
      : Math.min(stage.clientWidth / size.width, stage.clientHeight / size.height);
  bookEl.style.width = `${size.width * s}px`;
  bookEl.style.height = `${size.height * s}px`;
}

new ResizeObserver(() => layoutBook()).observe(stage);

function releaseBookPages() {
  for (const el of [bookLeft, bookRight]) el.removeAttribute("src");
}

// 拡大縮小する要素とその実寸（本モードは見開き全体を 1 枚の絵として扱う）
function zoomEl() {
  return showingBook ? bookEl : img;
}

function zoomNaturalSize() {
  if (showingBook) return bookSize();
  return img.src && img.naturalWidth
    ? { width: img.naturalWidth, height: img.naturalHeight }
    : null;
}

// 動画・音楽は拡大縮小しない（常にウィンドウに合わせて表示する）
function enterZoomMode() {
  if (mode === "zoom" || showingMedia) return;
  const natural = zoomNaturalSize();
  if (!natural) return;
  // 据え置き中なら先に戻す（据え置きの大きさから倍率を出すと二重にかかる）
  unfreezeImageSize();
  // フィット表示の <img> は箱がウィンドウ全体で、絵は object-fit: contain で中に収まっている。
  // 箱ではなく実際に描かれている絵の大きさと位置から倍率を出す
  // （見開きの箱は layoutBook() が絵の大きさにしているので、箱がそのまま絵になる）
  const el = zoomEl();
  const rect = el.getBoundingClientRect();
  if (!rect.width || !rect.height) return;
  scale = Math.min(rect.width / natural.width, rect.height / natural.height);
  tx = rect.left + (rect.width - natural.width * scale) / 2;
  ty = rect.top + (rect.height - natural.height * scale) / 2;
  mode = "zoom";
  if (showingBook) layoutBook();
  else img.className = "";
  el.style.position = "absolute";
  el.style.left = "0";
  el.style.top = "0";
  stage.removeAttribute("data-tauri-drag-region");
  stage.classList.add("panning");
  applyTransform();
}

function applyTransform() {
  zoomEl().style.transform = `translate(${tx}px, ${ty}px) scale(${scale})`;
}

function zoomAt(cx, cy, factor) {
  enterZoomMode();
  if (mode !== "zoom") return;
  const next = Math.min(30, Math.max(0.03, scale * factor));
  const f = next / scale;
  tx = cx - (cx - tx) * f;
  ty = cy - (cy - ty) * f;
  scale = next;
  applyTransform();
}

function zoomTo(target) {
  enterZoomMode();
  if (mode !== "zoom") return;
  const cx = window.innerWidth / 2;
  const cy = window.innerHeight / 2;
  const f = target / scale;
  tx = cx - (cx - tx) * f;
  ty = cy - (cy - ty) * f;
  scale = target;
  applyTransform();
}

// ---- display ----
// エラーと案内（端に到達したなど）を同じ場所に出す。kind で色だけ変える。
// ms を省くと、案内は 1.5 秒、エラーは 4 秒で消える
let toastTimer = null;

function showToast(message, kind, ms = undefined) {
  errorBox.textContent = String(message);
  errorBox.classList.toggle("notice", kind === "notice");
  errorBox.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (errorBox.hidden = true), ms ?? (kind === "notice" ? 1500 : 4000));
}

function showError(message) {
  showToast(message, "error");
}

let lastWindowTitle = "sView";

function syncWindowTitle(title) {
  if (title === lastWindowTitle) return;
  lastWindowTitle = title;
  appWindow.setTitle(title).catch(() => {});
}

function updateChrome() {
  if (index < 0 || !images.length) {
    app.classList.add("no-image");
    filenameEl.textContent = "";
    counterEl.textContent = "";
    syncWindowTitle("sView");
    return;
  }
  app.classList.remove("no-image");
  // 書庫内やサブフォルダまで読んだフォルダは同名ファイルが別フォルダに並びうるので、
  // 共通フォルダ（開いたフォルダ）を除いた相対パスで表示する
  // （単一フォルダの書庫なら結果的にファイル名だけになる）。
  // 本モードでは見開きの 2 枚をページ順に並べる
  const shown = shownEntries();
  const name = shown.map(entryLabel).join(" ＋ ");
  filenameEl.textContent = archivePath ? `${baseName(archivePath)} / ${name}` : name;
  filenameEl.title = shown
    .map((entry) => (archivePath ? `${archivePath} :: ${entry}` : entry))
    .join("\n");
  counterEl.textContent =
    shown.length > 1
      ? `${index + 1}-${index + shown.length} / ${images.length}`
      : `${index + 1} / ${images.length}`;
  // 前後のファイルへのボタン（端では押せない）。
  // 画像は画像の操作カード、動画・音楽は再生操作カードのボタンを使う
  ibPrev.disabled = index === 0;
  ibNext.disabled = index + shown.length >= images.length;
  vbPrev.disabled = index === 0;
  vbNext.disabled = index === images.length - 1;
  syncMediaSessionActions();
  syncImageSeek();
  // スライダーのドラッグ中は IPC 連発を避け、離したタイミングでタイトルを合わせる
  if (!imageSeekDragging) syncWindowTitle(`${baseName(images[index])} - sView`);
}

// 一覧の 1 件の表示名。書庫内やサブフォルダまで読んだフォルダでは共通フォルダを除いた相対パス
function entryLabel(entry) {
  return entryPrefix && entry.startsWith(entryPrefix)
    ? entry.slice(entryPrefix.length)
    : baseName(entry);
}

// 読み込み途中の先読み画像。別のページへ移ったときに不要なデコードを中断できるように保持する
/** @type {Map<string, HTMLImageElement>} */
const preloadingImages = new Map();

/** @param {Set<string> | null} [keepUrls] */
function cancelPreloads(keepUrls = null) {
  for (const [url, el] of preloadingImages) {
    if (keepUrls?.has(url)) continue;
    el.onload = null;
    el.onerror = null;
    el.removeAttribute("src");
    preloadingImages.delete(url);
  }
}

function preloadNeighbors() {
  if (!settings.preload || images.length < 2 || showingMedia) {
    cancelPreloads();
    return;
  }
  /** @type {Set<string> | null} */
  const keepUrls = archivePath ? null : new Set();
  // 本モードでは次の見開き（2 枚）と前の見開き（2 枚）
  for (const off of showingBook ? [2, 3, -1, -2] : [1, -1]) {
    // 端で折り返さないので、範囲外は先読みしない
    const i = index + off;
    if (i < 0 || i >= images.length) continue;
    // 動画・音楽は大きいので先読みしない
    if (!archivePath && (isVideoPath(images[i]) || isAudioPath(images[i]))) continue;
    if (archivePath) {
      // 先読みも 1 件ずつ。失敗しても表示には影響させない
      archiveBlobUrl(images[i]).catch(() => {});
    } else {
      const url = convertFileSrc(images[i]);
      keepUrls.add(url);
      if (preloadingImages.has(url)) continue;
      const pre = new Image();
      pre.decoding = "async";
      const done = () => {
        pre.onload = null;
        pre.onerror = null;
        if (preloadingImages.get(url) === pre) preloadingImages.delete(url);
      };
      pre.onload = done;
      pre.onerror = done;
      preloadingImages.set(url, pre);
      pre.src = url;
    }
  }
  cancelPreloads(keepUrls);
}

// 表示中の要素（画像か動画。音楽ならアートワーク、本モードなら見開きの箱）
function mediaEl() {
  if (showingAudio) return artwork;
  if (showingBook) return bookEl;
  return showingVideo ? video : img;
}

// 表示中の画像・動画の実寸（本モードは見開き全体）。まだ分からなければ null。
// 音楽はアートワークの実寸に加えて、周りの余白と曲名の帯の大きさ（px で固定。
// ウィンドウの大きさによらない）を extraWidth / extraHeight で返す。
// 「メディアに合わせる」では Rust 側がこの分を除いた残りをアートワークの縦横比に合わせる
// （固定の分を今のウィンドウ幅で比率に直して縦横比に混ぜると、直前のウィンドウの形に
// 引きずられ、同じ曲でも開き直すたびに大きさが少しずつ変わってしまう）
function mediaSize() {
  if (showingAudio) {
    const { naturalWidth: w, naturalHeight: h } = artwork;
    if (!w || !h || !artwork.complete) return null;
    const pad = getComputedStyle(audioArt);
    return {
      width: w,
      height: h,
      extraWidth: parseFloat(pad.paddingLeft) + parseFloat(pad.paddingRight),
      extraHeight: parseFloat(pad.paddingTop) + audioPanel.offsetHeight,
    };
  }
  if (showingBook) return bookSize();
  const [width, height] = showingVideo
    ? [video.videoWidth, video.videoHeight]
    : [img.naturalWidth, img.naturalHeight];
  return width && height ? { width, height } : null;
}

// 読み込みが終わってからでないと画像の実寸が分からないので、
// ウィンドウサイズ合わせと起動時倍率はここでまとめて行う。
// 高速にページ送りしたときに未完了の load リスナーが溜まらないよう 1 件だけ保持する
/** @type {(() => void) | null} */
let pendingImageReady = null;
/** @type {(() => void) | null} */
let pendingArtworkReady = null;

function clearPendingImageReady() {
  if (pendingImageReady) {
    img.removeEventListener("load", pendingImageReady);
    pendingImageReady = null;
  }
}

function clearPendingArtworkReady() {
  if (pendingArtworkReady) {
    artwork.removeEventListener("load", pendingArtworkReady);
    pendingArtworkReady = null;
  }
}

function onImageReady(run) {
  clearPendingImageReady();
  if (img.complete && img.naturalWidth) {
    run();
    return;
  }
  const handler = () => {
    pendingImageReady = null;
    run();
  };
  pendingImageReady = handler;
  img.addEventListener("load", handler, { once: true });
}

function onArtworkReady(run) {
  clearPendingArtworkReady();
  if (artwork.complete && artwork.naturalWidth) {
    run();
    return;
  }
  const handler = () => {
    pendingArtworkReady = null;
    run();
  };
  pendingArtworkReady = handler;
  artwork.addEventListener("load", handler, { once: true });
}

// 動画の実寸（videoWidth / videoHeight）が確定したときにウィンドウを合わせる。
// macOS の WKWebView（特に MSE 再生や FFmpeg フォールバック）では loadedmetadata の
// 時点でまだ 0×0 のままだったり、後から resize イベントで解像度が確定したりするため、
// loadedmetadata と resize の両方で拾う
let lastFittedVideo = "";

function fitVideoIfReady() {
  if (!showingVideo || !video.videoWidth || !video.videoHeight) return;
  const key = `${showToken}:${video.videoWidth}x${video.videoHeight}`;
  if (key === lastFittedVideo) return;
  lastFittedVideo = key;
  fitWindowToImage();
}
video.addEventListener("loadedmetadata", fitVideoIfReady);
video.addEventListener("resize", fitVideoIfReady);

function fitsToImage() {
  return settings.windowSizeMode === "image";
}

// 表示中のファイルの種類（何も開いていなければ null）。
// 本モードはウィンドウの大きさ・位置を画像とは別に覚えるので "book" とする
function shownKind() {
  if (index < 0) return null;
  if (showingVideo) return "video";
  if (showingAudio) return "audio";
  return showingBook ? "book" : "image";
}

// 表示する種類とウィンドウのサイズの設定を Rust 側へ知らせる。ウィンドウの大きさ・位置は
// 「自由に変更」では種類によらず 1 つ、「メディアに合わせる」では種類ごとに覚えていて、
// 使う枠が変わったところでその枠の大きさ・位置へ戻る（戻したら true で解決する）。
// 最大化中・全画面中・最小化中は戻せないので、元に戻ったところでもう一度呼ぶ
// （onResizeSettled / フォーカスを得たとき）。
// 縦横比合わせ（fitWindowToImage）はその後に行うので、終わるのを待てるよう覚えておく
let windowKindSync = Promise.resolve(false);

function invokeWindowKind() {
  if (!settingsReady) return Promise.resolve(false);
  return invoke("set_window_kind", { kind: shownKind(), fit: fitsToImage() })
    .catch(() => false)
    .then((placed) => !!placed);
}

function syncWindowKind() {
  if (!settingsReady) return Promise.resolve(false);
  // 枠の大きさへ戻すのは自分で変えたもの（据え置かずに一緒に合わせる）
  selfResizedAt = Date.now();
  windowKindSync = invokeWindowKind().then((placed) => {
    selfResizedAt = Date.now();
    return placed;
  });
  return windowKindSync;
}

// 使う枠の姿へ戻せていなかった分を戻し、戻したら縦横比を合わせ直す
// （最大化・全画面・最小化から元に戻ったとき）。戻さなかったら縦横比の固定だけかけ直す
async function catchUpWindowKind() {
  if (await syncWindowKind()) await fitWindowToImage();
  else await syncAspectLock();
}

// フォーカスを得たときの確かめ。たいていは何もしないので、自分で変えた印（selfResizedAt）は
// 付けない（付けると、非アクティブのウィンドウの端を掴んでそのまま引っ張ったときに、
// 最初のうち画像を据え置かなくなる）
async function catchUpWindowKindOnFocus() {
  windowKindSync = invokeWindowKind();
  if (await windowKindSync) {
    selfResizedAt = Date.now();
    await fitWindowToImage();
  }
}

// 「メディアに合わせる」のとき、ウィンドウの縦横比を表示中の画像に固定する。
// 以後は端や角をドラッグしている最中も Rust 側が縦横比を保つ。
// 「自由に変更」や画像を開いていないときは解除する
function syncAspectLock() {
  const size = fitsToImage() && index >= 0 ? mediaSize() : null;
  return invoke("set_aspect_lock", {
    ratio: size ? size.width / size.height : null,
    extraWidth: size?.extraWidth ?? 0,
    extraHeight: size?.extraHeight ?? 0,
  }).catch(() => {});
}

// 「メディアに合わせる」のとき、余白が出ないようウィンドウを画像の縦横比に合わせる。
// 大きさ（広さ）は Rust 側が覚えていて、手でサイズを変えたときだけ変わる
async function fitWindowToImage() {
  await windowKindSync;
  await syncAspectLock();
  if (!fitsToImage()) return;
  const size = mediaSize();
  if (!size) return;
  // 自分で変えている間の印。サイズ変更の通知は invoke の前後どちらでも届きうる
  selfResizedAt = Date.now();
  try {
    await invoke("fit_window_to_image", size);
  } catch (e) {
    showError(e);
  }
  selfResizedAt = Date.now();
}

// 設定「画像を開いたときの表示」が等倍なら 100% で表示する
function applyStartupZoom() {
  if (settings.startupZoom === "actual") zoomTo(1);
}

async function show() {
  if (index < 0 || index >= images.length) return;
  const token = ++showToken;
  // 前の動画・音楽は必ず止めて手放す（再生を続けさせない・ファイルを掴んだままにしない）
  unloadVideo();
  // 曲の終わりから次の曲へ進んだときは、設定にかかわらず続けて再生する
  const continuing = continuePlayback;
  continuePlayback = false;
  const wasAudio = showingAudio;
  // 書庫の中の動画・音楽は一覧に出てこないので、常にファイルとして開ける
  showingVideo = !archivePath && isVideoPath(images[index]);
  showingAudio = !archivePath && isAudioPath(images[index]);
  showingMedia = showingVideo || showingAudio;
  showingBook = bookMode && !showingMedia;
  app.classList.toggle("video", showingVideo);
  app.classList.toggle("audio", showingAudio);
  video.hidden = !showingVideo;
  audioBox.hidden = !showingAudio;
  img.hidden = showingMedia || showingBook;
  bookEl.hidden = !showingBook;
  syncWindowKind();
  setFitMode();
  placeholder.hidden = true;
  updateChrome();
  syncInfoWindow();
  if (showingMedia) {
    clearPendingImageReady();
    cancelPreloads();
    img.removeAttribute("src");
    releaseBookPages();
    // 音楽どうしの移動ではタグとアートワークが揃ってから 1 回で更新する（空表示のちらつきを防ぐ）
    if (!showingAudio || !wasAudio) {
      mediaSession.updateMetadata({ title: baseName(images[index]) });
    }
    syncMediaSessionPlayback();
    const autoplay = continuing || (showingAudio ? settings.audioAutoplay : settings.videoAutoplay);
    loadVideo(images[index], autoplay, token);
    if (showingAudio) {
      loadAudioInfo(images[index], token);
    } else {
      setArtwork(null);
      loadSubtitles(images[index], token);
      loadVideoMetadata(images[index], token);
      fitVideoIfReady();
    }
    return;
  }
  mediaSession.clear();
  clearPendingArtworkReady();
  setArtwork(null);
  if (showingBook) {
    clearPendingImageReady();
    await showBook(token);
    if (token === showToken) preloadNeighbors();
    return;
  }
  releaseBookPages();
  try {
    const src = await entrySrc(images[index]);
    if (token !== showToken) return; // 既に別の画像へ移動している
    img.src = src;
    onImageReady(async () => {
      if (token !== showToken) return;
      // 表示中の画像の読み込みが終わってから前後を先読みする（高速めくり中の競合・無駄な展開を防ぐ）
      preloadNeighbors();
      await fitWindowToImage();
      if (token !== showToken) return;
      applyStartupZoom();
    });
  } catch (e) {
    if (token === showToken) showError(e);
    return;
  }
}

img.addEventListener("error", () => {
  if (img.src) showError(`読み込みに失敗しました: ${baseName(images[index] ?? "")}`);
});

// 画像の表示に使う URL（書庫の中なら取り出して blob URL にする）
// 読み込みが終わる（失敗も含む）のを待つ
/** @returns {Promise<void>} */
function imageSettled(el) {
  return new Promise((resolve) => {
    if (el.complete) {
      resolve();
      return;
    }
    const done = () => {
      el.removeEventListener("load", done);
      el.removeEventListener("error", done);
      resolve();
    };
    el.addEventListener("load", done, { once: true });
    el.addEventListener("error", done, { once: true });
  });
}

// 見開きの [前のページ, 後のページ] を置く要素。
// 左開き（横書きの本など）は前のページが左、右開き（日本の漫画など）は前のページが右
function bookPageEls() {
  return settings.bookBinding === "right" ? [bookRight, bookLeft] : [bookLeft, bookRight];
}

// 本モードの見開きを表示する。最後の 1 枚だけが残ったときは 1 ページだけ出す
async function showBook(token) {
  img.removeAttribute("src");
  let srcs;
  try {
    srcs = await Promise.all(shownEntries().map(entrySrc));
  } catch (e) {
    if (token === showToken) showError(e);
    return;
  }
  if (token !== showToken) return; // 既に別のページへ移動している
  bookPageEls().forEach((el, i) => {
    el.hidden = !srcs[i];
    if (srcs[i]) el.src = srcs[i];
    else el.removeAttribute("src");
  });
  // 最後の 1 ページだけのときは、前のページの側に寄せて後のページの側を空ける
  // （左開きなら左に置いて右を空け、右開きなら右に置いて左を空ける）
  bookEl.classList.toggle("single-end", srcs.length === 1 && settings.bookBinding === "right");
  // 読み込むまでは大きさが分からないので、箱をいったん空にする（実寸ではみ出さないように）
  layoutBook();
  await Promise.all(bookPages().map(imageSettled));
  if (token !== showToken) return;
  layoutBook();
  await fitWindowToImage();
  if (token !== showToken) return;
  applyStartupZoom();
}

for (const el of [bookLeft, bookRight]) {
  el.addEventListener("error", () => {
    if (!showingBook || !el.getAttribute("src")) return;
    const entry = shownEntries()[bookPageEls().indexOf(el)];
    showError(`読み込みに失敗しました: ${baseName(entry ?? "")}`);
  });
}

// ---- 動画 ----
// 再生は OS の WebView 任せ（Windows: WebView2 / macOS: WKWebView）。
// macOS では MKV の詰め直しと、AV1 ハードウェアデコーダを持たない機種での AV1 変換のみ自前で行う
const SEEK_STEP_S = 5;
// ↑ ↓ で変える音量の幅（0〜1）
const VOLUME_STEP = 0.05;
// ↑ ↓ を押し続けている間は保存をまとめる（押すたびに settings.json を書かない）
const VOLUME_SAVE_DELAY_MS = 500;
let volumeSaveTimer = null;
const volumeSaveKeys = new Set();
// シークバーをつかんでいる間は、再生位置でつまみを動かさない
let seekDragging = false;

function resetPlaybackRate() {
  if (video.defaultPlaybackRate !== DEFAULT_PLAYBACK_RATE) {
    video.defaultPlaybackRate = DEFAULT_PLAYBACK_RATE;
  }
  if (video.playbackRate !== DEFAULT_PLAYBACK_RATE) {
    video.playbackRate = DEFAULT_PLAYBACK_RATE;
  }
}

async function loadVideo(path, autoplay, token) {
  video.loop = mediaLoop();
  resetPlaybackRate();
  setVolume(mediaVolume());
  video.muted = mediaMuted();
  videoFallbackAutoplay = autoplay;
  ffmpegFallbackPath = null;
  if (usesMkvPlayer(path)) {
    startMkvPlayer(path, { autoplay });
    syncVideoBar();
    return;
  }
  if (IS_MAC && showingVideo && MkvPlayer.isSupported()) {
    syncVideoBar();
    let needsStream = false;
    try {
      needsStream = await invoke("video_needs_stream", { path });
    } catch {
      needsStream = false;
    }
    if (token !== showToken) return;
    if (needsStream) {
      startMkvPlayer(path, { autoplay });
      syncVideoBar();
      return;
    }
  }
  video.src = convertFileSrc(path);
  syncVideoBar();
  if (autoplay) playVideo();
}

// ---- MKV・AV1・FFmpeg ストリーム ----
// macOS の WKWebView は MKV を再生できず、M1 / M2 世代では AV1 も再生できない。
// Rust 側で fragmented MP4 へ詰め直し（必要なら rav1d + VideoToolbox で変換）して MSE で再生する。
// また、ユーザーが FFmpeg 連携を設定している場合、OS や既存のリマックス経路で再生できない
// 動画コーデックは FFmpeg によるリアルタイム変換へフォールバックする
let mkvPlayer = null;
let videoFallbackAutoplay = false;
/** @type {string | null} */
let ffmpegFallbackPath = null;
// MKV / FFmpeg の知らせ・エラーを出しておく長さ（文が長いので、ふつうの案内より長く出す）
const MKV_NOTICE_MS = 4000;

function hasFfmpegConfigured() {
  return typeof settings.ffmpegPath === "string" && settings.ffmpegPath.trim().length > 0;
}

function usesMkvPlayer(path) {
  return IS_MAC && extOf(path) === "mkv";
}

/**
 * @param {string} path
 * @param {{
 *   autoplay?: boolean,
 *   audio?: number,
 *   startTime?: number,
 *   playbackRate?: number,
 *   useFfmpeg?: boolean,
 *   videoCopy?: boolean,
 * }} [options]
 */
function startMkvPlayer(path, options = {}) {
  const {
    autoplay = false,
    audio,
    startTime,
    playbackRate,
    useFfmpeg = false,
    videoCopy = false,
  } = options;
  const player = new MkvPlayer(video, path, {
    audio,
    startTime,
    playbackRate,
    useFfmpeg,
    videoCopy,
    canFfmpegAudio: hasFfmpegConfigured(),
    play: autoplay ? playVideo : null,
    onAudioFallback: (targetAudio) => {
      if (mkvPlayer !== player || !hasFfmpegConfigured() || !MkvPlayer.isSupported()) {
        return false;
      }
      if (ffmpegFallbackPath === path) return false;
      ffmpegFallbackPath = path;
      mkvPlayer = null;
      startMkvPlayer(path, {
        autoplay,
        audio: targetAudio,
        startTime,
        playbackRate,
        useFfmpeg: true,
        videoCopy: true,
      });
      showToast("音声を FFmpeg で変換して再生しています", "notice", MKV_NOTICE_MS);
      return true;
    },
    onError: (e) => {
      if (mkvPlayer !== player) return;
      // 通常の MKV リマックス等で開けなかった動画は、FFmpeg が設定されていれば 1 回だけフォールバックする
      if (
        !useFfmpeg &&
        showingVideo &&
        hasFfmpegConfigured() &&
        ffmpegFallbackPath !== path &&
        MkvPlayer.isSupported()
      ) {
        ffmpegFallbackPath = path;
        player.destroy();
        mkvPlayer = null;
        startMkvPlayer(path, { autoplay, audio, startTime, playbackRate, useFfmpeg: true });
        showToast("FFmpeg で変換しながら再生しています", "notice", MKV_NOTICE_MS);
        return;
      }
      player.destroy();
      mkvPlayer = null;
      showError(`${e?.message ?? e}: ${baseName(path)}`);
    },
    onNotice: (message) => {
      if (mkvPlayer === player) showToast(message, "notice", MKV_NOTICE_MS);
    },
  });
  mkvPlayer = player;
  player.start();
}

// MKV / FFmpeg の音声を選び直す。音声は 1 本だけ流しているので、今の位置から開き直す
function switchMkvAudio(n) {
  const old = mkvPlayer;
  const track = old?.audioTracks[n];
  if (!track || track.enabled || track.disabled) return;
  const startTime = video.currentTime;
  const autoplay = !video.paused && !video.ended;
  const playbackRate = video.playbackRate;
  const useFfmpeg = !!old.options.useFfmpeg || !!track.needsFfmpeg;
  const videoCopy = !!track.needsFfmpeg || !!old.options.videoCopy;
  old.destroy();
  startMkvPlayer(old.path, {
    autoplay,
    audio: n,
    startTime,
    playbackRate,
    useFfmpeg,
    videoCopy,
  });
}

// 設定「動画が終わったら」「曲が終わったら」（"next" / "repeat" / "stop"）
function mediaEnd() {
  return showingAudio ? settings.audioEnd : settings.videoEnd;
}

// 繰り返し再生するか（「同じ動画 / 曲を繰り返す」のとき）
function mediaLoop() {
  return mediaEnd() === "repeat";
}

// 動画・音楽のシーク（コマ送り・相対シーク・シークバー操作）を調停し、
// video.seeking 中の連続代入によるデコード中断・やり直し（GPU 負荷の急増）を防ぐ
const videoSeeker = createVideoSeeker({
  video,
  canStepFrame: () => showingVideo && (video.paused || video.ended),
  canSeek: () => showingMedia,
});

// src を外して読み込み直すと、WebView はファイルを手放す
// （Windows では再生中のファイルをゴミ箱へ送れないことがあるため）
function unloadVideo() {
  lastFittedVideo = "";
  videoSeeker.reset();
  clearSubtitles();
  clearVideoMetadata();
  videoPreview.clear();
  ffmpegFallbackPath = null;
  if (mkvPlayer) {
    mkvPlayer.destroy();
    mkvPlayer = null;
  }
  resetPlaybackRate();
  seekDragging = false;
  if (!video.getAttribute("src")) return;
  video.pause();
  video.removeAttribute("src");
  video.load();
}

// 音楽は動画より音が大きいことが多いので、同じ音量つまみの位置でも実際の音量を半分にする
// （つまみ・↑ ↓ キー・保存する値は 0〜100%。100% のとき素材の音量の半分で鳴る）
const AUDIO_VOLUME_GAIN = 0.5;

function volumeGain() {
  return showingAudio ? AUDIO_VOLUME_GAIN : 1;
}

// つまみ上の音量（0〜1）と、<video> 要素に入れる実際の音量の変換
function getVolume() {
  return video.volume / volumeGain();
}

function setVolume(v) {
  video.volume = Math.min(1, Math.max(0, v)) * volumeGain();
}

// 音量と消音は動画と音楽で別々に保存する（音量は 0〜100%）
function volumeKey() {
  return showingAudio ? "audioVolume" : "videoVolume";
}

function mediaVolume() {
  const v = Number(settings[volumeKey()]);
  return Number.isFinite(v) ? Math.min(1, Math.max(0, v / 100)) : 1;
}

function muteKey() {
  return showingAudio ? "audioMuted" : "videoMuted";
}

function mediaMuted() {
  return Boolean(settings[muteKey()]);
}

function playVideo() {
  // 再生できなかったときも、勝手に消音したり音量を下げたりせず前回の音量・消音状態を保つ
  video.play().catch(() => {});
}

function togglePlay() {
  if (!showingMedia) return;
  if (video.paused || video.ended) playVideo();
  else video.pause();
}

function toggleMute() {
  if (!showingMedia) return;
  video.muted = !video.muted;
  settings[muteKey()] = video.muted;
  saveSettings(muteKey());
}

function seekBy(seconds, repeat = false) {
  if (!showingMedia || !Number.isFinite(video.duration)) return;
  if (videoSeeker.seekBy(seconds, repeat) !== null) syncVideoProgress();
  // どこまで動いたかが見えるよう、再生操作を出す
  showChrome();
}

function setPlaybackRate(rate) {
  if (!showingMedia) return;
  video.defaultPlaybackRate = rate;
  video.playbackRate = rate;
  syncVideoBar();
  showChrome();
}

function changePlaybackRate(delta) {
  if (!showingMedia) return;
  const next = stepPlaybackRate(video.playbackRate, delta);
  if (next === video.playbackRate) {
    showChrome();
    return;
  }
  setPlaybackRate(next);
}

// 一時停止中の動画だけ 1 コマ戻し / 送りする（絵の確認を邪魔しないようクロームは出さない）。
// video.seeking 中は新しいシークを発行せず、押しっぱなしは間引き・連打は seeked 時にまとめて反映する
function stepFrame(delta, repeat = false) {
  videoSeeker.stepFrame(delta, repeat);
}

function changeVolumeBy(delta) {
  if (!showingMedia) return;
  const volume = Math.min(1, Math.max(0, Math.round((getVolume() + delta) * 100) / 100));
  setVolume(volume);
  settings[volumeKey()] = Math.round(volume * 100);
  // 音量を上げたら消音も解く（再生バーの音量つまみと同じ扱い）
  if (delta > 0 && video.muted) {
    video.muted = false;
    settings[muteKey()] = false;
    volumeSaveKeys.add(muteKey());
  }
  // 待っている間に動画と音楽を行き来しても、変えた方の音量をどちらも保存する
  volumeSaveKeys.add(volumeKey());
  clearTimeout(volumeSaveTimer);
  volumeSaveTimer = setTimeout(() => {
    saveSettings(...volumeSaveKeys);
    volumeSaveKeys.clear();
  }, VOLUME_SAVE_DELAY_MS);
  // 音量つまみで結果が見えるよう、再生操作を出す
  showChrome();
}

// 再生操作カードの前回の表示状態（timeupdate のたびに変わらない DOM を書き換えないための差分判定）
/** @type {boolean | null} */
let lastVbPaused = null;
/** @type {boolean | null} */
let lastVbMuted = null;
let lastVbVolume = "";
let lastVbDuration = "";
let lastVbTime = "";
let lastVbSeek = "";
let lastAudioProgress = "";

function syncVideoProgress() {
  const duration = video.duration;
  const displayTime = videoSeeker.pendingTime() ?? video.currentTime;
  const ratio =
    duration > 0 && Number.isFinite(duration) && Number.isFinite(displayTime)
      ? Math.min(1, Math.max(0, displayTime / duration))
      : 0;
  // 音楽再生時の細い進捗バーはクローム非表示中にも見えるため、音楽のときだけ差分更新する
  if (showingAudio) {
    const width = `${(ratio * 100).toFixed(2)}%`;
    if (width !== lastAudioProgress) {
      lastAudioProgress = width;
      audioProgressFill.style.width = width;
    }
  }
  // クロームが隠れている間は #videobar の DOM を触らない（表示される瞬間に同期する）
  if (!chromeVisible && !chromeEl.contains(document.activeElement)) return;
  const timeText = formatTime(displayTime);
  if (timeText !== lastVbTime) {
    lastVbTime = timeText;
    vbTime.textContent = timeText;
  }
  if (!seekDragging) {
    const seekVal = String(Math.round(ratio * 1000));
    if (seekVal !== lastVbSeek) {
      lastVbSeek = seekVal;
      vbSeek.value = seekVal;
      syncRangeFill(vbSeek);
    }
  }
}

function syncVideoBar() {
  const paused = video.paused || video.ended;
  if (paused !== lastVbPaused) {
    lastVbPaused = paused;
    videobar.classList.toggle("paused", paused);
    vbPlay.title = paused ? "再生 (Space)" : "一時停止 (Space)";
    vbPlay.setAttribute("aria-label", paused ? "再生" : "一時停止");
  }
  const muted = video.muted || video.volume === 0;
  if (muted !== lastVbMuted) {
    lastVbMuted = muted;
    videobar.classList.toggle("muted", muted);
    vbMute.title = muted ? "消音を解除 (M)" : "消音 (M)";
    vbMute.setAttribute("aria-label", muted ? "消音を解除" : "消音");
  }
  const volVal = String(Math.round(getVolume() * 100));
  if (volVal !== lastVbVolume) {
    lastVbVolume = volVal;
    vbVolume.value = volVal;
    syncRangeFill(vbVolume);
  }
  const durationText = formatTime(video.duration);
  if (durationText !== lastVbDuration) {
    lastVbDuration = durationText;
    vbDuration.textContent = durationText;
  }
  const showRate = showingMedia && !isDefaultPlaybackRate(video.playbackRate);
  if (vbRate.hidden !== !showRate) vbRate.hidden = !showRate;
  if (showRate) {
    const rateText = formatPlaybackRate(video.playbackRate);
    if (vbRate.textContent !== rateText) vbRate.textContent = rateText;
  }
  syncVideoProgress();
}

video.addEventListener("timeupdate", syncVideoProgress);
video.addEventListener("seeked", () => {
  videoSeeker.onSeeked();
  syncVideoProgress();
});
video.addEventListener("play", () => videoSeeker.clearPendingFrameSteps());
video.addEventListener("emptied", () => videoSeeker.reset());

for (const type of [
  "play",
  "pause",
  "ended",
  "durationchange",
  "volumechange",
  "ratechange",
  "emptied",
]) {
  video.addEventListener(type, syncVideoBar);
}

// ---- OS メディアキー・再生コントロール連携（Media Session API） ----
const mediaSession = createMediaSessionController({
  seekStep: SEEK_STEP_S,
  onPlay: () => {
    if (showingMedia) playVideo();
  },
  onPause: () => {
    if (showingMedia) video.pause();
  },
  onStop: () => {
    if (!showingMedia) return;
    videoSeeker.reset();
    video.pause();
    if (Number.isFinite(video.duration)) video.currentTime = 0;
  },
  onPrev: () => stepMediaFromSession(-1),
  onNext: () => stepMediaFromSession(1),
  onSeekBy: (seconds) => {
    if (videoSeeker.seekBy(seconds, false) !== null) syncVideoProgress();
  },
  onSeekTo: (time) => {
    if (videoSeeker.seekTo(time) !== null) syncVideoProgress();
  },
});

function syncMediaSessionActions() {
  mediaSession.updateActions({
    active: showingMedia,
    canPrev: index > 0,
    canNext: index >= 0 && index < images.length - 1,
  });
}

function syncMediaSessionPlayback() {
  mediaSession.updatePlaybackState({
    active: showingMedia,
    paused: video.paused || video.ended,
    duration: video.duration,
    currentTime: video.currentTime,
    playbackRate: video.playbackRate,
  });
}

function stepMediaFromSession(delta) {
  if (!showingMedia || !confirmEl.hidden) return;
  const next = index + delta;
  if (next < 0 || next >= images.length) return;
  // 再生中に OS のメディアキーで前後のファイルへ移ったら、そのまま再生を続ける
  continuePlayback = !video.paused && !video.ended;
  index = next;
  show();
}

for (const type of [
  "play",
  "playing",
  "pause",
  "ended",
  "loadedmetadata",
  "durationchange",
  "seeked",
  "ratechange",
  "emptied",
]) {
  video.addEventListener(type, syncMediaSessionPlayback);
}

video.addEventListener("error", () => {
  if (!showingMedia || !video.getAttribute("src")) return;
  const path = images[index] ?? "";
  const name = baseName(path);
  const kind = showingAudio ? "音楽ファイル" : "動画";
  // 3: デコードできない / 4: 形式に対応していない。どちらも OS 側の再生機能の問題
  const code = video.error?.code;
  if (
    (code === 3 || code === 4) &&
    showingVideo &&
    !mkvPlayer &&
    path &&
    ffmpegFallbackPath !== path &&
    hasFfmpegConfigured() &&
    MkvPlayer.isSupported()
  ) {
    ffmpegFallbackPath = path;
    const playbackRate = video.playbackRate;
    // 元ファイルのハンドルを手放してから MSE 再生へ切り替える
    video.pause();
    video.removeAttribute("src");
    video.load();
    startMkvPlayer(path, {
      autoplay: videoFallbackAutoplay,
      playbackRate,
      useFfmpeg: true,
    });
    showToast("FFmpeg で変換しながら再生しています", "notice", MKV_NOTICE_MS);
    return;
  }
  showError(
    code === 3 || code === 4
      ? `この${kind}は再生できません（OS が対応していない形式です）: ${name}`
      : `${kind}を読み込めませんでした: ${name}`
  );
});

// ---- 動画メタデータ（チャプター・FFmpeg 音声トラック・テキスト字幕一覧） ----
/** @type {import("./types.d.ts").VideoChapter[]} */
let videoChapters = [];
/** @type {import("./types.d.ts").RemuxAudioTrack[]} */
let ffmpegAudioTracks = [];

function renderChapterMarkers() {
  if (!showingVideo || videoChapters.length === 0) {
    if (vbChapters.childElementCount > 0) vbChapters.replaceChildren();
    return;
  }
  vbChapters.replaceChildren();
  const ratios = chapterMarkerRatios(videoChapters, video.duration);
  for (const r of ratios) {
    const mark = document.createElement("span");
    mark.className = "vb-chapter-mark";
    mark.style.left = `${(r * 100).toFixed(3)}%`;
    vbChapters.appendChild(mark);
  }
}

function clearVideoMetadata() {
  videoChapters = [];
  ffmpegAudioTracks = [];
  renderChapterMarkers();
}

function jumpToChapter(start) {
  if (!showingVideo || !Number.isFinite(start)) return;
  videoSeeker.reset();
  video.currentTime = Math.max(0, start);
  syncVideoProgress();
}

// FFmpeg が設定されているときだけ、非同期で 1 回ヘッダを読んでチャプター・音声・字幕一覧を取得する
async function loadVideoMetadata(path, token) {
  clearVideoMetadata();
  if (!hasFfmpegConfigured()) return;
  try {
    const meta = await invoke("video_metadata", { path });
    if (token !== showToken) return;
    videoChapters = meta.chapters ?? [];
    ffmpegAudioTracks = meta.audioTracks ?? [];
    renderChapterMarkers();
    setFfmpegSubtitleTracks(path, meta.subtitleTracks ?? [], token);
  } catch (e) {
    console.warn("動画メタデータを取得できませんでした", e);
  }
}

video.addEventListener("loadedmetadata", renderChapterMarkers);
video.addEventListener("durationchange", renderChapterMarkers);

// ---- 音声の切り替え（副音声） ----
function currentAudioTrackList() {
  const native = audioTrackList(showingVideo, mkvPlayer, video);
  if (native?.length) return native;
  if (showingVideo && !mkvPlayer && ffmpegAudioTracks.length > 1) {
    const defIdx = ffmpegAudioTracks.findIndex((t) => t.default);
    const active = defIdx >= 0 ? defIdx : 0;
    return ffmpegAudioTracks.map((t, i) => ({
      label: t.name ?? "",
      language: t.language ?? "",
      codec: t.codec,
      enabled: i === active,
      disabled: false,
    }));
  }
  return native;
}

// 選んだ 1 つだけを有効にする（複数を有効にすると重ねて鳴る WebView がある）。
// WebView が audioTracks を出さない環境でも、FFmpeg 連携時は映像無変換＋音声変換で切り替える
function selectAudioTrack(n) {
  if (mkvPlayer) {
    switchMkvAudio(n);
    return;
  }
  const native = video.audioTracks;
  if (native && n >= 0 && n < native.length) {
    for (let i = 0; i < native.length; i++) native[i].enabled = i === n;
    return;
  }
  const path = images[index];
  if (
    showingVideo &&
    path &&
    n >= 0 &&
    n < ffmpegAudioTracks.length &&
    hasFfmpegConfigured() &&
    MkvPlayer.isSupported()
  ) {
    const startTime = video.currentTime;
    const autoplay = !video.paused && !video.ended;
    const playbackRate = video.playbackRate;
    video.pause();
    video.removeAttribute("src");
    video.load();
    startMkvPlayer(path, {
      autoplay,
      audio: n,
      startTime,
      playbackRate,
      useFfmpeg: true,
      videoCopy: true,
    });
    showToast("音声を FFmpeg で切り替えました", "notice", MKV_NOTICE_MS);
  }
}

// ---- 字幕 ----
const subtitleCtl = createSubtitleController({
  video,
  invoke,
  isCurrentToken: (token) => token === showToken,
});
const { clearSubtitles, loadSubtitles, setFfmpegSubtitleTracks, subtitleMenuItem } = subtitleCtl;

// ---- 音楽 ----
// 再生は動画と同じ #video で行い（映像は出さない）、代わりにアートワークと曲名を出す。
// アートワークはタグに埋め込まれたもの → 同じフォルダの cover.jpg など → 既定の絵の順
const DEFAULT_ARTWORK = "audio-artwork.svg";
// 曲の終わりから次の曲へ進むときだけ true（次の show() で再生を始める）
let continuePlayback = false;
// 表示中のアートワークの blob URL（差し替えるときに解放する）
let artworkUrl = null;

function setArtwork(url) {
  if (artworkUrl) URL.revokeObjectURL(artworkUrl);
  artworkUrl = url?.startsWith("blob:") ? url : null;
  if (url) artwork.src = url;
  else artwork.removeAttribute("src");
}

artwork.addEventListener("load", layoutArtwork);
new ResizeObserver(layoutArtwork).observe(audioArt);

// 埋め込みのアートワークが壊れていて表示できないときは既定の絵に替える
artwork.addEventListener("error", () => {
  if (showingAudio && artwork.getAttribute("src") !== DEFAULT_ARTWORK) {
    setArtwork(DEFAULT_ARTWORK);
    mediaSession.clearArtwork();
  }
});

async function loadAudioInfo(path, token) {
  // タグが読めるまではファイル名を出しておく
  audioTitle.textContent = baseName(path);
  audioSub.textContent = "";
  const [info, bytes] = await Promise.all([
    invoke("audio_info", { path }).catch(() => null),
    invoke("audio_artwork", { path })
      .then(toBytes)
      .catch(() => null),
  ]);
  if (token !== showToken) return; // 既に別のファイルへ移動している
  const title = info?.title || baseName(path);
  audioTitle.textContent = title;
  audioSub.textContent = [info?.artist, info?.album].filter(Boolean).join(" — ");
  const artworkType = bytes?.length ? detectImageMime(bytes) : "";
  const url = bytes?.length
    ? URL.createObjectURL(new Blob([bytes], artworkType ? { type: artworkType } : undefined))
    : DEFAULT_ARTWORK;
  // 前の blob URL を解放（setArtwork）する前に新しいメタデータへ差し替える
  mediaSession.updateMetadata({
    title,
    artist: info?.artist || "",
    album: info?.album || "",
    artworkSrc: bytes?.length ? url : "",
    artworkType,
  });
  setArtwork(url);
  onArtworkReady(() => {
    if (token === showToken) fitWindowToImage();
  });
}

// 次に再生するファイルの位置。一覧は同じ種類だけなので通常は隣のファイルだが、
// 念のため表示中と別の種類は飛ばす。無ければ -1（最後まで来ても先頭には戻らない）
function nextMediaIndex() {
  const sameKind = showingAudio ? isAudioPath : isVideoPath;
  for (let i = index + 1; i < images.length; i++) {
    if (sameKind(images[i])) return i;
  }
  return -1;
}

// 設定「動画が終わったら」「曲が終わったら」が「次の〜へ進む」なら、次のファイルを続けて再生する
video.addEventListener("ended", () => {
  if (!showingMedia || mediaEnd() !== "next") return;
  const next = nextMediaIndex();
  if (next < 0) return;
  index = next;
  continuePlayback = true;
  show();
});

// ボタンは押したらフォーカスを外す（Space が「ボタンを押す」にならないように）
vbPlay.addEventListener("click", () => {
  togglePlay();
  vbPlay.blur();
});
vbMute.addEventListener("click", () => {
  toggleMute();
  vbMute.blur();
});
vbPrev.addEventListener("click", () => {
  step(-1);
  vbPrev.blur();
});
vbNext.addEventListener("click", () => {
  step(1);
  vbNext.blur();
});
vbBack.addEventListener("click", () => {
  seekBy(-SEEK_STEP_S);
  vbBack.blur();
});
vbFwd.addEventListener("click", () => {
  seekBy(SEEK_STEP_S);
  vbFwd.blur();
});
vbRate.addEventListener("click", () => {
  setPlaybackRate(DEFAULT_PLAYBACK_RATE);
  vbRate.blur();
});

function finishVideoSeekDrag() {
  if (!seekDragging) return;
  seekDragging = false;
  vbSeek.blur();
  syncVideoProgress();
  // バーの外で離したときは吹き出しも消す
  if (!vbSeek.matches(":hover")) hideVideoTip();
}

vbSeek.addEventListener("pointerdown", () => (seekDragging = true));
vbSeek.addEventListener("input", () => {
  syncRangeFill(vbSeek);
  lastVbSeek = vbSeek.value;
  if (!Number.isFinite(video.duration)) return;
  const target = (Number(vbSeek.value) / 1000) * video.duration;
  videoSeeker.seekTo(target);
  const timeText = formatTime(target);
  if (timeText !== lastVbTime) {
    lastVbTime = timeText;
    vbTime.textContent = timeText;
  }
  if (showingAudio && video.duration > 0) {
    const width = `${((target / video.duration) * 100).toFixed(2)}%`;
    if (width !== lastAudioProgress) {
      lastAudioProgress = width;
      audioProgressFill.style.width = width;
    }
  }
});
vbSeek.addEventListener("change", () => {
  finishVideoSeekDrag();
  vbSeek.blur();
});
// 値が変わらなかったときは change が届かないため pointerup / pointercancel / blur でも解除する
window.addEventListener("pointerup", finishVideoSeekDrag);
window.addEventListener("pointercancel", finishVideoSeekDrag);
window.addEventListener("blur", finishVideoSeekDrag);

// ---- シークバー・音量つまみに乗せたときの吹き出し ----
// style.css の @media (max-height: 220px) と揃える（この高さ以下ではサムネイルを出さない）
const TIP_THUMB_MIN_WINDOW_HEIGHT = 220;
// シークバーはカーソル位置の時刻（チャプターがあればタイトル、FFmpeg 設定時はサムネイルも）、
// 音量つまみは今の音量を出す。
let volumeHover = false;
let videoTipToken = 0;
let lastVideoTipClientX = 0;

function showVideoTip(text, clientX, anchor) {
  videoTipToken++;
  videoPreview.cancel();
  clearTipImg(vbTipImg);
  if (vbTipLabel.textContent !== text) vbTipLabel.textContent = text;
  vbTip.hidden = false;
  positionBarTip(vbTip, clientX, anchor);
}

function hideVideoTip() {
  videoTipToken++;
  videoPreview.cancel();
  clearTipImg(vbTipImg);
  vbTip.hidden = true;
}

function showVideoSeekTip(clientX, { cacheOnly = false } = {}) {
  if (!Number.isFinite(video.duration) || !(video.duration > 0)) return;
  lastVideoTipClientX = clientX;
  const time = rangeRatioAt(vbSeek, clientX) * video.duration;
  const label = formatSeekTipText(time, videoChapters);
  if (vbTipLabel.textContent !== label) vbTipLabel.textContent = label;
  vbTip.hidden = false;
  positionBarTip(vbTip, clientX, vbSeek);
  const path = showingVideo ? images[index] : null;
  const allowThumb =
    path &&
    settings.videoSeekPreview &&
    hasFfmpegConfigured() &&
    window.innerHeight > TIP_THUMB_MIN_WINDOW_HEIGHT;
  if (!allowThumb) {
    videoTipToken++;
    videoPreview.cancel();
    clearTipImg(vbTipImg);
    return;
  }
  const token = ++videoTipToken;
  videoPreview.request({
    path,
    time,
    duration: video.duration,
    cacheOnly,
    onReady(url) {
      if (token !== videoTipToken || vbTip.hidden) return;
      if (!url) {
        const hadImg = !vbTipImg.hidden || vbTipImg.hasAttribute("src");
        clearTipImg(vbTipImg);
        if (hadImg) positionBarTip(vbTip, lastVideoTipClientX, vbSeek);
        return;
      }
      const sameReady =
        vbTipImg.getAttribute("src") === url && vbTipImg.complete && vbTipImg.naturalWidth > 0;
      if (sameReady) {
        const wasHidden = vbTipImg.hidden;
        vbTipImg.hidden = false;
        if (wasHidden) positionBarTip(vbTip, lastVideoTipClientX, vbSeek);
        return;
      }
      vbTipImg.onload = () => {
        if (token !== videoTipToken || vbTip.hidden) return;
        vbTipImg.hidden = false;
        positionBarTip(vbTip, lastVideoTipClientX, vbSeek);
      };
      vbTipImg.onerror = () => {
        if (token !== videoTipToken) return;
        clearTipImg(vbTipImg);
      };
      vbTipImg.src = url;
    },
  });
}

function showVolumeTip() {
  const r = vbVolume.getBoundingClientRect();
  if (!r.width) return;
  const x = r.left + RANGE_THUMB_PX / 2 + getVolume() * (r.width - RANGE_THUMB_PX);
  const percent = Math.round(getVolume() * 100);
  showVideoTip(video.muted ? `消音中（音量 ${percent}%）` : `音量 ${percent}%`, x, vbVolume);
}

vbSeek.addEventListener("pointermove", (e) => {
  showVideoSeekTip(e.clientX, { cacheOnly: seekDragging });
});
vbSeek.addEventListener("pointerleave", () => {
  if (!seekDragging) hideVideoTip();
});
vbVolume.addEventListener("pointerenter", () => {
  volumeHover = true;
  showVolumeTip();
});
vbVolume.addEventListener("pointerleave", () => {
  volumeHover = false;
  hideVideoTip();
});
// つまみを動かしたとき・↑ ↓ や M で変えたときも、乗せている間は表示を追従させる
video.addEventListener("volumechange", () => {
  if (volumeHover) showVolumeTip();
});

vbVolume.addEventListener("input", () => {
  syncRangeFill(vbVolume);
  lastVbVolume = vbVolume.value;
  setVolume(Number(vbVolume.value) / 100);
  // 音量を上げたら消音も解く（上げても聞こえないのは分かりにくい）
  if (video.volume > 0 && video.muted) {
    video.muted = false;
    settings[muteKey()] = false;
  }
});
// 保存はつまみを離したときだけ（ドラッグ中に何度も書き込まない）
vbVolume.addEventListener("change", () => {
  settings[volumeKey()] = Number(vbVolume.value);
  settings[muteKey()] = video.muted;
  saveSettings(volumeKey(), muteKey());
  vbVolume.blur();
});

// ---- 画像の操作カード ----
// 左右のボタンで前 / 次の画像（本モードでは見開きごと）、中央のスライダーで一覧の中の
// 好きな位置へ飛ぶ。スライダーの値は表示中の位置（本モードは見開きの前のページ）
// つまみをつかんでいる間は、表示中の位置でつまみを動かさない
let imageSeekDragging = false;
// つまみを動かしている間の表示の間隔。動かすたびに読み込むと、書庫では取り出しが積み重なる
const IMAGE_SEEK_INTERVAL_MS = 80;
let imageSeekTimer = null;
let imageSeekPending = false;

function syncImageSeek() {
  ibSeek.max = String(Math.max(images.length - 1, 0));
  ibSeek.disabled = images.length < 2;
  if (!imageSeekDragging) ibSeek.value = String(Math.max(index, 0));
  syncRangeFill(ibSeek);
}

// スライダーの位置 i で表示する位置。本モードでは今の見開きの組み合わせ
// （AB / CD … か、1 ページずらした BC / DE … か）を崩さないよう、同じ偶奇の位置にそろえる
function imageSeekTarget(i) {
  if (!showingBook) return i;
  const next = i - ((((i - index) % 2) + 2) % 2);
  return Math.max(next, 0);
}

function imageSeekLabel(i) {
  const entries = showingBook ? images.slice(i, i + 2) : [images[i]];
  const range = entries.length > 1 ? `${i + 1}-${i + entries.length}` : `${i + 1}`;
  return `${range} / ${images.length} · ${entries.map(entryLabel).join(" ＋ ")}`;
}

function cancelImageSeek() {
  if (imageSeekTimer !== null) {
    clearTimeout(imageSeekTimer);
    imageSeekTimer = null;
  }
  imageSeekPending = false;
}

// つまみを動かしている間も、ファイル名と枚数はすぐに追従させ、画像の読み込みは間引く
function seekImageTo(i) {
  if (i === index || i < 0 || i >= images.length) return;
  index = i;
  updateChrome();
  if (imageSeekTimer) {
    imageSeekPending = true;
    return;
  }
  show();
  const flush = () => {
    imageSeekTimer = null;
    if (!imageSeekPending) return;
    imageSeekPending = false;
    show();
    imageSeekTimer = setTimeout(flush, IMAGE_SEEK_INTERVAL_MS);
  };
  imageSeekTimer = setTimeout(flush, IMAGE_SEEK_INTERVAL_MS);
}

let lastTipKey = null;
let lastTipRequested = false;
let lastTipClientX = 0;
let tipRenderToken = 0;

function clearTipImg(el) {
  el.hidden = true;
  el.onload = null;
  el.onerror = null;
  el.removeAttribute("src");
}

function hideImageTip() {
  ibTip.hidden = true;
  ibTipThumbs.hidden = true;
  clearTipImg(ibTipImgA);
  clearTipImg(ibTipImgB);
  lastTipKey = null;
  lastTipRequested = false;
  tipRenderToken++;
  seekPreview.cancel();
}

function applyTipThumbs(urls, token) {
  if (token !== tipRenderToken || ibTip.hidden) return;
  const valid = urls.filter((u) => typeof u === "string" && u.length > 0);
  if (!valid.length) {
    ibTipThumbs.hidden = true;
    clearTipImg(ibTipImgA);
    clearTipImg(ibTipImgB);
    positionBarTip(ibTip, lastTipClientX, ibSeek);
    return;
  }
  const slots = [ibTipImgA, ibTipImgB];
  ibTipThumbs.classList.toggle("spread", valid.length > 1);
  let pending = valid.length;
  let loaded = 0;
  const finish = () => {
    if (token !== tipRenderToken || ibTip.hidden) return;
    pending--;
    if (pending > 0) return;
    ibTipThumbs.hidden = loaded === 0;
    positionBarTip(ibTip, lastTipClientX, ibSeek);
  };
  for (let i = 0; i < slots.length; i++) {
    const el = slots[i];
    const url = valid[i] ?? null;
    if (!url) {
      clearTipImg(el);
      continue;
    }
    el.hidden = false;
    // すでに同じ URL が読み込み済みなら onload が再発火しないため即完了扱いにする
    if (el.getAttribute("src") === url && el.complete && el.naturalWidth > 0) {
      el.onload = null;
      el.onerror = null;
      loaded++;
      finish();
      continue;
    }
    el.onload = () => {
      if (token !== tipRenderToken) return;
      loaded++;
      finish();
    };
    el.onerror = () => {
      if (token !== tipRenderToken) return;
      clearTipImg(el);
      finish();
    };
    el.src = url;
  }
}

function showImageTip(target, clientX, { cacheOnly = false, anchorRect = null } = {}) {
  lastTipClientX = clientX;
  const label = imageSeekLabel(target);
  if (ibTipLabel.textContent !== label) ibTipLabel.textContent = label;
  ibTip.hidden = false;
  // ウィンドウの高さが小さいときはサムネイルを出さないため、読み込み自体をスキップする
  if (window.innerHeight <= TIP_THUMB_MIN_WINDOW_HEIGHT) {
    if (lastTipKey !== null) {
      lastTipKey = null;
      lastTipRequested = false;
      tipRenderToken++;
      seekPreview.cancel();
    }
    ibTipThumbs.hidden = true;
    positionBarTip(ibTip, clientX, ibSeek, anchorRect);
    return;
  }
  const entries = previewEntries(images, target, showingBook, settings.bookBinding);
  const ready = seekPreview.isReady(entries);
  const willRequest = !cacheOnly || ready;
  const key = `${archivePath ?? ""}\0${entries.join("\0")}`;
  if (key === lastTipKey && (lastTipRequested || !willRequest)) {
    positionBarTip(ibTip, clientX, ibSeek, anchorRect);
    return;
  }
  lastTipKey = key;
  lastTipRequested = willRequest;
  const token = ++tipRenderToken;
  // 別のページへ移ったら、未キャッシュのときだけ前のサムネイルを隠して紛らわしさを防ぐ
  // （キャッシュ済みなら直後に差し替わるため、高さがガタつかないようそのままにする）
  if (!ready) {
    ibTipThumbs.hidden = true;
  }
  positionBarTip(ibTip, clientX, ibSeek, anchorRect);
  if (willRequest) {
    seekPreview.request(entries, (urls) => applyTipThumbs(urls, token), { cacheOnly });
  } else {
    seekPreview.cancel();
  }
}

ibPrev.addEventListener("click", () => {
  step(-1);
  ibPrev.blur();
});
ibNext.addEventListener("click", () => {
  step(1);
  ibNext.blur();
});
ibSeek.addEventListener("pointerdown", () => (imageSeekDragging = true));
ibSeek.addEventListener("input", () => {
  const r = ibSeek.getBoundingClientRect();
  syncRangeFill(ibSeek);
  const target = imageSeekTarget(Number(ibSeek.value));
  // 吹き出しはつまみの位置に出す。ドラッグ中は本体画面自体が切り替わるため、
  // 未キャッシュのサムネイルを追加展開して I/O やデコードが競合しないようにする
  const ratio = images.length > 1 ? Number(ibSeek.value) / (images.length - 1) : 0;
  const x = r.left + RANGE_THUMB_PX / 2 + ratio * (r.width - RANGE_THUMB_PX);
  showImageTip(target, x, { cacheOnly: true, anchorRect: r });
  seekImageTo(target);
});
function finishImageSeekDrag() {
  if (!imageSeekDragging) return;
  imageSeekDragging = false;
  if (imageSeekPending) {
    cancelImageSeek();
    show();
  }
  ibSeek.blur();
  // 本モードで偶奇をそろえた分、つまみを表示中の位置に戻す
  syncImageSeek();
  if (index >= 0 && images.length) syncWindowTitle(`${baseName(images[index])} - sView`);
  if (!ibSeek.matches(":hover")) hideImageTip();
}
// 離したところで終わる。値が変わらなかったときは change が届かないので pointerup 等で拾う
// （フォーカスを残すと ← → でスライダーも動き、2 枚ずつ進んでしまうので外す）
window.addEventListener("pointerup", finishImageSeekDrag);
window.addEventListener("pointercancel", finishImageSeekDrag);
window.addEventListener("blur", finishImageSeekDrag);
ibSeek.addEventListener("pointermove", (e) => {
  if (imageSeekDragging || images.length < 2) return;
  const r = ibSeek.getBoundingClientRect();
  const track = r.width - RANGE_THUMB_PX;
  const ratio =
    track > 0 ? Math.min(1, Math.max(0, (e.clientX - r.left - RANGE_THUMB_PX / 2) / track)) : 0;
  const i = Math.round(ratio * (images.length - 1));
  showImageTip(imageSeekTarget(i), e.clientX, { anchorRect: r });
});
ibSeek.addEventListener("pointerleave", () => {
  if (!imageSeekDragging) hideImageTip();
});

// ---- open / navigate ----
// opts.kind / opts.depth: 読み直しで、最初に開いたときと同じ種類・深さで並べる
// opts.current: 一覧にあればそのファイルを表示する
// opts.preferredIndex: current が無いときの表示位置（一覧の長さに収める）
async function openPath(path, opts = {}) {
  cancelImageSeek();
  const token = ++openToken;
  try {
    const res = await invoke("list_images", {
      path,
      kind: opts.kind ?? null,
      depth: opts.depth ?? null,
    });
    if (token !== openToken) return;
    if (res.archive !== archivePath) clearBlobCache();
    if ((res.archive ?? null) !== archivePath || (res.dir ?? null) !== folderPath) {
      cancelPreloads();
      hideImageTip();
      seekPreview.clear();
    }
    archivePath = res.archive ?? null;
    folderPath = res.dir ?? null;
    listKind = res.kind ?? null;
    listDepth = res.depth ?? 1;
    // 本モードは画像の一覧でだけ使う（動画・音楽を開いたら解く）
    if (listKind !== "image") bookMode = false;
    entryPrefix = res.prefix ?? "";
    images = res.images;
    const at = opts.current != null ? images.indexOf(opts.current) : -1;
    const preferred = opts.preferredIndex ?? -1;
    if (at >= 0) index = at;
    else if (preferred >= 0 && images.length) index = Math.min(preferred, images.length - 1);
    else index = res.index;
    syncWatcher();
    await show();
  } catch (e) {
    if (token !== openToken) return;
    showError(e);
  }
}

// 表示できる画像が無くなったときに、起動直後と同じ「ドロップ待ち」の姿へ戻す
function clearView() {
  cancelImageSeek();
  openToken++;
  showToken++;
  clearPendingImageReady();
  clearPendingArtworkReady();
  cancelPreloads();
  hideImageTip();
  seekPreview.clear();
  images = [];
  index = -1;
  unloadVideo();
  showingVideo = false;
  showingAudio = false;
  showingMedia = false;
  showingBook = false;
  mediaSession.clear();
  app.classList.remove("video", "audio");
  video.hidden = true;
  audioBox.hidden = true;
  bookEl.hidden = true;
  releaseBookPages();
  setArtwork(null);
  // src の無い <img> を見せたままにすると、フィット表示の箱（ウィンドウいっぱい）に
  // 読み込み失敗の枠が出て、案内が横へ押し出される
  img.hidden = true;
  img.removeAttribute("src");
  setFitMode();
  placeholder.hidden = false;
  updateChrome();
  syncAspectLock();
  syncInfoWindow();
}

function step(delta) {
  if (images.length === 0) return;
  // 本モードは見開きごと（2 ページずつ）めくる
  if (showingBook) {
    stepBook(delta * 2);
    return;
  }
  const next = index + delta;
  // 端では折り返さず、そこが端であることだけ知らせる
  if (next < 0 || next >= images.length) {
    showToast(next < 0 ? "最初の画像です" : "最後の画像です", "notice");
    return;
  }
  index = next;
  show();
}

// ---- 本モード ----
// 画像を 2 ページずつ並べて表示する。← → は見開きごと（AB → CD → EF）、
// ↑ ↓ は 1 ページずつ（AB → BC → CD）で、ページの組み合わせのずれを直すのに使う。
// 左開き / 右開きを切り替えても、← が前・→ が次なのは変わらない

// 最後の見開き（最後の 2 ページ）の先頭の位置
function lastSpreadIndex() {
  return Math.max(images.length - 2, 0);
}

// delta が ±2 なら見開きごと、±1 なら 1 ページずつ動かす。
// 1 ページずつのときは最後の 2 ページまでしか進まない（後ろのページが無くならないように）。
// 見開きごとのときは、奇数ページの本なら最後は 1 ページだけになる
function stepBook(delta) {
  if (images.length === 0) return;
  const lastStart = lastSpreadIndex();
  const end = Math.abs(delta) === 1 ? lastStart : images.length - 1;
  let next = index + delta;
  // 1 ページずらした見開き（BC など）から戻るときは、先頭の見開きで止める
  if (next < 0 && index > 0) next = 0;
  if (next < 0 || next > end) {
    showToast(next < 0 ? "最初のページです" : "最後のページです", "notice");
    return;
  }
  if (next === index) return;
  index = next;
  hideImageTip();
  show();
}

// 画像の一覧を表示しているときだけ本モードにできる
function canUseBookMode() {
  return index >= 0 && listKind === "image";
}

function toggleBookMode() {
  if (!bookMode && !canUseBookMode()) {
    showToast("本モードは画像を表示しているときだけ使えます", "notice");
    return;
  }
  bookMode = !bookMode;
  hideImageTip();
  // 最後の画像で本モードに入ったときも 2 ページ並ぶよう、最後の見開き（最後の 2 ページ）にする
  if (bookMode) index = Math.min(index, lastSpreadIndex());
  show();
}

// 左開き（"left"）/ 右開き（"right"）。次に起動したときも同じ向きで開く
function setBookBinding(binding) {
  if (settings.bookBinding === binding) return;
  settings.bookBinding = binding;
  saveSettings("bookBinding");
  if (showingBook) {
    hideImageTip();
    show();
  }
}

async function rescan() {
  if (index < 0 || !images.length) return;
  seekPreview.clear();
  if (archivePath) {
    // 書庫の中身が差し替わっている可能性があるのでキャッシュを捨てて開き直す。
    // 読み込み途中の表示は取りやめる（取りやめた読み込みのエラーを出さない）
    showToken++;
    clearBlobCache();
    await openPath(archivePath, { preferredIndex: index });
  } else if (folderPath) {
    // 単体のファイルから開いたかフォルダを開いたかで並べ方が違うので、
    // 最初に開いたときと同じ種類・深さで読み直す
    await openPath(folderPath, {
      kind: listKind,
      depth: listDepth,
      current: images[index],
      preferredIndex: index,
    });
  }
}

// ---- フォルダの自動追従 ----
// 監視そのものは Rust 側（OS のネイティブ通知）が行い、ここには「変わった」という
// 合図だけが届く。変化が無い間は何も走らないので、開いたまま放置しても負荷はかからない。
//
// 合図はファイル 1 個のコピーでも複数回届くうえ、届いた時点ではまだ
// 書き込み途中のことがある。最後の合図から少し待ってから 1 回だけ読み直す
const RESCAN_DELAY_MS = 800;
let rescanTimer = null;

let watchFailed = false;

// フォルダを開いている間だけ監視する。書庫のときと設定でオフのときは外す
function syncWatcher() {
  const target = !archivePath && settings.watchFolder ? folderPath : null;
  invoke("watch_folder", { path: target, depth: listDepth }).catch((e) => {
    // 監視できなくてもビューア自体は使えるので、知らせるのは 1 回だけにする
    // （R キーでいつでも読み直せる）
    if (watchFailed) return;
    watchFailed = true;
    showError(`${e}（R キーで読み直せます）`);
  });
}

function scheduleRefresh() {
  clearTimeout(rescanTimer);
  rescanTimer = setTimeout(() => {
    rescanTimer = null;
    refreshFolder();
  }, RESCAN_DELAY_MS);
}

// 一覧だけを作り直す。表示中の画像は（消えていない限り）そのまま見続けられる
async function refreshFolder() {
  if (archivePath || !folderPath) return;
  const dir = folderPath;
  const depth = listDepth;
  let res;
  try {
    res = await invoke("list_images", { path: dir, kind: listKind, depth });
  } catch {
    // フォルダごと消えた・読めなくなった場合。今の表示はそのまま残す
    return;
  }
  // 読んでいる間に別のものを開いていたら、その結果は捨てる
  // （同じフォルダでも、ファイルから開き直して深さが変わったときは捨てる）
  if (archivePath || folderPath !== dir || listDepth !== depth) return;

  const shown = shownEntries();
  const current = shown[0] ?? null;
  const added = res.images.length - images.length;
  images = res.images;
  // 空のフォルダを開いていたときは、ここで初めて種類が決まる
  listKind = res.kind ?? listKind;

  const at = current ? images.indexOf(current) : -1;
  if (at >= 0 && showingBook && images.slice(at, at + 2).join("\n") !== shown.join("\n")) {
    // 本モードで見開きの後のページが増減した。前のページはそのままで並べ直す
    index = at;
    await show();
  } else if (at >= 0) {
    // 表示中の画像は動かさない（前に画像が増えても位置を追いかける）
    index = at;
    updateChrome();
    preloadNeighbors();
  } else if (!images.length) {
    clearView();
  } else {
    // 表示中の画像が外から消された（または 0 枚のフォルダに画像が増えた）。
    // 同じ位置＝次の画像へ移る
    index = Math.min(Math.max(index, 0), images.length - 1);
    await show();
  }
  if (added > 0) showToast(`ファイルが ${added} 件増えました`, "notice");
}

appWindow.listen("folder-changed", scheduleRefresh);

// ---- 削除 ----
// 完全削除はせず OS のゴミ箱へ送る。書庫の中身はファイルとして存在しないので対象外
// 本モードでは 2 ページのどちらを消すのか紛らわしいので消さない
function canDelete() {
  return !archivePath && !showingBook && index >= 0 && index < images.length;
}

const { askDeleteConfirm, closeConfirm } = createDeleteConfirm({
  confirmEl,
  confirmNameEl,
  confirmSkipEl,
  confirmOkEl,
  confirmCancelEl: document.getElementById("confirm-cancel"),
  hideContextMenu: () => hideContextMenu(),
});

async function deleteCurrent() {
  if (deleting) return;
  if (!canDelete()) {
    if (showingBook)
      showToast("本モードでは削除できません（B で 1 ページ表示に戻せます）", "notice");
    else if (archivePath) showToast("圧縮フォルダの中の画像は削除できません", "notice");
    return;
  }
  const path = images[index];
  deleting = true;
  try {
    if (settings.confirmDelete) {
      const answer = await askDeleteConfirm(path);
      if (!answer.ok) return;
      if (answer.skip) {
        settings.confirmDelete = false;
        saveSettings("confirmDelete");
      }
      // 確認している間に別の画像へ移っていたら、そのときの 1 枚を消さない
      if (images[index] !== path) return;
    }
    // 再生中の動画・音楽はファイルを手放してから送る
    const wasVideo = showingMedia;
    unloadVideo();
    try {
      await invoke("delete_image", { path });
    } catch (e) {
      showError(e);
      // 送れなかったら、止めた動画を表示し直す
      if (wasVideo && images[index] === path) show();
      return;
    }
    // 監視の合図を待たずにその場で一覧から外す
    // （ネットワークドライブなど監視が効かない場所でも確実に反映する）。
    // 送っている間に監視の読み直しで一覧が作り直されていることがあるので、位置は取り直す
    // （元の位置のまま外すと、別のファイルを一覧から外してしまう）。
    // 見つからなければ、読み直しで既に外れていて表示も移っている
    seekPreview.evict(path);
    const at = images.indexOf(path);
    if (at >= 0) {
      const wasShown = at === index;
      images.splice(at, 1);
      if (!images.length) {
        clearView();
      } else if (wasShown) {
        if (index >= images.length) index = images.length - 1;
        await show();
      } else {
        // 表示中のものは変えない（前にあったものが消えたら位置を 1 つ詰める）
        if (at < index) index--;
        updateChrome();
      }
    }
    showToast("ゴミ箱へ移動しました", "notice");
  } finally {
    deleting = false;
  }
}

async function openDialog() {
  try {
    const imageExts = IS_MAC ? MACOS_IMAGE_EXT_FILTER : IMAGE_EXT_FILTER;
    const selected = await dialog.open({
      multiple: false,
      filters: [
        {
          name: "画像・動画・音楽・圧縮フォルダ",
          extensions: [
            ...imageExts,
            ...VIDEO_EXT_FILTER,
            ...AUDIO_EXT_FILTER,
            ...ARCHIVE_EXT_FILTER,
          ],
        },
        { name: "画像", extensions: imageExts },
        { name: "動画", extensions: VIDEO_EXT_FILTER },
        { name: "音楽", extensions: AUDIO_EXT_FILTER },
        { name: "圧縮フォルダ (zip / cbz)", extensions: ARCHIVE_EXT_FILTER },
      ],
    });
    if (typeof selected === "string") await openPath(selected);
  } catch (e) {
    showError(e);
  }
}

async function openFolderDialog() {
  try {
    const selected = await dialog.open({ directory: true, multiple: false });
    if (typeof selected === "string") await openPath(selected);
  } catch (e) {
    showError(e);
  }
}

function toggleFullscreen() {
  selfResizedAt = Date.now();
  appWindow
    .isFullscreen()
    .then((fs) => appWindow.setFullscreen(!fs))
    .catch(() => {});
}

// ---- overlay chrome の自動表示・非表示 ----
// マウスを動かしている間だけ出す。同じ場所に置いたままなら
// CHROME_IDLE_MS 後に消して、マウスを乗せていないときと同じ「画像だけ」の表示に戻す
const CHROME_IDLE_MS = 3000;
// 高ポーリングレートのマウス移動ごとに setTimeout を作り直さないための間引き間隔
const CHROME_REFRESH_MS = 250;
let chromeTimer = null;
let chromeVisible = false;
let chromeShownAt = 0;

function hideChrome() {
  clearTimeout(chromeTimer);
  chromeTimer = null;
  const hasFocus = chromeEl.contains(document.activeElement);
  if (!chromeVisible && !hasFocus && vbTip.hidden && ibTip.hidden) return;
  chromeVisible = false;
  // ボタンをクリックするとフォーカスが残り、:focus-within で出たままになるので外す
  if (hasFocus && document.activeElement instanceof HTMLElement) {
    document.activeElement.blur();
  }
  app.classList.remove("chrome-visible");
  hideVideoTip();
  hideImageTip();
}

function showChrome() {
  const now = performance.now();
  if (!chromeVisible) {
    chromeVisible = true;
    app.classList.add("chrome-visible");
    if (showingMedia) syncVideoProgress();
  } else if (now - chromeShownAt < CHROME_REFRESH_MS) {
    return;
  }
  chromeShownAt = now;
  clearTimeout(chromeTimer);
  chromeTimer = setTimeout(hideChrome, CHROME_IDLE_MS);
}

chromeEl.addEventListener("focusin", () => {
  if (showingMedia) syncVideoProgress();
});

window.addEventListener("mousemove", showChrome);
window.addEventListener("mousedown", showChrome);
// ウィンドウの外へ出たら待たずに消す。WebKit は document への mouseleave を
// 出さないので、行き先のない mouseout（relatedTarget が null）でも拾う
document.addEventListener("mouseleave", hideChrome);
document.addEventListener("mouseout", (e) => {
  if (!e.relatedTarget) hideChrome();
});
window.addEventListener("blur", hideChrome);

// macOS の WKWebView はウィンドウがアクティブなときしかカーソルを追わないので、
// 非アクティブ中の移動や外へ出たことは Rust 側（mac_pointer）から知らせてもらう
if (IS_MAC) {
  appWindow.listen("pointer-inside", (e) => (e.payload ? showChrome() : hideChrome()));
  appWindow.listen("pointer-moved", showChrome);
}

// 非アクティブの間はウィンドウ操作ボタンを灰色にする（macOS の見た目）
function syncActive() {
  app.classList.toggle("inactive", !document.hasFocus());
}
window.addEventListener("focus", syncActive);
window.addEventListener("blur", syncActive);
syncActive();

// ---- input: keyboard ----
// キー割り当て本体は shortcut-defs.js に集約し、shortcuts.js（一覧表示）と共有する
window.addEventListener("keydown", (e) => {
  // 確認ウィンドウが開いている間は、そちらの操作だけを受け付ける。
  // Enter はフォーカスのあるボタンを押す既定の動きに任せる（誤って「移動」を
  // 選ばせないため、こちらでは横取りしない）
  if (!confirmEl.hidden) {
    if (e.key === "Escape") {
      e.preventDefault();
      closeConfirm({ ok: false, skip: false });
    }
    return;
  }
  const resolved = resolveShortcutAction(e, {
    isMac: IS_MAC,
    showingMedia,
    showingVideo,
    showingBook,
  });
  if (!resolved) return;
  if (resolved.preventDefault) e.preventDefault();
  switch (resolved.action) {
    case "noop":
      break;
    case "openSettings":
      openSettings();
      break;
    case "toggleInfo":
      openInfo(true);
      break;
    case "deleteCurrent":
      deleteCurrent();
      break;
    case "togglePlay":
      togglePlay();
      break;
    case "toggleMute":
      toggleMute();
      break;
    case "seekBack":
      seekBy(-SEEK_STEP_S, e.repeat);
      break;
    case "seekForward":
      seekBy(SEEK_STEP_S, e.repeat);
      break;
    case "rateDown":
      changePlaybackRate(-1);
      break;
    case "rateUp":
      changePlaybackRate(1);
      break;
    case "frameBack":
      stepFrame(-1, e.repeat);
      break;
    case "frameForward":
      stepFrame(1, e.repeat);
      break;
    case "volumeUp":
      changeVolumeBy(VOLUME_STEP);
      break;
    case "volumeDown":
      changeVolumeBy(-VOLUME_STEP);
      break;
    case "stepNext":
      step(1);
      break;
    case "stepPrev":
      step(-1);
      break;
    case "stepBookPrev":
      stepBook(-1);
      break;
    case "stepBookNext":
      stepBook(1);
      break;
    case "goFirst":
      if (images.length) {
        index = 0;
        show();
      }
      break;
    case "goLast":
      if (images.length) {
        index = showingBook ? lastSpreadIndex() : images.length - 1;
        show();
      }
      break;
    case "toggleBookMode":
      toggleBookMode();
      break;
    case "zoomIn":
      zoomAt(window.innerWidth / 2, window.innerHeight / 2, 1.25);
      break;
    case "zoomOut":
      zoomAt(window.innerWidth / 2, window.innerHeight / 2, 1 / 1.25);
      break;
    case "fitMode":
      setFitMode();
      break;
    case "zoomActual":
      zoomTo(1);
      break;
    case "openDialog":
      openDialog();
      break;
    case "openFolderDialog":
      openFolderDialog();
      break;
    case "rescan":
      rescan();
      break;
    case "toggleFullscreen":
      toggleFullscreen();
      break;
    case "escape":
      // メニューが開いているときは、まずそれを閉じる
      if (!ctxmenu.hidden) hideContextMenu();
      else appWindow.close().catch(() => {});
      break;
  }
});

// ---- input: mouse back/forward buttons ----
// Windows: XBUTTON1/2 -> button 3/4。WebView2 の既定の履歴ナビゲーションは
// auxclick の preventDefault で抑止する。
// macOS: マウスにより挙動が異なるが、side button は同じく button 3/4 の
// mouseup として届く（届かないユーティリティ常駐マウスはキー操作で代替）。
window.addEventListener("mouseup", (e) => {
  if (!confirmEl.hidden) return;
  // 画像・動画・音楽とも前後のファイルへ（再生操作カードの ⏮ ⏭ と同じ）
  if (e.button === 3) {
    e.preventDefault();
    step(-1);
  } else if (e.button === 4) {
    e.preventDefault();
    step(1);
  }
});
window.addEventListener("auxclick", (e) => {
  if (e.button === 3 || e.button === 4) e.preventDefault();
});

// ---- input: 右ボタンを押したまま（ホイールで画像の拡大縮小 / 動画・音楽の音量） ----
// 右ボタンを押している間のホイールは拡大縮小（動画・音楽では音量）にする。その押下ではメニューを開かない。
// ホイールを回さなくても MENU_LONG_PRESS_MS 以上押していたら（長押し）開かない。
// メニューを開くきっかけの contextmenu は OS によって届く時機が違う
// （Windows: 離したあと / macOS: 押した瞬間）。押している間に届いたら離すまで預かり、
// 短く押して離したときだけそこで開く
const MENU_LONG_PRESS_MS = 500;
// 押している右ボタンの状態 { t: 押した時刻, used: ホイールを回したか, menuAt: 預かったメニューの位置 }
let rightPress = null;
// 長押しのあとに届く contextmenu（Windows）を 1 回だけ無視する
let suppressMenu = false;

window.addEventListener("mousedown", (e) => {
  if (e.button !== 2) return;
  rightPress = { t: performance.now(), used: false, menuAt: null };
  suppressMenu = false;
});
window.addEventListener("mouseup", (e) => {
  if (e.button !== 2 || !rightPress) return;
  const press = rightPress;
  rightPress = null;
  const long = press.used || performance.now() - press.t >= MENU_LONG_PRESS_MS;
  if (press.menuAt) {
    if (!long && confirmEl.hidden) openContextMenu(press.menuAt.x, press.menuAt.y);
  } else {
    suppressMenu = long;
  }
});
// ウィンドウの外で離したなど、離したことが届かなかったとき
window.addEventListener("mousemove", (e) => {
  if (rightPress && !(e.buttons & 2)) rightPress = null;
});
window.addEventListener("blur", () => (rightPress = null));

// ---- input: wheel ----
// 画像: 前後の画像へ移動、右ボタンを押したままか Ctrl + ホイールなら拡大縮小
// 動画・音楽: 早送り / 巻き戻し、右ボタンを押したままか Ctrl + ホイールなら音量
// 横のホイール（Shift + ホイール・チルトホイール・トラックパッドの左右）も縦と同じ扱い（wheelDelta）
window.addEventListener(
  "wheel",
  (e) => {
    if (!images.length || !confirmEl.hidden) return;
    e.preventDefault();
    if (rightPress) rightPress.used = true;
    const delta = wheelDelta(e);
    // 右ボタンを押したまま、または Ctrl を押しながら（Windows / macOS 共通）
    if (rightPress || e.ctrlKey) {
      if (showingMedia) {
        wheelVolume(delta);
        return;
      }
      const factor = Math.exp(-delta * 0.0004 * settings.wheelSensitivity);
      zoomAt(e.clientX, e.clientY, factor);
      return;
    }
    if (showingMedia) {
      wheelStep(
        delta,
        () => seekBy(WHEEL_SEEK_S),
        () => seekBy(-WHEEL_SEEK_S)
      );
    } else {
      wheelStep(
        delta,
        () => step(1),
        () => step(-1)
      );
    }
  },
  { passive: false }
);

// ---- input: pan (zoom mode only) ----
let panning = null;
stage.addEventListener("mousedown", (e) => {
  if (mode !== "zoom" || e.button !== 0 || !confirmEl.hidden) return;
  panning = { x: e.clientX, y: e.clientY };
});
window.addEventListener("mousemove", (e) => {
  if (!panning) return;
  if (!(e.buttons & 1)) {
    panning = null;
    return;
  }
  tx += e.clientX - panning.x;
  ty += e.clientY - panning.y;
  panning = { x: e.clientX, y: e.clientY };
  applyTransform();
});
window.addEventListener("mouseup", () => (panning = null));
window.addEventListener("blur", () => {
  panning = null;
});

// ---- input: 動画・音楽の上の押下（すぐ離すと再生 / 一時停止、押したまま動かすとウィンドウ移動） ----
// 動画・音楽の表示中の #stage はドラッグ領域にしない（setFitMode）。付けたままだと押した瞬間に
// OS のウィンドウ移動が始まり、離したことが WebView に届かずクリックと区別できないため。
// 代わりに一定以上動いたところで自分で startWindowDrag() を呼ぶ
const VIDEO_DRAG_THRESHOLD_PX = 4;
const VIDEO_CLICK_MS = 350;
// 開いていたメニューを閉じるための押下では切り替えない
let pressClosedMenu = false;
let videoPress = null;
stage.addEventListener("mousedown", (e) => {
  videoPress = null;
  // ダブルクリックの 2 回目は数えない（2 回切り替わって元に戻らないように）
  if (!showingMedia || e.button !== 0 || e.detail > 1 || pressClosedMenu || !confirmEl.hidden)
    return;
  videoPress = { x: e.clientX, y: e.clientY, t: performance.now() };
});
window.addEventListener("mousemove", (e) => {
  if (!videoPress) return;
  if (!(e.buttons & 1)) {
    videoPress = null;
    return;
  }
  if (Math.hypot(e.clientX - videoPress.x, e.clientY - videoPress.y) < VIDEO_DRAG_THRESHOLD_PX)
    return;
  videoPress = null;
  startWindowDrag();
});
window.addEventListener("mouseup", (e) => {
  if (e.button !== 0 || !videoPress) return;
  const quick = performance.now() - videoPress.t <= VIDEO_CLICK_MS;
  videoPress = null;
  // 長く押して動かさずに離したときは何もしない
  if (quick && showingMedia) togglePlay();
});

// ---- misc UI ----
placeholder.addEventListener("click", openDialog);
// ---- ウィンドウ操作（最小化 / 最大化 / 閉じる） ----
// 挙動は OS 任せ。最小化はタスクバー・Dock へ、最大化は作業領域いっぱいに広げ、
// もう一度押すと元の大きさに戻る
// 最大化中は画面の隅と食い違うので角は丸めない
function applyCorners() {
  const round = !app.classList.contains("maximized");
  app.style.borderRadius = round ? "8px" : "0";
}

function syncMaximized() {
  appWindow
    .isMaximized()
    .then((maximized) => {
      app.classList.toggle("maximized", maximized);
      applyCorners();
      const label = maximized ? "元のサイズに戻す" : "最大化";
      btnMax.title = label;
      btnMax.setAttribute("aria-label", label);
    })
    .catch(() => {});
}

document.getElementById("btn-min").addEventListener("click", () => {
  appWindow.minimize().catch(() => {});
});
btnMax.addEventListener("click", () => {
  selfResizedAt = Date.now();
  appWindow
    .toggleMaximize()
    .then(syncMaximized)
    .catch(() => {});
});
document.getElementById("btn-close").addEventListener("click", () => appWindow.close());
// サイズ変更が落ち着いたときの後始末。ドラッグ中は何度も届くので 1 回だけ行う。
// タイトルバーのダブルクリックや OS 側の操作でも最大化の状態は変わるので、
// 見た目（アイコン）を合わせ直し、「メディアに合わせる」では縦横比の基準を
// 今の大きさに取り直す（ドラッグ中、OS は掴んだときの大きさを基準に
// 動かし続けるので、終わったところで実際の大きさに戻しておく）。
// 縦横比を保つこと自体は Rust 側の仕事で、ここでは何もしない
const RESIZE_SETTLE_MS = 200;
let resizeTimer = null;
// 通知が来るたびに増やす。マウスの状態を問い合わせている間に次の通知が来たら、
// 古い問い合わせの結果では何もしない
let resizeSeq = 0;

async function onResizeSettled() {
  const seq = resizeSeq;
  // 通知が途切れても、ボタンを押したままなら引っ張っている途中で止まっているだけ。
  // 離すまで据え置いたまま待つ（途中で合わせ直すと、動かし直したときにちらつく）
  if (frozenSize && (await invoke("mouse_button_down").catch(() => false))) {
    if (seq === resizeSeq) resizeTimer = setTimeout(onResizeSettled, RESIZE_SETTLE_MS);
    return;
  }
  if (seq !== resizeSeq) return;
  unfreezeImageSize();
  syncMaximized();
  catchUpWindowKind();
}

appWindow
  .onResized(() => {
    // 手でサイズを変えている間は、画像を据え置く
    // （画像の切り替えや最大化など、自分で変えたときは一緒に合わせる）
    if (Date.now() - selfResizedAt > SELF_RESIZE_MS) freezeImageSize();
    resizeSeq++;
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(onResizeSettled, RESIZE_SETTLE_MS);
    scheduleWindowSave();
  })
  .catch(() => {});
syncMaximized();

// ---- ウィンドウの大きさ・位置の記録 ----
// 大きさや位置が決まったら、その場で window.json に書く（閉じるときまで待たない）。
// 移動・サイズ変更の通知が WINDOW_SAVE_DELAY_MS 届かなくなり、マウスのボタンも離れたところで書く
// （ドラッグの途中では書かない。縦横比合わせなどで続けて変わる分もまとめて 1 回にする）。
// どの枠に書くか（「自由に変更」の 1 つ / 「メディアに合わせる」の種類ごと）は Rust 側が決める
const WINDOW_SAVE_DELAY_MS = 500;
let windowSaveTimer = null;

function scheduleWindowSave() {
  clearTimeout(windowSaveTimer);
  windowSaveTimer = setTimeout(saveWindowGeometry, WINDOW_SAVE_DELAY_MS);
}

async function saveWindowGeometry() {
  if (await invoke("mouse_button_down").catch(() => false)) {
    scheduleWindowSave();
    return;
  }
  invoke("save_window_geometry").catch(() => {});
}

appWindow.onMoved(scheduleWindowSave).catch(() => {});

// 最小化から戻したときは大きさが変わらず onResized が届かないことがあるので、
// フォーカスを得たところでも表示中の種類の姿へ戻せているか確かめる
appWindow
  .onFocusChanged(({ payload: focused }) => {
    if (focused && settingsReady) catchUpWindowKindOnFocus();
    // macOS で複数のビューアを開いているときは、前面に来たビューアのファイルの情報に替える
    if (focused) syncInfoWindow();
  })
  .catch(() => {});

// ウィンドウの移動を始める。macOS では Tauri の startDragging() だと、非アクティブの
// ウィンドウを掴んだときにウィンドウの左上がカーソルへ飛ぶので、Rust 側の自前の処理を使う
function startWindowDrag() {
  if (IS_MAC) invoke("start_window_drag").catch(() => {});
  else appWindow.startDragging().catch(() => {});
}

// Tauri の判定（drag.js の isDragRegion）と同じ。押せる要素の上ではドラッグ領域にしない
const CLICKABLE_TAGS = new Set(["A", "BUTTON", "INPUT", "SELECT", "TEXTAREA", "LABEL", "SUMMARY"]);
const INTERACTIVE_ROLES = new Set([
  "button",
  "link",
  "menuitem",
  "tab",
  "checkbox",
  "radio",
  "switch",
  "option",
]);
function isDragRegion(path) {
  for (const el of path) {
    if (!(el instanceof HTMLElement)) continue;
    const attr = el.getAttribute("data-tauri-drag-region");
    const clickable =
      CLICKABLE_TAGS.has(el.tagName) ||
      (el.hasAttribute("contenteditable") && el.getAttribute("contenteditable") !== "false") ||
      (el.hasAttribute("tabindex") && el.getAttribute("tabindex") !== "-1") ||
      INTERACTIVE_ROLES.has(el.getAttribute("role"));
    if (clickable && attr === null) return false;
    if (attr === null) continue;
    if (attr === "false") return false;
    if (attr === "deep") return true;
    if (attr === "" || attr === "true") return el === path[0];
  }
  return false;
}

// macOS ではドラッグ領域の押下を Tauri より先に拾い、startWindowDrag() で移動を始める。
// ダブルクリック（最大化）は Tauri に任せる。ほかの window の capture リスナー
// （メニューを閉じるなど）は動くよう、止めるのは伝播だけにする
if (IS_MAC) {
  window.addEventListener(
    "mousedown",
    (e) => {
      if (e.button !== 0 || e.detail !== 1 || !isDragRegion(e.composedPath())) return;
      e.preventDefault();
      e.stopPropagation();
      startWindowDrag();
    },
    true
  );
}

// Tauri はドラッグ領域のダブルクリックを最大化に割り当てる。
// OS の慣習どおりタイトルバーだけ通し、画像やステータスバーの上では止める
window.addEventListener(
  "mousedown",
  (e) => {
    if (e.detail < 2) return;
    const region =
      e.target instanceof Element ? e.target.closest("[data-tauri-drag-region]") : null;
    if (region && !region.closest("#titlebar")) e.stopPropagation();
  },
  true
);
window.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  if (!confirmEl.hidden) return;
  // 右ボタンを押している途中（macOS）なら、離したときに長押しでなければ開く
  if (rightPress) {
    rightPress.menuAt = { x: e.clientX, y: e.clientY };
    return;
  }
  // 長押し・右ボタン＋ホイールのあと（Windows）は開かない
  if (suppressMenu) {
    suppressMenu = false;
    return;
  }
  openContextMenu(e.clientX, e.clientY);
});

// ---- drag & drop ----
// ドロップはそのウィンドウ宛てに届く。グローバルの listen だとほかのウィンドウ宛ても拾い、
// macOS でウィンドウが複数あると、1 つにドロップしただけで全部のウィンドウが開いてしまう
appWindow.listen("tauri://drag-enter", () => app.classList.add("dropping"));
appWindow.listen("tauri://drag-leave", () => app.classList.remove("dropping"));
appWindow.listen("tauri://drag-drop", (event) => {
  app.classList.remove("dropping");
  const paths = /** @type {{ paths?: string[] }} */ (event.payload)?.paths ?? [];
  if (paths.length) openPath(paths[0]);
});

// ---- startup ----
// macOS の Dock / Finder からの "Opened" イベント（このウィンドウに割り当てられたファイル）。
// 同じファイルは get_startup_file にも預けられているので、二重に開かないよう取り除いておく。
// 設定を読み終える前に届いた場合は覚えておき、読み込み後に開く（読み込み前だと
// windowSizeMode が既定の "free" のままになり、縦横比合わせが走らない）
/** @type {string | null} */
let pendingOpenFile = null;

appWindow.listen("open-file", (event) => {
  invoke("get_startup_file").catch(() => {});
  const path = /** @type {string} */ (event.payload);
  if (!settingsReady) {
    pendingOpenFile = path;
    return;
  }
  openPath(path);
});

// CLI 引数 / 関連付け起動（Windows）、または起動前に届いた macOS の Opened。
// 設定を読み終えてから開く（縦横比合わせや自動再生を設定どおりにするため）
function openStartupFile() {
  invoke("get_startup_file")
    .then((path) => {
      if (path) openPath(path);
    })
    .catch(() => {});
}

// ---- settings ----
// 設定ウィンドウからの変更は "settings-changed" で届き、その場で反映する

let lastAppliedAlwaysOnTop = null;
let lastAppliedWatchFolder = null;

function applySettings() {
  const opacity = Math.max(20, Math.min(100, Number(settings.backgroundOpacity) || 97));
  app.style.background = hexToRgba(settings.backgroundColor, opacity / 100);
  applyCorners();
  app.classList.toggle("hide-filename", !settings.showFilename);
  img.style.imageRendering = settings.imageRendering;
  bookEl.style.imageRendering = settings.imageRendering;
  video.loop = mediaLoop();
  setVolume(mediaVolume());
  video.muted = mediaMuted();
  const alwaysOnTop = !!settings.alwaysOnTop;
  if (alwaysOnTop !== lastAppliedAlwaysOnTop) {
    lastAppliedAlwaysOnTop = alwaysOnTop;
    appWindow.setAlwaysOnTop(alwaysOnTop).catch(() => {});
  }
  const watchFolder = !!settings.watchFolder;
  if (watchFolder !== lastAppliedWatchFolder) {
    lastAppliedWatchFolder = watchFolder;
    syncWatcher();
  }
}

// 本体ウィンドウ側から設定を書き換える（削除確認の「今後確認しない」・音量・本の綴じ方）。
// settings.json には keys の項目だけを書く（Windows ではファイルごとに別のプロセスで、
// 全体を書き戻すとほかのプロセスで変えた項目を古い値へ戻してしまう）。
// 設定ウィンドウが開いていればそちらの表示も合わせる
async function saveSettings(...keys) {
  if (!keys.length) return;
  const changes = Object.fromEntries(keys.map((key) => [key, settings[key]]));
  try {
    await invoke("save_settings", { settings: changes });
    await emit("settings-changed", { source: appWindow.label, changes });
  } catch (e) {
    showError(e);
  }
}

async function openSettings() {
  hideContextMenu();
  try {
    await invoke("open_settings_window");
  } catch (e) {
    showError(e);
  }
}

// ---- wheel navigation / seek / volume ----
const { wheelDelta, wheelStep, wheelVolume } = createWheelController({
  getSensitivity: () => settings.wheelSensitivity,
  changeVolumeBy,
  volumeStep: VOLUME_STEP,
});

// ---- context menu ----
// 設定を開くショートカットの表示（キー処理側と揃える）
const SETTINGS_ACCEL = IS_MAC ? "\u2318," : "Ctrl+,";

const REVEAL_LABEL = IS_MAC
  ? "Finder で表示"
  : IS_WINDOWS
    ? "エクスプローラーで表示"
    : "ファイルマネージャーで表示";

// 表示中のファイル。書庫内の画像の場合は書庫そのものを指す
function currentFilePath() {
  if (archivePath) return archivePath;
  return index >= 0 && index < images.length ? images[index] : null;
}

// 情報ウィンドウに出すファイル。書庫の中の画像なら書庫とその中のエントリ。
// 本モードの見開きでは前のページ（images[index]）
function infoTarget() {
  if (index < 0 || index >= images.length) return { path: null, entry: null };
  return archivePath
    ? { path: archivePath, entry: images[index] }
    : { path: images[index], entry: null };
}

// ファイルの情報のウィンドウを開く（toggle なら、開いているときは閉じる）
async function openInfo(toggle = false) {
  hideContextMenu();
  try {
    await invoke("open_info_window", { ...infoTarget(), toggle });
  } catch (e) {
    showError(e);
  }
}

// 表示するファイルが変わったら、情報ウィンドウが開いていればその情報に替える
// （開いていなければ Rust 側で何もしない）
function syncInfoWindow() {
  invoke("sync_info_window", infoTarget()).catch(() => {});
}

async function revealCurrent() {
  const path = currentFilePath();
  if (!path) return;
  try {
    await invoke("reveal_in_file_manager", { path });
  } catch (e) {
    showError(e);
  }
}

function buildContextMenu() {
  const hasFile = currentFilePath() !== null;
  return [
    { label: REVEAL_LABEL, disabled: !hasFile, action: revealCurrent },
    { label: "ファイルの情報", accel: "I", disabled: !hasFile, action: () => openInfo() },
    {
      // 「…」は確認ウィンドウが出るときだけ添える
      label: settings.confirmDelete ? "ゴミ箱へ移動…" : "ゴミ箱へ移動",
      accel: "Del",
      disabled: !canDelete(),
      action: deleteCurrent,
    },
    ...mediaMenuItems(),
    // 本モードの項目は画像の一覧のときだけ出す（動画・音楽では出さない）
    ...(canUseBookMode()
      ? [
          { separator: true },
          {
            label: "本モード（2 ページ表示）",
            accel: "B",
            checked: showingBook,
            action: toggleBookMode,
          },
          {
            label: "左開き（左から右へ読む）",
            radio: true,
            checked: settings.bookBinding !== "right",
            action: () => setBookBinding("left"),
          },
          {
            label: "右開き（右から左へ読む）",
            radio: true,
            checked: settings.bookBinding === "right",
            action: () => setBookBinding("right"),
          },
        ]
      : []),
    { separator: true },
    { label: "ファイルを開く…", accel: "O", action: openDialog },
    { label: "フォルダを開く…", accel: "D", action: openFolderDialog },
    { label: "再読み込み", accel: "R", disabled: !hasFile, action: rescan },
    { separator: true },
    { label: "全画面表示", accel: "F", action: toggleFullscreen },
    { separator: true },
    { label: "設定…", accel: SETTINGS_ACCEL, action: openSettings },
    { label: "終了", accel: "Esc", action: () => appWindow.close().catch(() => {}) },
  ];
}

// 再生速度は動画・音楽の両方で出し、音声・字幕・チャプターは動画のときだけ足す
function mediaMenuItems() {
  if (!showingMedia) return [];
  const rate = playbackRateMenuItem(video.playbackRate, setPlaybackRate);
  if (!showingVideo) return [{ separator: true }, rate];
  return [
    { separator: true },
    rate,
    audioMenuItem(),
    subtitleMenuItem(),
    chapterMenuItem(videoChapters, video.currentTime, jumpToChapter),
  ];
}

// 右クリックメニューの「音声」。音声が 2 つ以上あるときだけ選べる
function audioMenuItem() {
  const tracks = currentAudioTrackList();
  const count = tracks?.length ?? 0;
  const selected = selectedAudioTrack(tracks);
  const items = [];
  for (let i = 0; i < count; i++) {
    // 再生できない音声（macOS の MKV で非対応のコーデック）はグレーアウトしてコーデック名を添える
    const disabled = !!tracks[i].disabled;
    items.push({
      label:
        audioTrackLabel(tracks[i], i) + (disabled ? `（${tracks[i].codec}・再生できません）` : ""),
      radio: true,
      checked: selected === i,
      disabled,
      action: () => selectAudioTrack(i),
    });
  }
  return { label: "音声", disabled: count < 2, submenu: items };
}

const { openContextMenu, hideContextMenu } = createContextMenu({
  ctxmenu,
  buildItems: buildContextMenu,
});

window.addEventListener(
  "mousedown",
  (e) => {
    pressClosedMenu = !ctxmenu.hidden && !ctxmenu.contains(/** @type {Node} */ (e.target));
    if (pressClosedMenu) hideContextMenu();
  },
  true
);
window.addEventListener("blur", hideContextMenu);
window.addEventListener("resize", hideContextMenu);

listen("settings-changed", (event) => {
  const next = mergeSettingsEvent(settings, event.payload, appWindow.label);
  if (!next) return;
  if (!settingsLoaded) {
    const payload = /** @type {Record<string, any>} */ (event.payload);
    const changes =
      payload &&
      typeof payload === "object" &&
      payload.changes &&
      typeof payload.changes === "object"
        ? payload.changes
        : payload;
    Object.assign(startupDeltas, changes);
  }
  const previousMode = settings.windowSizeMode;
  const previousBinding = settings.bookBinding;
  const previousFfmpeg = settings.ffmpegPath;
  settings = next;
  settingsReady = true;
  applySettings();
  if (!settings.videoSeekPreview || settings.ffmpegPath !== previousFfmpeg) {
    videoPreview.clear();
    clearTipImg(vbTipImg);
  }
  if (showingBook && settings.bookBinding !== previousBinding) show();
  // ウィンドウのサイズの設定を切り替えたら、その設定の枠（「自由に変更」の 1 つ /
  // 「メディアに合わせる」の表示中の種類）の大きさ・位置へ戻し、縦横比を合わせ直す
  if (settings.windowSizeMode !== previousMode) {
    syncWindowKind();
    fitWindowToImage();
  }
});

invoke("load_settings")
  .then((saved) => {
    settingsLoaded = true;
    const base = saved && typeof saved === "object" ? saved : {};
    settings = normalizeSettings({ ...base, ...startupDeltas });
    startupDeltas = {};
    applySettings();
  })
  .catch(() => {
    settingsLoaded = true;
    startupDeltas = {};
    applySettings();
  })
  .finally(() => {
    settingsReady = true;
    if (pendingOpenFile) {
      const path = pendingOpenFile;
      pendingOpenFile = null;
      openPath(path);
    } else {
      openStartupFile();
    }
  });
