// OS のメディアキー・再生コントロール連携（Media Session API）
// WebView 標準の navigator.mediaSession を通じて、Windows の音量オーバーレイ（SMTC）や
// macOS のコントロールセンター（再生中ウィジェット）、キーボードの物理メディアキーから
// 再生 / 一時停止・前後トラック・シークを操作できるようにする。

const STATIC_ACTIONS = /** @type {const} */ ([
  "play",
  "pause",
  "stop",
  "seekbackward",
  "seekforward",
  "seekto",
]);

const ALL_ACTIONS = /** @type {const} */ ([...STATIC_ACTIONS, "previoustrack", "nexttrack"]);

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
  if (bytes[0] === 0x00 && bytes[1] === 0x00 && bytes[2] === 0x01 && bytes[3] === 0x00) {
    return "image/x-icon";
  }
  if (
    (bytes[0] === 0x49 && bytes[1] === 0x49 && bytes[2] === 0x2a && bytes[3] === 0x00) ||
    (bytes[0] === 0x4d && bytes[1] === 0x4d && bytes[2] === 0x00 && bytes[3] === 0x2a)
  ) {
    return "image/tiff";
  }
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
    if (brand === "heic" || brand === "heix" || brand === "hevc" || brand === "hevx") {
      return "image/heic";
    }
    if (brand === "mif1" || brand === "msf1") return "image/heif";
  }
  return "";
}

/**
 * navigator.mediaSession のメタデータ・再生状態・アクションハンドラをまとめて管理する。
 * 画像閲覧中や別ウィンドウ（macOS マルチウィンドウ）で不要な WebView IPC が走らないよう、
 * 非アクティブ時は navigator.mediaSession に一切触れない。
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
  let sessionDirty = false;
  let actionsRegistered = false;
  /** @type {boolean | null} */
  let prevEnabled = null;
  /** @type {boolean | null} */
  let nextEnabled = null;
  let hasPositionState = false;

  /** @type {Record<(typeof STATIC_ACTIONS)[number], MediaSessionActionHandler>} */
  const staticHandlers = {
    play: () => onPlay?.(),
    pause: () => onPause?.(),
    stop: () => onStop?.(),
    seekbackward: (details) => {
      onSeekBy?.(-(details?.seekOffset || seekStep));
    },
    seekforward: (details) => {
      onSeekBy?.(details?.seekOffset || seekStep);
    },
    seekto: (details) => {
      if (Number.isFinite(details?.seekTime)) onSeekTo?.(details.seekTime);
    },
  };
  const handlePrev = () => onPrev?.();
  const handleNext = () => onNext?.();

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
    if (!hasPositionState) return;
    hasPositionState = false;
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
    sessionDirty = true;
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
   * 物理メディアキー・OS コントロールのハンドラを現在の状態に合わせて差分更新する。
   * 前後のトラックが無いときは null を渡し、OS 側のボタンを無効表示にする。
   * @param {{ active: boolean, canPrev?: boolean, canNext?: boolean }} state
   */
  function updateActions({ active, canPrev = false, canNext = false }) {
    if (!mediaSession) return;
    if (!active) {
      if (!actionsRegistered) return;
      for (const action of ALL_ACTIONS) setHandler(action, null);
      actionsRegistered = false;
      prevEnabled = null;
      nextEnabled = null;
      return;
    }
    if (!actionsRegistered) {
      for (const action of STATIC_ACTIONS) setHandler(action, staticHandlers[action]);
      actionsRegistered = true;
    }
    const nextPrev = Boolean(canPrev);
    if (prevEnabled !== nextPrev) {
      setHandler("previoustrack", nextPrev ? handlePrev : null);
      prevEnabled = nextPrev;
    }
    const nextNext = Boolean(canNext);
    if (nextEnabled !== nextNext) {
      setHandler("nexttrack", nextNext ? handleNext : null);
      nextEnabled = nextNext;
    }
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
      if (!sessionDirty) return;
      if (mediaSession.playbackState !== "none") mediaSession.playbackState = "none";
      clearPositionState();
      return;
    }
    sessionDirty = true;
    const nextState = paused ? "paused" : "playing";
    if (mediaSession.playbackState !== nextState) mediaSession.playbackState = nextState;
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
      hasPositionState = true;
    } catch {
      // 無効な値による例外で再生を止めない
    }
  }

  // 画像表示・空画面へ切り替わったときに OS 側の表示とハンドラをすべて手放す
  function clear() {
    lastMetadata = null;
    if (!mediaSession || (!sessionDirty && !actionsRegistered)) return;
    if (sessionDirty) {
      mediaSession.metadata = null;
      if (mediaSession.playbackState !== "none") mediaSession.playbackState = "none";
      clearPositionState();
      sessionDirty = false;
    }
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
