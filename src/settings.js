import { ffmpegStatusBadge } from "./ffmpeg-format.js";
import {
  HIDDEN_DEFAULTS,
  mergeSettingsEvent,
  normalizeSettings,
  SETTINGS_DEFAULTS,
  SETTINGS_SECTIONS,
  SETTINGS_TABS,
} from "./settings-defs.js";
import { applyTheme } from "./theme.js";

// 設定ウィンドウ。SETTINGS_SECTIONS から UI を組み立て、変更のたびに
// 保存 → 本体ウィンドウへ通知する（適用ボタンは置かない）。
// Tauri API が取れなくても、閉じる操作だけは必ず効くようにここから先に用意する。
const tauri = window.__TAURI__ ?? {};
/** @type {import("./types.d.ts").TauriInvoke} */
const invoke =
  tauri.core?.invoke ?? (() => Promise.reject(new Error("Tauri API を利用できません")));
const emit = tauri.event?.emit ?? (() => Promise.resolve());
const listen = tauri.event?.listen ?? (() => Promise.resolve());
const settingsWindow = tauri.window?.getCurrentWindow?.() ?? null;
const ownLabel = settingsWindow?.label ?? "settings";

// 閉じても破棄はされず（Rust 側で隠すだけ）、次に開くときは同じウィンドウを使う
function closeWindow() {
  settingsWindow?.close().catch(() => {});
}

document.getElementById("s-close").addEventListener("click", closeWindow);

// macOS だけ閉じるボタンを信号機ボタンにする（本体の main.js と同じ判定）。
// 非アクティブの間は灰色にする
const winEl = document.getElementById("win");
const IS_MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
winEl.classList.toggle("mac", IS_MAC);
function syncActive() {
  winEl.classList.toggle("inactive", !document.hasFocus());
}
window.addEventListener("focus", syncActive);
window.addEventListener("blur", syncActive);
syncActive();
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeWindow();
});
// 本体と同じく、ブラウザ既定のコンテキストメニューは出さない
window.addEventListener("contextmenu", (e) => e.preventDefault());

const body = document.getElementById("s-body");
const tabBar = document.getElementById("s-tabs");
const statusEl = document.getElementById("s-status");
const versionEl = document.getElementById("s-version");

// アプリのバージョン（リリース時は CI がタグの値を書き込んでビルドする）。
// 取得できない場合は何も出さない
invoke("app_version")
  .then((version) => (versionEl.textContent = `バージョン ${version}`))
  .catch(() => {});

let settings = { ...SETTINGS_DEFAULTS };
const controls = new Map(); // key -> 値を書き戻す関数
const statusRenderers = []; // 設定変更時に補助バッジ等を更新する関数
let statusTimer = null;

function setStatus(text, isError = false) {
  statusEl.textContent = text;
  statusEl.classList.toggle("error", !!isError);
  clearTimeout(statusTimer);
  if (!isError) statusTimer = setTimeout(() => (statusEl.textContent = ""), 1200);
}

let settingsLoaded = false;
/** @type {Record<string, any>} */
let startupDeltas = {};

// settings.json には changes の項目だけを書く（Windows ではファイルごとに別のプロセスで、
// 全体を書き戻すとほかのプロセスで変えた項目を古い値へ戻してしまう）
async function persist(changes) {
  try {
    await invoke("save_settings", { settings: changes });
    emit("settings-changed", { source: ownLabel, changes }).catch(() => {});
    setStatus("保存しました");
  } catch (e) {
    setStatus(String(e), true);
  }
}

let pendingPersist = {};
let persistTimer = null;
let pendingLiveEmit = {};
let liveEmitFrame = null;

function flushLiveEmit() {
  if (liveEmitFrame !== null) {
    cancelAnimationFrame(liveEmitFrame);
    liveEmitFrame = null;
  }
  const keys = Object.keys(pendingLiveEmit);
  if (!keys.length) return;
  const changes = pendingLiveEmit;
  pendingLiveEmit = {};
  emit("settings-changed", { source: ownLabel, changes }).catch(() => {});
}

function flushPersist() {
  flushLiveEmit();
  if (persistTimer !== null) {
    clearTimeout(persistTimer);
    persistTimer = null;
  }
  const keys = Object.keys(pendingPersist);
  if (!keys.length) return;
  const batch = pendingPersist;
  pendingPersist = {};
  persist(batch);
}

