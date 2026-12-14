// 動画・音楽の再生速度変更と動画のコマ送り・コマ戻しの計算ロジック

export const PLAYBACK_RATES = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];
export const DEFAULT_PLAYBACK_RATE = 1;
// <video> 単体からは正確なフレームレートを取得できないため、1 コマは 1/30 秒とする
export const FRAME_STEP_S = 1 / 30;

const RATE_EPSILON = 0.001;
// シーク完了待ち中に溜めるコマ数の上限（シークが詰まったときに極端な飛び方を防ぐ）
const MAX_PENDING_FRAME_STEPS = 30;
// 同値代入による無駄な seeking 発火を避けるための最小差（秒）
const SEEK_EPSILON_S = 1e-6;

/**
 * 標準速度（1.0x）かどうかを返す。
 * @param {number} rate
 * @returns {boolean}
 */
export function isDefaultPlaybackRate(rate) {
  return Math.abs(rate - DEFAULT_PLAYBACK_RATE) < RATE_EPSILON;
}

/**
 * 再生速度の表示文字列を返す（例: 1 → "1.0x"、1.5 → "1.5x"、0.25 → "0.25x"）。
 * @param {number} rate
 * @returns {string}
 */
export function formatPlaybackRate(rate) {
  const rounded = Number(rate.toFixed(2));
  return Number.isInteger(rounded) ? `${rounded}.0x` : `${rounded}x`;
}

/**
 * 現在の再生速度から 1 段階速く（delta > 0）または遅く（delta < 0）した速度を返す。
 * @param {number} current
 * @param {number} delta
 * @returns {number}
 */
export function stepPlaybackRate(current, delta) {
  if (delta === 0) return current;
  if (delta > 0) {
    for (const rate of PLAYBACK_RATES) {
      if (rate > current + RATE_EPSILON) return rate;
    }
    return PLAYBACK_RATES[PLAYBACK_RATES.length - 1];
  }
  for (let i = PLAYBACK_RATES.length - 1; i >= 0; i--) {
    if (PLAYBACK_RATES[i] < current - RATE_EPSILON) return PLAYBACK_RATES[i];
  }
  return PLAYBACK_RATES[0];
}

/**
 * コマ送り / コマ戻し後の再生位置（秒）を返す。
 * duration が有限でない場合や、すでに先頭・末尾にいて動けない場合は null を返す
 * （同値代入による無駄な seeking 発火や、duration 到達による ended 遷移を防ぐ）。
 * @param {number} currentTime
 * @param {number} duration
 * @param {number} delta
 * @returns {number | null}
 */
export function nextFrameTime(currentTime, duration, delta) {
  if (!Number.isFinite(duration) || duration <= 0 || delta === 0) return null;
  const now = Number.isFinite(currentTime) ? currentTime : 0;
  if (delta < 0) {
    if (now <= 0) return null;
    return Math.max(0, now + delta * FRAME_STEP_S);
  }
  // duration ちょうどへシークすると最終フレームの表示区間を過ぎて ended になるため 1ms 手前で止める
  const upper = Math.max(0, duration - 0.001);
  if (now >= upper) return null;
  return Math.min(upper, Math.max(0, now + delta * FRAME_STEP_S));
}

/**
 * 動画・音楽のシーク（コマ送り・相対シーク・シークバー操作）を調停する。
 * `video.seeking` 中に連続して `currentTime` を書き換えると、デコードの中断と
 * キーフレームからのやり直しが重なって GPU デコード負荷が跳ね上がるため、
 * 待機中でなければ即座に反映し、`video.seeking` 中は次のように制御する:
 * - 押しっぱなし（repeat）はデコード完了まで間引く（キーを離した直後に止まる）
 * - 連打やドラッグ操作は最後の要求へまとめ、`seeked` 発火時に 1 回だけ反映する
 *
 * @param {{
 *   video: { currentTime: number, duration: number, seeking: boolean },
 *   canStepFrame: () => boolean,
 *   canSeek: () => boolean,
 * }} options
 */
