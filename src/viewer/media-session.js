// OS のメディアキー・再生コントロール連携（Media Session API）
// WebView 標準の navigator.mediaSession を通じて、Windows の音量オーバーレイ（SMTC）や
// macOS のコントロールセンター（再生中ウィジェット）、キーボードの物理メディアキーから
// 再生 / 一時停止・前後トラック・シークを操作できるようにする。

const ALL_ACTIONS = /** @type {const} */ ([
  "play",
  "pause",
  "stop",
  "previoustrack",
  "nexttrack",
  "seekbackward",
  "seekforward",
  "seekto",
]);

/**
 * 画像バイト列の先頭（マジックバイト）から MIME タイプを判定する。
 * 判別できない形式は空文字を返す。
 * @param {Uint8Array | null | undefined} bytes
 * @returns {string}
 */
export function detectImageMime(bytes) {
  if (!bytes || bytes.length < 4) return "";
  if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return "image/jpeg";
  if (bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) {
    return "image/png";
  }
  if (bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x38) {
    return "image/gif";
  }
  if (bytes[0] === 0x42 && bytes[1] === 0x4d) return "image/bmp";
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return "image/webp";
  }
  if (
    bytes.length >= 12 &&
    bytes[4] === 0x66 &&
    bytes[5] === 0x74 &&
    bytes[6] === 0x79 &&
    bytes[7] === 0x70
  ) {
    const brand = String.fromCharCode(bytes[8], bytes[9], bytes[10], bytes[11]);
    if (brand === "avif" || brand === "avis") return "image/avif";
    if (brand === "heic" || brand === "heix" || brand === "mif1") return "image/heic";
  }
  return "";
}

/**
 * navigator.mediaSession のメタデータ・再生状態・アクションハンドラをまとめて管理する。
 * @param {{
 *   mediaSession?: MediaSession | null,
 *   MediaMetadataCtor?: typeof MediaMetadata | null,
 *   seekStep?: number,
 *   onPlay?: () => void,
 *   onPause?: () => void,
 *   onStop?: () => void,
 *   onPrev?: () => void,
 *   onNext?: () => void,
 *   onSeekBy?: (seconds: number) => void,
 *   onSeekTo?: (time: number) => void,
 * }} options
 */
export function createMediaSessionController({
  mediaSession = typeof navigator !== "undefined" ? navigator.mediaSession : null,
  MediaMetadataCtor = typeof MediaMetadata !== "undefined" ? MediaMetadata : null,
  seekStep = 5,
  onPlay,
  onPause,
  onStop,
  onPrev,
  onNext,
  onSeekBy,
  onSeekTo,
} = {}) {
  /** @type {{ title: string, artist: string, album: string } | null} */
  let lastMetadata = null;

  /**
   * @param {MediaSessionAction} action
   * @param {MediaSessionActionHandler | null} handler
   */
  function setHandler(action, handler) {
    if (!mediaSession) return;
    try {
      mediaSession.setActionHandler(action, handler);
    } catch {
      // 古い WebView で未対応のアクションは無視する
    }
  }

  function clearPositionState() {
    if (!mediaSession || typeof mediaSession.setPositionState !== "function") return;
    try {
      mediaSession.setPositionState();
    } catch {
      // 未対応環境や無効な状態の例外は無視する
    }
  }

  /**
   * OS の再生中ウィジェットに表示するメタデータ（曲名・アーティスト・アルバム・アートワーク）を更新する。
   * @param {{ title?: string, artist?: string, album?: string, artworkSrc?: string, artworkType?: string }} info
   */
  function updateMetadata({
    title = "",
    artist = "",
    album = "",
    artworkSrc = "",
    artworkType = "",
  } = {}) {
    if (!mediaSession) return;
    lastMetadata = { title, artist, album };
    if (!MediaMetadataCtor) return;
    /** @type {MediaImage[]} */
    const artwork = artworkSrc
      ? [artworkType ? { src: artworkSrc, type: artworkType } : { src: artworkSrc }]
      : [];
    mediaSession.metadata = new MediaMetadataCtor({
      title,
      artist,
      album,
      artwork,
    });
  }

  // アートワークの読み込みに失敗したとき、曲名などは保ったまま壊れた画像だけを外す
  function clearArtwork() {
    if (!lastMetadata) return;
    updateMetadata(lastMetadata);
  }

  /**
   * 物理メディアキー・OS コントロールのハンドラを現在の状態に合わせて登録 / 解除する。
   * 前後のトラックが無いときは null を渡し、OS 側のボタンを無効表示にする。
   * @param {{ active: boolean, canPrev?: boolean, canNext?: boolean }} state
   */
  function updateActions({ active, canPrev = false, canNext = false }) {
    if (!mediaSession) return;
    if (!active) {
      for (const action of ALL_ACTIONS) setHandler(action, null);
      return;
    }
    setHandler("play", () => onPlay?.());
    setHandler("pause", () => onPause?.());
    setHandler("stop", () => onStop?.());
    setHandler("previoustrack", canPrev ? () => onPrev?.() : null);
    setHandler("nexttrack", canNext ? () => onNext?.() : null);
    setHandler("seekbackward", (details) => {
      onSeekBy?.(-(details?.seekOffset || seekStep));
    });
    setHandler("seekforward", (details) => {
      onSeekBy?.(details?.seekOffset || seekStep);
    });
    setHandler("seekto", (details) => {
      if (Number.isFinite(details?.seekTime)) onSeekTo?.(details.seekTime);
    });
  }

  /**
   * 再生状態（playing / paused / none）とシーク位置を OS 側へ伝える。
   * @param {{ active: boolean, paused?: boolean, duration?: number, currentTime?: number, playbackRate?: number }} state
   */
  function updatePlaybackState({
    active,
    paused = true,
    duration = Number.NaN,
    currentTime = 0,
    playbackRate = 1,
  }) {
    if (!mediaSession) return;
    if (!active) {
      mediaSession.playbackState = "none";
      clearPositionState();
      return;
    }
    mediaSession.playbackState = paused ? "paused" : "playing";
    if (typeof mediaSession.setPositionState !== "function") return;
    if (!Number.isFinite(duration) || duration <= 0) {
      clearPositionState();
      return;
    }
    const position = Number.isFinite(currentTime)
      ? Math.min(duration, Math.max(0, currentTime))
      : 0;
    const rate = Number.isFinite(playbackRate) && playbackRate > 0 ? playbackRate : 1;
    try {
      mediaSession.setPositionState({
        duration,
        playbackRate: rate,
        position,
      });
    } catch {
      // 無効な値による例外で再生を止めない
    }
  }

  // 画像表示・空画面へ切り替わったときに OS 側の表示とハンドラをすべて手放す
  function clear() {
    lastMetadata = null;
    if (!mediaSession) return;
    mediaSession.metadata = null;
    mediaSession.playbackState = "none";
    clearPositionState();
    updateActions({ active: false });
  }

  return {
    updateMetadata,
    clearArtwork,
    updateActions,
    updatePlaybackState,
    clear,
  };
}
