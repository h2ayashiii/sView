import {
  formatInfoTime,
  infoToText,
  isLongInfoValue,
  shouldCloseInfoOnKey,
} from "./info-format.js";
import { mergeSettingsEvent, normalizeSettings, SETTINGS_DEFAULTS } from "./settings-defs.js";
import { applyTheme } from "./theme.js";

// ファイルの情報ウィンドウ。ビューアが表示中のファイルの情報（Rust の media_info）を出す。
// 出すファイルは Rust 側が覚えていて、開いたとき・ビューアの表示が変わったときに
// "info-target" で届く（読み込み前に開かれた分は get_info_target で受け取る）

const tauri = window.__TAURI__ ?? {};
/** @type {import("./types.d.ts").TauriInvoke} */
const invoke =
  tauri.core?.invoke ?? (() => Promise.reject(new Error("Tauri API を利用できません")));
const listen = tauri.event?.listen ?? (() => Promise.resolve());
const infoWindow = tauri.window?.getCurrentWindow?.() ?? null;

const body = document.getElementById("s-body");
const copyButton = /** @type {HTMLButtonElement} */ (document.getElementById("info-copy"));

// ビューアで I を押して開いた直後に、フォーカス移動に伴う同じキー入力で
// すぐ閉じてしまうのを防ぐため、表示・フォーカスされた時刻を覚えておく
let openedAt = performance.now();
function markOpened() {
  openedAt = performance.now();
}

// 閉じても破棄はされず（Rust 側で隠すだけ）、次に開くときは同じウィンドウを使う
function closeWindow() {
  infoWindow?.close().catch(() => {});
}

document.getElementById("s-close").addEventListener("click", closeWindow);
window.addEventListener("keydown", (e) => {
  // ビューアと同じ I でも閉じる（開け閉めを同じキーでできるように）
  if (shouldCloseInfoOnKey(e, openedAt, performance.now())) {
    e.preventDefault();
    closeWindow();
  }
});
window.addEventListener("contextmenu", (e) => e.preventDefault());

// macOS だけ閉じるボタンを信号機ボタンにする（設定ウィンドウと同じ）
const winEl = document.getElementById("win");
const IS_MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
winEl.classList.toggle("mac", IS_MAC);
function syncActive() {
  winEl.classList.toggle("inactive", !document.hasFocus());
}
window.addEventListener("focus", () => {
  markOpened();
  syncActive();
});
window.addEventListener("blur", syncActive);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) {
    markOpened();
    requestAnimationFrame(updateLongItemToggles);
  }
});
window.addEventListener("resize", () => {
  if (renderedLongItems.length) requestAnimationFrame(updateLongItemToggles);
});
syncActive();

/** @type {import("./types.d.ts").MediaInfo | null} */
let shown = null;
/** @type {Array<{ value: HTMLElement, toggle: HTMLButtonElement }>} */
let renderedLongItems = [];

function updateLongItemToggles() {
  const states = renderedLongItems.map((item) => ({
    toggle: item.toggle,
    show:
      item.value.classList.contains("expanded") ||
      item.value.scrollHeight > item.value.clientHeight + 2,
  }));
  for (const { toggle, show } of states) {
    toggle.hidden = !show;
  }
}

function message(text, className = "info-message") {
  shown = null;
  renderedLongItems = [];
  copyButton.hidden = true;
  body.replaceChildren();
  const el = document.createElement("div");
  el.className = className;
  el.textContent = text;
  body.appendChild(el);
}

/** @param {string} text */
async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // クリップボード API が使えないときは、隠したテキスト欄を選んでコピーする
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    return ok;
  }
}

/** @type {WeakMap<HTMLButtonElement, number>} */
const copyTimers = new WeakMap();

/**
 * ボタン押下時のコピーと一時フィードバック（「コピーしました」）をまとめて扱う
 * @param {HTMLButtonElement} button
 * @param {string} text
 */
async function copyWithFeedback(button, text) {
  const ok = await copyText(text);
  button.textContent = ok ? "コピーしました" : "コピーできません";
  const prev = copyTimers.get(button);
  if (prev != null) clearTimeout(prev);
  copyTimers.set(
    button,
    window.setTimeout(() => {
      button.textContent = "コピー";
      copyTimers.delete(button);
    }, 1500)
  );
}

