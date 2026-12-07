// ファイルの情報ウィンドウ（info.js）の表示用の小さな処理（DOM を使わないのでテストできる）

/**
 * 日時の行（UNIX 時刻・ミリ秒）を利用者の地域の時刻で書く（「2024/05/06 7:08:09」）
 * @param {number} ms
 * @param {string} [locale]
 */
export function formatInfoTime(ms, locale = "ja-JP") {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "";
  return date.toLocaleString(locale);
}

// 1 行レイアウトではなく長文ブロックとして表示する文字数の目安
export const INFO_LONG_VALUE_LEN = 120;

/**
 * 値が長文・複数行として扱うべきか判定する
 * @param {string} text
 * @returns {boolean}
 */
export function isLongInfoValue(text) {
  return text.includes("\n") || text.length >= INFO_LONG_VALUE_LEN;
}

/**
 * 情報全体をコピー用のテキストにする（見出しは【】で囲み、行は「名前: 値」）
 * @param {import("./types.d.ts").MediaInfo} info
 * @param {string} [locale]
 */
export function infoToText(info, locale = "ja-JP") {
  const lines = [info.name];
  for (const section of info.sections) {
    if (!section.rows.length) continue;
    lines.push("", `【${section.title}】`);
    for (const row of section.rows) {
      const value = row.time != null ? formatInfoTime(row.time, locale) : row.value;
      if (value.includes("\n")) {
        lines.push(`${row.label}:`, value);
      } else {
        lines.push(`${row.label}: ${value}`);
      }
    }
  }
  return `${lines.join("\n")}\n`;
}

// ビューアで I を押して情報ウィンドウが開いた直後、フォーカス移動に伴い
// 同じキー入力が情報ウィンドウ側へ届いて即閉じるのを防ぐ待ち時間（ms）
export const INFO_TOGGLE_GUARD_MS = 250;

/**
 * 情報ウィンドウの keydown でウィンドウを閉じるべきか判定する。
 * Esc は開いた直後でも即閉じ、I は開いた直後の誤爆を防ぐため一定時間内は無視する。
 *
 * @param {{ key: string, metaKey?: boolean, ctrlKey?: boolean, altKey?: boolean, repeat?: boolean, isComposing?: boolean }} e
 * @param {number} openedAt ウィンドウが表示・フォーカスされた時刻（ms）
 * @param {number} now 現在時刻（ms）
 * @returns {boolean}
 */
export function shouldCloseInfoOnKey(e, openedAt, now) {
  if (e.isComposing || e.repeat || e.metaKey || e.ctrlKey || e.altKey) return false;
  if (e.key === "Escape") return true;
  if (e.key === "i" || e.key === "I") {
    return now - openedAt >= INFO_TOGGLE_GUARD_MS;
  }
  return false;
}
