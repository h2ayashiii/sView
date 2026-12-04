// 動画・音楽の再生速度変更と動画のコマ送り・コマ戻しの計算ロジック

export const PLAYBACK_RATES = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];
export const DEFAULT_PLAYBACK_RATE = 1;
// <video> 単体からは正確なフレームレートを取得できないため、1 コマは 1/30 秒とする
export const FRAME_STEP_S = 1 / 30;

const RATE_EPSILON = 0.001;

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