// 設定ウィンドウは「背景の不透明度」によらず常に不透明（100%）で表示する
function applySettingsTheme() {
  applyTheme({ ...settings, backgroundOpacity: 100 });
}

// 本体ウィンドウはこの通知を受けて即座に見た目・挙動を更新する
function update(key, value, live = false) {
  settings[key] = value;
  applySettingsTheme();
  if (live) {
    // ドラッグ中は描画フレーム単位にまとめて通知し、ディスク保存はデバウンスして行う
    pendingLiveEmit[key] = value;
    if (liveEmitFrame === null) {
      liveEmitFrame = requestAnimationFrame(flushLiveEmit);
    }
    pendingPersist[key] = value;
    clearTimeout(persistTimer);
    persistTimer = setTimeout(flushPersist, 200);
    return;
  }
  persist({ [key]: value });
}

window.addEventListener("blur", flushPersist);
window.addEventListener("beforeunload", flushPersist);

// type: "action" の行から呼ぶ処理。settings-defs.js は本体ウィンドウからも読む
// 純粋なデータなので、実際の処理はこちら側に置く
const ACTIONS = {
  openFfmpeg: () => invoke("open_ffmpeg_window"),
  openLogFolder: () => invoke("open_log_folder"),
  openShortcuts: () => invoke("open_shortcuts_window"),
};

function buildRow(item) {
  const row = document.createElement("div");
  row.className = "row";

  const label = document.createElement("label");
  label.className = "label";
  label.textContent = item.label;
  if (item.hint) {
    const hint = document.createElement("span");
    hint.className = "hint";
    hint.textContent = item.hint;
    label.appendChild(hint);
  }

  const control = document.createElement("div");
  control.className = "control";

  if (item.type === "toggle") {
    const wrap = document.createElement("span");
    wrap.className = "switch";
    const input = document.createElement("input");
    input.type = "checkbox";
    const track = document.createElement("span");
    track.className = "track";
    wrap.append(input, track);
    input.addEventListener("change", () => update(item.key, input.checked));
    controls.set(item.key, (v) => (input.checked = !!v));
    control.appendChild(wrap);
    label.htmlFor = input.id = `set-${item.key}`;
  } else if (item.type === "select") {
    const select = document.createElement("select");
    for (const [value, text] of item.options) {
      const opt = document.createElement("option");
      opt.value = value;
      opt.textContent = text;
      select.appendChild(opt);
    }
    select.addEventListener("change", () => update(item.key, select.value));
    controls.set(item.key, (v) => (select.value = v));
    control.appendChild(select);
    label.htmlFor = select.id = `set-${item.key}`;
  } else if (item.type === "range") {
    const input = document.createElement("input");
    input.type = "range";
    input.min = item.min;
    input.max = item.max;
    input.step = item.step;
    const value = document.createElement("span");
    value.className = "value";
    const render = (v) => (value.textContent = `${v}${item.unit ?? ""}`);
    input.addEventListener("input", () => {
      render(input.value);
      update(item.key, Number(input.value), true);
    });
    input.addEventListener("change", flushPersist);
    controls.set(item.key, (v) => {
      input.value = v;
      render(v);
    });
    control.append(input, value);
    label.htmlFor = input.id = `set-${item.key}`;
  } else if (item.type === "color") {
    const input = document.createElement("input");
    input.type = "color";
    input.addEventListener("input", () => update(item.key, input.value, true));
    input.addEventListener("change", flushPersist);
    controls.set(item.key, (v) => (input.value = v));
    control.appendChild(input);
    label.htmlFor = input.id = `set-${item.key}`;
  } else if (item.type === "action") {
    // 値を持たない行なので controls には入れない（render() の対象外）
    if (item.action === "openFfmpeg") {
      const badge = document.createElement("span");
      badge.className = "ff-badge";
      badge.hidden = true;
      statusRenderers.push(() => {
        const state = ffmpegStatusBadge(settings.ffmpegPath, settings.ffmpegCheck);
        if (!state) {
          badge.hidden = true;
          badge.textContent = "";
          badge.title = "";
          return;
        }
        badge.hidden = false;
        badge.className = `ff-badge ${state.status}`;
        badge.textContent = state.label;
        badge.title = state.title;
      });
      control.appendChild(badge);
    }
    const button = document.createElement("button");
    button.className = "ghost";
    button.textContent = item.buttonLabel ?? "実行";
    button.addEventListener("click", async () => {
      const run = ACTIONS[item.action];
      if (!run) return;
      button.disabled = true;
      try {
        await run();
      } catch (e) {
        setStatus(String(e), true);
      } finally {
        button.disabled = false;
      }
    });
    control.appendChild(button);
  }

  row.append(label, control);
  return row;
}

