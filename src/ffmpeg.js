import { buildCheckViewModel, matchFfmpegCheck, normalizeFfmpegPath } from "./ffmpeg-format.js";
import { mergeSettingsEvent, normalizeSettings, SETTINGS_DEFAULTS } from "./settings-defs.js";
import { applyTheme } from "./theme.js";

// FFmpeg 連携ウィンドウ。ユーザーが独自に導入した FFmpeg の実行ファイルを指定し、
// 生存・種別・バージョンおよび主要エンコーダの確認を行う。

const tauri = window.__TAURI__ ?? {};
/** @type {import("./types.d.ts").TauriInvoke} */
const invoke =
  tauri.core?.invoke ?? (() => Promise.reject(new Error("Tauri API を利用できません")));
const emit = tauri.event?.emit ?? (() => Promise.resolve());
const listen = tauri.event?.listen ?? (() => Promise.resolve());
const openDialog = tauri.dialog?.open ?? null;
const ffmpegWindow = tauri.window?.getCurrentWindow?.() ?? null;
const ownLabel = ffmpegWindow?.label ?? "ffmpeg";

// 閉じても破棄はされず（Rust 側で隠すだけ）、次に開くときは同じウィンドウを使う
function closeWindow() {
  ffmpegWindow?.close().catch(() => {});
}

document.getElementById("s-close").addEventListener("click", closeWindow);
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !e.isComposing) closeWindow();
});
// パス入力欄と結果のコピー領域以外はブラウザ既定のコンテキストメニューを出さない
window.addEventListener("contextmenu", (e) => {
  const target = /** @type {HTMLElement | null} */ (e.target);
  if (!target?.closest("input, textarea, .info-value")) {
    e.preventDefault();
  }
});

// macOS だけ閉じるボタンを信号機ボタンにする（設定ウィンドウと同じ）
const winEl = document.getElementById("win");
const IS_MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
winEl.classList.toggle("mac", IS_MAC);
function syncActive() {
  winEl.classList.toggle("inactive", !document.hasFocus());
}
window.addEventListener("focus", syncActive);
window.addEventListener("blur", syncActive);
syncActive();

const pathInput = /** @type {HTMLInputElement} */ (document.getElementById("ff-path"));
const pathHintEl = /** @type {HTMLElement} */ (document.getElementById("ff-path-hint"));
const browseBtn = /** @type {HTMLButtonElement} */ (document.getElementById("ff-browse"));
const checkBtn = /** @type {HTMLButtonElement} */ (document.getElementById("ff-check"));
const clearBtn = /** @type {HTMLButtonElement} */ (document.getElementById("ff-clear"));
const resultEl = /** @type {HTMLElement} */ (document.getElementById("ff-result"));
const statusEl = /** @type {HTMLElement} */ (document.getElementById("s-status"));

pathInput.placeholder = IS_MAC ? "/opt/homebrew/bin/ffmpeg" : "C:\\ffmpeg\\bin\\ffmpeg.exe";
pathHintEl.textContent = IS_MAC
  ? "例: /opt/homebrew/bin/ffmpeg（ファイル選択ダイアログ内で ⌘ + Shift + G を押すとパスから直接移動できます）"
  : "例: C:\\ffmpeg\\bin\\ffmpeg.exe（ffmpeg.exe 本体を指定してください）";

let settings = { ...SETTINGS_DEFAULTS };
let checking = false;
let checkToken = 0;
let statusTimer = null;

function setStatus(text, isError = false) {
  statusEl.textContent = text;
  statusEl.classList.toggle("error", !!isError);
  clearTimeout(statusTimer);
  if (!isError && text) {
    statusTimer = setTimeout(() => {
      statusEl.textContent = "";
    }, 1800);
  }
}

function syncButtons() {
  const hasInput = normalizeFfmpegPath(pathInput.value).length > 0;
  const hasSaved = normalizeFfmpegPath(settings.ffmpegPath).length > 0;
  browseBtn.disabled = checking;
  pathInput.disabled = checking;
  checkBtn.disabled = checking || !hasInput;
  clearBtn.disabled = checking || (!hasInput && !hasSaved);
}