/** @param {import("./types.d.ts").MediaInfo} info */
function render(info) {
  shown = info;
  renderedLongItems = [];
  copyButton.hidden = false;
  body.replaceChildren();
  const head = document.createElement("div");
  head.className = "info-name";
  head.textContent = info.name;
  head.title = info.name;
  body.appendChild(head);
  if (info.warning) {
    const warn = document.createElement("div");
    warn.className = "info-warning";
    warn.textContent = `一部の情報を読めませんでした: ${info.warning}`;
    body.appendChild(warn);
  }
  for (const section of info.sections) {
    if (!section.rows.length) continue;
    const title = document.createElement("div");
    title.className = "section-title";
    title.textContent = section.title;
    body.appendChild(title);
    for (const row of section.rows) {
      const text = row.time != null ? formatInfoTime(row.time) : row.value;
      const line = document.createElement("div");
      const label = document.createElement("span");
      label.className = "info-label";
      label.textContent = row.label;

      if (isLongInfoValue(text)) {
        line.className = "info-row long";
        const rowHead = document.createElement("div");
        rowHead.className = "info-long-head";
        const actions = document.createElement("div");
        actions.className = "info-long-actions";

        const toggleBtn = document.createElement("button");
        toggleBtn.type = "button";
        toggleBtn.className = "info-mini-btn";
        toggleBtn.textContent = "すべて表示";
        toggleBtn.hidden = true;

        const itemCopy = document.createElement("button");
        itemCopy.type = "button";
        itemCopy.className = "info-mini-btn";
        itemCopy.textContent = "コピー";
        itemCopy.addEventListener("click", () => {
          copyWithFeedback(itemCopy, text);
        });

        const value = document.createElement("div");
        value.className = "info-long-value";
        value.textContent = text;
        toggleBtn.addEventListener("click", () => {
          const expanded = value.classList.toggle("expanded");
          toggleBtn.textContent = expanded ? "折りたたむ" : "すべて表示";
        });

        actions.append(toggleBtn, itemCopy);
        rowHead.append(label, actions);
        line.append(rowHead, value);
        renderedLongItems.push({ value, toggle: toggleBtn });
      } else {
        line.className = "info-row";
        const value = document.createElement("span");
        value.className = "info-value";
        value.textContent = text;
        line.append(label, value);
      }
      body.appendChild(line);
    }
  }
  // 描画後にボックスから溢れる項目だけ「すべて表示」を出す
  if (renderedLongItems.length) {
    requestAnimationFrame(updateLongItemToggles);
  }
}

// 要求の世代。読み込み中に別のファイルへ替わったら、古い結果は捨てる
let token = 0;
/** @type {string | null} */
let currentKey = null;

/** @param {import("./types.d.ts").InfoTarget | null} target */
async function load(target) {
  const t = ++token;
  currentKey = target ? JSON.stringify([target.path, target.entry ?? null]) : null;
  if (!target?.path) {
    message("ファイルを表示していません");
    return;
  }
  // すぐ読めることが多いので、少し待ってから「読み込み中」を出す（ちらつかせない）
  const pending = setTimeout(() => {
    if (t === token) message("読み込み中…");
  }, 200);
  try {
    const info = await invoke("media_info", { path: target.path, entry: target.entry ?? null });
    if (t === token) render(info);
  } catch (e) {
    if (t === token) message(`情報を読めません: ${e}`, "info-message error");
  } finally {
    clearTimeout(pending);
  }
}

// 開き直したとき（同じファイルでも）は Rust 側が改めて送ってくるので、そのたびに読み直す
infoWindow
  ?.listen("info-target", (/** @type {{ payload: any }} */ event) => {
    markOpened();
    load(event.payload ?? null);
  })
  .catch(() => {});

invoke("get_info_target")
  .then((target) => {
    // 先にイベントで受け取っていれば読み直さない
    if (token === 0) load(target);
  })
  .catch(() => {
    if (token === 0) message("ファイルを表示していません");
  });

// すべての情報をテキストでコピーする
copyButton.addEventListener("click", () => {
  if (!shown) return;
  copyWithFeedback(copyButton, infoToText(shown));
});

// 配色は設定ウィンドウと同じく設定の背景色から作り、変わったら追従する。
// 背景は設定ウィンドウと同じく「背景の不透明度」によらず常に不透明（100%）にする
function applyInfoTheme(settings) {
  applyTheme({ ...settings, backgroundOpacity: 100 });
}

let settings = { ...SETTINGS_DEFAULTS };
let settingsLoaded = false;
/** @type {Record<string, any>} */
let startupDeltas = {};

listen("settings-changed", (event) => {
  const next = mergeSettingsEvent(settings, event.payload);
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
  settings = next;
  applyInfoTheme(settings);
});

applyInfoTheme(settings);
invoke("load_settings")
  .then((saved) => {
    settingsLoaded = true;
    const base = saved && typeof saved === "object" ? saved : {};
    settings = normalizeSettings({ ...base, ...startupDeltas });
    startupDeltas = {};
    applyInfoTheme(settings);
  })
  .catch(() => {
    settingsLoaded = true;
    startupDeltas = {};
  });