// 関連付けの行（画像・動画・音楽のタブに 1 つずつ）の読み直し。
// file_association_status は全種別をまとめて返すため、1 回だけ呼んで各行に配る
const assocRenderers = [];
let assocToken = 0;
let assocStatus = null;
let assocDirtyOnFocus = false;

function reloadAssociations({ preserveSelection = false } = {}) {
  const token = ++assocToken;
  return invoke("file_association_status")
    .then((status) => {
      if (token !== assocToken) return;
      assocStatus = status;
      for (const renderRow of assocRenderers) renderRow(status, { preserveSelection });
    })
    .catch((e) => {
      if (token !== assocToken) return;
      setStatus(String(e), true);
    });
}

// 拡張子の関連付け。状態は OS から読むので settings には入れない。
// item.kind の種類の拡張子だけを並べる
function buildAssociationRow(item) {
  const row = document.createElement("div");
  row.className = "row assoc";

  const label = document.createElement("div");
  label.className = "label";
  label.textContent = item.label;
  const hint = document.createElement("span");
  hint.className = "hint";
  hint.textContent = item.hint ?? "";
  label.appendChild(hint);

  const grid = document.createElement("div");
  grid.className = "assoc-grid";

  const actions = document.createElement("div");
  actions.className = "assoc-actions";
  const selectAll = document.createElement("button");
  selectAll.className = "ghost";
  selectAll.textContent = "すべて選択";
  const selectNone = document.createElement("button");
  selectNone.className = "ghost";
  selectNone.textContent = "すべて解除";
  const apply = document.createElement("button");
  apply.className = "ghost primary";
  apply.textContent = item.buttonLabel ?? "関連付ける";
  apply.disabled = true;
  actions.append(selectAll, selectNone, apply);

  // 結果の案内文は長いので、フッターではなくこの行の中に出す
  const note = document.createElement("span");
  note.className = "hint assoc-note";

  row.append(label, grid, actions, note);

  const boxes = [];
  const setAll = (checked) => {
    for (const b of boxes) b.checked = checked;
  };
  selectAll.addEventListener("click", () => setAll(true));
  selectNone.addEventListener("click", () => setAll(false));

  const renderRow = (status, { preserveSelection = false } = {}) => {
    const prevChecked = new Map(boxes.map((b) => [b.value, b.checked]));
    const items = status.items.filter((i) => i.kind === item.kind);
    grid.replaceChildren();
    boxes.length = 0;
    const anyAssociated = items.some((i) => i.associated);
    for (const { ext, associated } of items) {
      const wrap = document.createElement("label");
      wrap.className = "assoc-item";
      const box = document.createElement("input");
      box.type = "checkbox";
      box.value = ext;
      if (preserveSelection && prevChecked.has(ext)) {
        box.checked = prevChecked.get(ext);
      } else {
        // この種類をまだ何も関連付けていなければ、全部を選んだ状態から始める
        box.checked = anyAssociated ? associated : true;
      }
      const name = document.createElement("span");
      name.textContent = `.${ext}`;
      wrap.append(box, name);
      if (associated) {
        const mark = document.createElement("span");
        mark.className = "assoc-mark";
        mark.textContent = "✓";
        mark.title = "いま sView で開きます";
        wrap.appendChild(mark);
      }
      grid.appendChild(wrap);
      boxes.push(box);
    }
    apply.disabled = !status;
  };
  assocRenderers.push(renderRow);

  apply.addEventListener("click", async () => {
    if (!assocStatus) return;
    const exts = boxes.filter((b) => b.checked).map((b) => b.value);
    // Windows は渡した一覧で sView の登録を作り直す（外れた拡張子は登録から消える）ので、
    // 他の種類はいま関連付いているものをそのまま渡して残す。
    // macOS は渡した拡張子を既定にするだけなので、この種類の分だけでよい
    if (assocStatus.platform === "windows") {
      for (const i of assocStatus.items) {
        if (i.kind !== item.kind && i.associated) exts.push(i.ext);
      }
    }
    apply.disabled = true;
    note.textContent = "";
    try {
      const message = await invoke("apply_file_associations", { exts });
      note.textContent = message;
      assocDirtyOnFocus = assocStatus.platform === "windows";
      await reloadAssociations({ preserveSelection: false });
    } catch (e) {
      setStatus(String(e), true);
    } finally {
      apply.disabled = !assocStatus;
    }
  });

  return row;
}