function renderEmpty(hasPath) {
  resultEl.replaceChildren();
  const msg = document.createElement("div");
  msg.className = "ff-empty";
  msg.textContent = hasPath
    ? "未確認です。「確認」を押すと、FFmpeg の生存・種別・バージョンと対応機能を確認します。"
    : "FFmpeg が指定されていません。「参照…」から実行ファイルを選ぶか、パスを入力して「確認」を押してください。";
  resultEl.appendChild(msg);
}

function renderChecking() {
  resultEl.replaceChildren();
  const msg = document.createElement("div");
  msg.className = "ff-empty";
  msg.textContent = "FFmpeg を確認しています…";
  resultEl.appendChild(msg);
}

/** @param {import("./types.d.ts").FfmpegCheckResult} result */
function renderResult(result) {
  const vm = buildCheckViewModel(result);
  resultEl.replaceChildren();

  const head = document.createElement("div");
  head.className = `ff-status-head ${vm.status}`;
  const badge = document.createElement("span");
  badge.className = `ff-badge ${vm.status}`;
  badge.textContent = vm.badge;
  const summary = document.createElement("span");
  summary.className = "ff-summary";
  summary.textContent = vm.summary;
  head.append(badge, summary);
  resultEl.appendChild(head);

  if (vm.error) {
    const err = document.createElement("div");
    err.className = "ff-message error";
    err.textContent = vm.error;
    resultEl.appendChild(err);
  }
  if (vm.warning) {
    const warn = document.createElement("div");
    warn.className = "ff-message warning";
    warn.textContent = vm.warning;
    resultEl.appendChild(warn);
  }

  for (const row of vm.rows) {
    const line = document.createElement("div");
    line.className = "info-row";
    const label = document.createElement("span");
    label.className = "info-label";
    label.textContent = row.label;
    const value = document.createElement("span");
    value.className = "info-value";
    value.textContent = row.value;
    line.append(label, value);
    resultEl.appendChild(line);
  }
}

let settingsLoaded = false;
/** @type {Record<string, any>} */
let startupDeltas = {};

/** @param {string} path */
async function saveFfmpegPath(path, statusText = "保存しました") {
  const changes = { ffmpegPath: path, ffmpegCheck: null };
  settings = { ...settings, ...changes };
  try {
    await invoke("save_settings", { settings: changes });
    emit("settings-changed", { source: ownLabel, changes }).catch(() => {});
    if (statusText) setStatus(statusText);
  } catch (e) {
    setStatus(String(e), true);
  }
}

/** @param {import("./types.d.ts").FfmpegCheckResult} result */
async function saveFfmpegCheck(result) {
  const changes = { ffmpegCheck: result };
  settings = { ...settings, ...changes };
  try {
    await invoke("save_settings", { settings: changes });
    emit("settings-changed", { source: ownLabel, changes }).catch(() => {});
  } catch (e) {
    setStatus(String(e), true);
  }
}

/** @param {string} path */
async function runCheck(path) {
  const normalized = normalizeFfmpegPath(path);
  pathInput.value = normalized;
  if (!normalized) {
    renderEmpty(false);
    syncButtons();
    return;
  }

  const token = ++checkToken;
  checking = true;
  syncButtons();
  renderChecking();

  /** @type {import("./types.d.ts").FfmpegCheckResult | null} */
  let result = null;
  try {
    result = await invoke("check_ffmpeg", { path: normalized });
  } catch (e) {
    result = {
      ok: false,
      summary: "確認中にエラーが発生しました",
      error: String(e),
      path: normalized,
      version: null,
      versionLine: null,
      capabilities: null,
      checkedAt: Date.now(),
    };
  }
  if (token !== checkToken) return;
  checking = false;
  renderResult(result);
  syncButtons();
  if (normalized === normalizeFfmpegPath(settings.ffmpegPath)) {
    await saveFfmpegCheck(result);
  }
}