export function createVideoSeeker({ video, canStepFrame, canSeek }) {
  /** @type {number | null} */
  let pendingSeekTime = null;
  let pendingFrameSteps = 0;

  /**
   * @param {number} time
   * @param {number} duration
   */
  function clampTime(time, duration) {
    return Math.min(duration, Math.max(0, time));
  }

  /** @param {number} target */
  function applyTime(target) {
    const now = Number.isFinite(video.currentTime) ? video.currentTime : 0;
    if (Math.abs(target - now) < SEEK_EPSILON_S) return false;
    video.currentTime = target;
    return true;
  }

  /**
   * 一時停止中の動画をコマ戻し / コマ送りする。
   * @param {number} delta
   * @param {boolean} [repeat]
   * @returns {boolean} シークを実行または予約したら true
   */
  function stepFrame(delta, repeat = false) {
    if (!canStepFrame() || delta === 0) return false;
    if (!Number.isFinite(video.duration) || video.duration <= 0) return false;
    if (video.seeking) {
      if (repeat) return false;
      pendingSeekTime = null;
      const nextSteps = pendingFrameSteps + delta;
      pendingFrameSteps = Math.max(
        -MAX_PENDING_FRAME_STEPS,
        Math.min(MAX_PENDING_FRAME_STEPS, nextSteps)
      );
      return true;
    }
    pendingSeekTime = null;
    pendingFrameSteps = 0;
    const next = nextFrameTime(video.currentTime, video.duration, delta);
    if (next === null) return false;
    return applyTime(next);
  }

  /**
   * 相対シーク（±5 秒キー・ホイール ±3 秒など）。
   * 反映後または予約した目標時刻を返す。操作できない・押しっぱなしの間引き時は null。
   * @param {number} seconds
   * @param {boolean} [repeat]
   * @returns {number | null}
   */
  function seekBy(seconds, repeat = false) {
    if (!canSeek() || !Number.isFinite(video.duration) || seconds === 0) return null;
    if (video.seeking) {
      if (repeat) return null;
      pendingFrameSteps = 0;
      const base = pendingSeekTime ?? (Number.isFinite(video.currentTime) ? video.currentTime : 0);
      pendingSeekTime = clampTime(base + seconds, video.duration);
      return pendingSeekTime;
    }
    pendingFrameSteps = 0;
    pendingSeekTime = null;
    const base = Number.isFinite(video.currentTime) ? video.currentTime : 0;
    const target = clampTime(base + seconds, video.duration);
    applyTime(target);
    return target;
  }

  /**
   * 絶対時刻へのシーク（シークバーのドラッグなど）。
   * @param {number} time
   * @returns {number | null}
   */
  function seekTo(time) {
    if (!canSeek() || !Number.isFinite(video.duration) || !Number.isFinite(time)) return null;
    pendingFrameSteps = 0;
    const target = clampTime(time, video.duration);
    if (video.seeking) {
      pendingSeekTime = target;
      return target;
    }
    pendingSeekTime = null;
    applyTime(target);
    return target;
  }

  /**
   * `seeked` 発火時に呼び、待機中に溜まった最後の要求を 1 回だけ反映する。
   * @returns {boolean} 追従シークを発行したら true
   */
  function onSeeked() {
    if (pendingSeekTime !== null) {
      const target = pendingSeekTime;
      pendingSeekTime = null;
      if (!canSeek() || !Number.isFinite(video.duration)) return false;
      return applyTime(clampTime(target, video.duration));
    }
    if (pendingFrameSteps !== 0) {
      const steps = pendingFrameSteps;
      pendingFrameSteps = 0;
      if (!canStepFrame()) return false;
      const next = nextFrameTime(video.currentTime, video.duration, steps);
      if (next === null) return false;
      return applyTime(next);
    }
    return false;
  }

  /** 再生再開時はコマ送り予約だけを取り消す（相対シーク予約は維持する） */
  function clearPendingFrameSteps() {
    pendingFrameSteps = 0;
  }

  /** アンロード・動画切り替え・直接ジャンプ時にすべての予約を取り消す */
  function reset() {
    pendingSeekTime = null;
    pendingFrameSteps = 0;
  }

  /** 予約中の絶対シーク目標時刻（なければ null） */
  function pendingTime() {
    return pendingSeekTime;
  }

  return {
    stepFrame,
    seekBy,
    seekTo,
    onSeeked,
    clearPendingFrameSteps,
    reset,
    pendingTime,
  };
}

/**
 * 右クリックメニューの「再生速度」項目を組み立てる。
 * @param {number} currentRate
 * @param {(rate: number) => void} onSelect
 */
export function playbackRateMenuItem(currentRate, onSelect) {
  return {
    label: "再生速度",
    submenu: PLAYBACK_RATES.map((rate) => ({
      label: isDefaultPlaybackRate(rate) ? "1.0x（標準）" : formatPlaybackRate(rate),
      radio: true,
      checked: Math.abs(currentRate - rate) < RATE_EPSILON,
      action: () => onSelect(rate),
    })),
  };
}