// Windows の設定画面で選び終えて戻ってきたら、状態を読み直す（未適用チェックは保つ）
window.addEventListener("focus", () => {
  if (assocDirtyOnFocus || !assocStatus) {
    assocDirtyOnFocus = false;
    reloadAssociations({ preserveSelection: true });
  }
});

// タブを切り替える。設定ウィンドウは閉じても隠すだけなので、次に開いたときも同じタブのまま
function selectTab(id) {
  for (const el of tabBar.children) {
    const button = /** @type {HTMLElement} */ (el);
    const active = button.dataset.tab === id;
    button.classList.toggle("active", active);
    button.setAttribute("aria-selected", String(active));
  }
  for (const el of body.children) {
    const panel = /** @type {HTMLElement} */ (el);
    panel.hidden = panel.dataset.tab !== id;
  }
  body.scrollTop = 0;
}

function build() {
  const panels = new Map();
  for (const tab of SETTINGS_TABS) {
    const button = document.createElement("button");
    button.className = "s-tab";
    button.setAttribute("role", "tab");
    button.dataset.tab = tab.id;
    button.textContent = tab.label;
    button.addEventListener("click", () => selectTab(tab.id));
    tabBar.appendChild(button);

    const panel = document.createElement("div");
    panel.className = "s-panel";
    panel.setAttribute("role", "tabpanel");
    panel.dataset.tab = tab.id;
    body.appendChild(panel);
    panels.set(tab.id, panel);
  }
  for (const section of SETTINGS_SECTIONS) {
    const panel = panels.get(section.tab) ?? panels.get(SETTINGS_TABS[0].id);
    const title = document.createElement("div");
    title.className = "section-title";
    title.textContent = section.label;
    panel.appendChild(title);
    for (const item of section.items) {
      panel.appendChild(item.type === "associations" ? buildAssociationRow(item) : buildRow(item));
    }
  }
  selectTab(SETTINGS_TABS[0].id);
}

function render() {
  for (const [key, apply] of controls) apply(settings[key]);
  for (const updateStatus of statusRenderers) updateStatus();
  applySettingsTheme();
}

// 本体ウィンドウや別ウィンドウ側での設定変更を差分マージで受け取る（自分の emit は source で弾く）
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
  settings = next;
  render();
});

document.getElementById("s-reset").addEventListener("click", () => {
  // 再生中の音量は設定ウィンドウに出していないので、既定に戻さずそのまま残す
  const kept = Object.fromEntries(Object.keys(HIDDEN_DEFAULTS).map((k) => [k, settings[k]]));
  settings = { ...SETTINGS_DEFAULTS, ...kept };
  render();
  // 書くのは設定ウィンドウに出している項目だけ（音量などは、ほかのプロセスで変えた値を残す）
  const shown = Object.keys(SETTINGS_DEFAULTS).filter((k) => !(k in HIDDEN_DEFAULTS));
  persist(Object.fromEntries(shown.map((k) => [k, settings[k]])));
});

build();
reloadAssociations();
invoke("load_settings")
  .then((saved) => {
    settingsLoaded = true;
    const base = saved && typeof saved === "object" ? saved : {};
    settings = normalizeSettings({ ...base, ...startupDeltas });
    startupDeltas = {};
    render();
  })
  .catch((e) => {
    settingsLoaded = true;
    startupDeltas = {};
    render();
    setStatus(String(e), true);
  });