browseBtn.addEventListener("click", async () => {
  if (!openDialog) {
    setStatus("ファイル選択ダイアログを開けません", true);
    return;
  }
  const token = ++checkToken;
  browseBtn.disabled = true;
  checkBtn.disabled = true;
  try {
    const selected = await openDialog({
      multiple: false,
      directory: false,
      ...(IS_MAC ? {} : { filters: [{ name: "実行ファイル", extensions: ["exe"] }] }),
    });
    if (token !== checkToken || typeof selected !== "string" || !selected) return;
    const normalized = normalizeFfmpegPath(selected);
    pathInput.value = normalized;
    await saveFfmpegPath(normalized, "パスを保存しました");
    if (token !== checkToken) return;
    // FFmpeg を指定した初回はその場で自動的に生存・種別・バージョン確認を行う
    await runCheck(normalized);
  } catch (e) {
    setStatus(String(e), true);
  } finally {
    syncButtons();
  }
});

async function commitAndCheck() {
  const normalized = normalizeFfmpegPath(pathInput.value);
  pathInput.value = normalized;
  if (!normalized) {
    renderEmpty(false);
    syncButtons();
    return;
  }
  const token = ++checkToken;
  const changed = normalized !== normalizeFfmpegPath(settings.ffmpegPath);
  if (changed) {
    await saveFfmpegPath(normalized, "パスを保存しました");
    if (token !== checkToken) return;
  }
  await runCheck(normalized);
}

checkBtn.addEventListener("click", () => {
  commitAndCheck();
});

pathInput.addEventListener("input", () => {
  syncButtons();
});

pathInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.isComposing) {
    e.preventDefault();
    commitAndCheck();
  }
});

clearBtn.addEventListener("click", async () => {
  checkToken++;
  checking = false;
  pathInput.value = "";
  await saveFfmpegPath("", "連携を解除しました");
  renderEmpty(false);
  syncButtons();
});

// 配色は設定ウィンドウと同じく設定の背景色から作り、変わったら追従する。
// 背景は設定ウィンドウと同じく「背景の不透明度」によらず常に不透明（100%）にする
function applyFfmpegTheme(nextSettings) {
  applyTheme({ ...nextSettings, backgroundOpacity: 100 });
}

function renderSavedState() {
  const savedPath = normalizeFfmpegPath(settings.ffmpegPath);
  pathInput.value = savedPath;
  const savedCheck = matchFfmpegCheck(savedPath, settings.ffmpegCheck);
  if (savedCheck) renderResult(savedCheck);
  else renderEmpty(savedPath.length > 0);
  syncButtons();
}

listen("settings-changed", (event) => {
  const next = mergeSettingsEvent(settings, event.payload, ownLabel);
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
  const prevPath = normalizeFfmpegPath(settings.ffmpegPath);
  const prevCheckedAt = settings.ffmpegCheck?.checkedAt ?? 0;
  settings = next;
  applyFfmpegTheme(settings);
  const nextPath = normalizeFfmpegPath(settings.ffmpegPath);
  const nextCheckedAt = settings.ffmpegCheck?.checkedAt ?? 0;
  if (!checking && (nextPath !== prevPath || nextCheckedAt !== prevCheckedAt)) {
    renderSavedState();
  }
});

applyFfmpegTheme(SETTINGS_DEFAULTS);
renderEmpty(false);
syncButtons();

invoke("load_settings")
  .then((saved) => {
    settingsLoaded = true;
    const base = saved && typeof saved === "object" ? saved : {};
    settings = normalizeSettings({ ...base, ...startupDeltas });
    startupDeltas = {};
    applyFfmpegTheme(settings);
    renderSavedState();
  })
  .catch((e) => {
    settingsLoaded = true;
    startupDeltas = {};
    setStatus(String(e), true);
  });
