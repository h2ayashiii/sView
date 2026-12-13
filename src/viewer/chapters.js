// 動画のチャプター表示・位置計算・メニュー生成

import { formatTime } from "./media-types.js";

/**
 * 指定時刻に該当するチャプターの番号を返す（無ければ -1）
 * @param {import("../types.d.ts").VideoChapter[]} chapters
 * @param {number} time
 * @returns {number}
 */
export function chapterAtTime(chapters, time) {
  if (!Array.isArray(chapters) || chapters.length === 0 || !Number.isFinite(time)) return -1;
  let found = -1;
  for (let i = 0; i < chapters.length; i++) {
    if (time + 0.05 >= chapters[i].start) found = i;
    else break;
  }
  return found;
}

/**
 * シークバー上に目盛りとして打つチャプター境界の比率（0 < r < 1）を返す
 * @param {import("../types.d.ts").VideoChapter[]} chapters
 * @param {number} duration
 * @returns {number[]}
 */
export function chapterMarkerRatios(chapters, duration) {
  if (!Array.isArray(chapters) || !Number.isFinite(duration) || duration <= 0) return [];
  /** @type {number[]} */
  const ratios = [];
  for (const ch of chapters) {
    const r = ch.start / duration;
    if (r > 0.005 && r < 0.995) ratios.push(r);
  }
  return ratios;
}

/**
 * シークバーの吹き出しに表示するテキスト（時刻、チャプターがあればタイトルも添える）
 * @param {number} time
 * @param {import("../types.d.ts").VideoChapter[]} chapters
 * @returns {string}
 */
export function formatSeekTipText(time, chapters) {
  const base = formatTime(time);
  const idx = chapterAtTime(chapters, time);
  if (idx < 0 || !chapters[idx]?.title) return base;
  return `${base} · ${chapters[idx].title}`;
}

/**
 * 右クリックメニューの「チャプター」項目を組み立てる
 * @param {import("../types.d.ts").VideoChapter[]} chapters
 * @param {number} currentTime
 * @param {(start: number) => void} onSelect
 */
export function chapterMenuItem(chapters, currentTime, onSelect) {
  const list = Array.isArray(chapters) ? chapters : [];
  const current = chapterAtTime(list, currentTime);
  const items = list.map((ch, i) => ({
    label: `${formatTime(ch.start)}  ${ch.title || `チャプター ${i + 1}`}`,
    radio: true,
    checked: current === i,
    action: () => onSelect(ch.start),
  }));
  return {
    label: "チャプター",
    disabled: items.length === 0,
    submenu: items,
  };
}
