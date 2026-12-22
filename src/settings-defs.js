// 設定項目の定義。設定ウィンドウ（UI生成）と本体（既定値の解決）で共有する。
// ここに 1 項目足すだけで設定ウィンドウに項目が増える。

// 設定ウィンドウのタブ。各分類は tab でどれか 1 つに入る
export const SETTINGS_TABS = [
  { id: "general", label: "全般" },
  { id: "image", label: "画像" },
  { id: "video", label: "動画" },
  { id: "audio", label: "音楽" },
];

const MEDIA_KIND_LABELS = { image: "画像", video: "動画", audio: "音楽" };

const WINDOW_SIZE_OPTIONS = [
  ["free", "自由に変更"],
  ["image", "メディアに合わせる"],
];

function associationSection(kind) {
  const name = MEDIA_KIND_LABELS[kind];
  return {
    id: `${kind}-association`,
    tab: kind,
    label: "関連付け",
    items: [
      {
        // 値は settings.json ではなく OS 側にあるので default を持たない
        key: `${kind}FileAssociations`,
        label: `sView で開く${name}の種類`,
        hint:
          "チェックした拡張子を、ダブルクリックしたときに sView で開くようにします。" +
          "Windows では sView を登録したあと「既定のアプリ」の設定画面が開くので、そこで確定してください" +
          "（Windows はアプリが既定を直接変えることを認めていません）。" +
          "macOS ではその場で切り替わります。解除するときは Finder の「情報を見る」で別のアプリを選んでください",
        type: "associations",
        kind,
        buttonLabel: "関連付ける",
      },
    ],
  };
}

export const SETTINGS_SECTIONS = [
  {
    id: "appearance",
    tab: "general",
    label: "外観",
    items: [
      {
        key: "backgroundColor",
        label: "背景色",
        hint: "画像の周りの余白の色です",
        type: "color",
        default: "#0e0e10",
      },
      {
        key: "backgroundOpacity",
        label: "背景の不透明度",
        hint: "小さくすると余白が透けて、背後のデスクトップが見えます",
        type: "range",
        min: 20,
        max: 100,
        step: 1,
        unit: "%",
        default: 97,
      },
      {
        key: "showFilename",
        label: "ファイル名を表示する",
        hint: "マウスを動かしたときに左下へ出るファイル名と、右下の枚数表示です",
        type: "toggle",
        default: true,
      },
    ],
  },
  {
    id: "window",
    tab: "general",
    label: "ウィンドウ",
    items: [
      {
        key: "windowSizeMode",
        label: "ウィンドウのサイズ",
        hint:
          "「自由に変更」は縦横どちらにも自由に広げられ、ファイルを切り替えても大きさは変わりません。" +
          "「メディアに合わせる」は余白が出ないよう、表示中の画像・動画の縦横比" +
          "（音楽はアートワークと曲名の帯の形）にウィンドウの形を合わせます" +
          "（端や角をドラッグしても縦横比のまま変わります。形を合わせるたびに、" +
          "画面に収まるよう 95% までに抑えます）。" +
          "ウィンドウの大きさと位置は、「自由に変更」では種類によらず 1 つ、" +
          "「メディアに合わせる」では画像・動画・音楽・本モード（2 ページ表示）で別々に覚え、" +
          "最後に使ったときの大きさと位置で開きます。",
        type: "select",
        options: WINDOW_SIZE_OPTIONS,
        default: "free",
      },
      {
        key: "alwaysOnTop",
        label: "常に最前面に表示する",
        hint: "他のアプリの後ろに隠れなくなります",
        type: "toggle",
        default: false,
      },
    ],
  },
  {
    id: "view",
    tab: "image",
    label: "表示",
    items: [
      {
        key: "startupZoom",
        label: "画像を開いたときの表示倍率",
        hint:
          "画像を開いた直後の見え方です。「ウィンドウに合わせる」では、" +
          "画像がウィンドウより小さい場合もウィンドウいっぱいまで拡大します",
        type: "select",
        options: [
          ["fit", "ウィンドウに合わせる"],
          ["actual", "等倍 (100%)"],
        ],
        default: "fit",
      },
      {
        key: "imageRendering",
        label: "拡大したときの補間",
        hint: "ドット絵などは「ドットを保つ」が見やすくなります",
        type: "select",
        options: [
          ["auto", "なめらか"],
          ["pixelated", "ドットを保つ"],
        ],
        default: "auto",
      },
      {
        key: "preload",
        label: "前後の画像を先読みする",
        hint: "めくりが速くなりますが、メモリを少し多く使います",
        type: "toggle",
        default: true,
      },
    ],
  },
  associationSection("image"),
  {
    id: "video",
    tab: "video",
    label: "動画の再生",
    items: [
      {
        key: "videoAutoplay",
        label: "動画を開いたらすぐ再生する",
        hint:
          "オフのときは最初のコマで止まった状態で開きます。Space キーで再生 / 一時停止します。" +
          "再生できる形式は OS の再生機能によります（mp4 / m4v / webm / mov / mkv）",
        type: "toggle",
        default: true,
      },
      {
        key: "videoEnd",
        label: "動画が終わったら",
        hint:
          "「次の動画へ進む」は同じフォルダの次の動画ファイルを続けて再生します。" +
          "最後の動画のあとは止まります",
        type: "select",
        options: [
          ["next", "次の動画へ進む"],
          ["repeat", "同じ動画を繰り返す"],
          ["stop", "止める"],
        ],
        default: "next",
      },
      {
        key: "videoSeekPreview",
        label: "シークバーにサムネイルを表示する",
        hint:
          "FFmpeg 連携が有効なとき、動画のシークバーにカーソルを合わせるとその位置のプレビューを出します。" +
          "オフにすると時刻（とチャプター名）だけを表示します",
        type: "toggle",
        default: true,
      },
    ],
  },
  associationSection("video"),
  {
    id: "audio",
    tab: "audio",
    label: "音楽の再生",
    items: [
      {
        key: "audioAutoplay",
        label: "音楽を開いたらすぐ再生する",
        hint:
          "オフのときは止まった状態で開きます。" +
          "再生できる形式は OS の再生機能によります（mp3 / m4a / aac / flac / wav / ogg / opus）",
        type: "toggle",
        default: true,
      },
      {
        key: "audioEnd",
        label: "曲が終わったら",
        hint:
          "「次の曲へ進む」は同じフォルダの次の音楽ファイルを続けて再生します。" +
          "最後の曲のあとは止まります",
        type: "select",
        options: [
          ["next", "次の曲へ進む"],
          ["repeat", "同じ曲を繰り返す"],
          ["stop", "止める"],
        ],
        default: "next",
      },
    ],
  },
  associationSection("audio"),
  {
    id: "input",
    tab: "general",
    label: "操作",
    items: [
      {
        key: "wheelSensitivity",
        label: "ホイールの感度",
        hint:
          "大きいほどホイール 1 回の変化が大きくなります" +
          "（画像では前後の画像への移動と、右ボタンを押したまま / Ctrl を押しながらの拡大縮小。" +
          "動画・音楽では早送り / 巻き戻しと、右ボタンを押したまま / Ctrl を押しながらの音量）",
        type: "range",
        min: 1,
        max: 10,
        step: 1,
        default: 5,
      },
      {
        key: "confirmDelete",
        label: "削除の前に確認する",
        hint:
          "Del キーや右クリックメニューから削除するとき、確認のウィンドウを出します。" +
          "その中の「今後確認しない」をチェックすると、ここもオフになります",
        type: "toggle",
        default: true,
      },
      {
        key: "watchFolder",
        label: "フォルダの変更を自動で取り込む",
        hint:
          "表示中のフォルダに画像・動画・音楽が増減したとき、開き直さずに一覧へ反映します。" +
          "OS の通知を使うので、変化が無い間は待っているだけで負荷はかかりません。" +
          "圧縮フォルダ (zip / cbz) を開いているときは動きません",
        type: "toggle",
        default: true,
      },
    ],
  },
  {
    id: "features",
    tab: "general",
    label: "機能",
    items: [
      {
        key: "openFfmpeg",
        label: "FFmpeg 連携",
        hint: "手元の FFmpeg を指定してバージョンや対応機能を確認します（同梱していません）",
        type: "action",
        action: "openFfmpeg",
        buttonLabel: "設定",
      },
    ],
  },
  {
    id: "other",
    tab: "general",
    label: "その他",
    items: [
      {
        key: "openShortcuts",
        label: "ショートカット一覧",
        hint: "キーボードとマウスの操作を Windows / macOS 別に一覧で表示します",
        type: "action",
        action: "openShortcuts",
        buttonLabel: "表示",
      },
      {
        key: "openLogFolder",
        label: "ログフォルダを開く",
        hint: "動作の記録と、異常終了したときの内容が入っています。不具合の報告に添えてください",
        type: "action",
        action: "openLogFolder",
        buttonLabel: "開く",
      },
    ],
  },
];

// 設定ウィンドウには出さず、本体や別ウィンドウだけが読み書きする値。
// videoVolume / audioVolume: 再生中の音量（0〜100%）。動画と音楽で別々に持ち、
// 再生操作のつまみ・↑ ↓ キー・右ボタンを押したまま / Ctrl + ホイールで変える。
// videoMuted / audioMuted: 消音状態。動画と音楽で別々に持ち、M キーや消音ボタンで変える。
// bookBinding: 本モードの綴じ方（"left": 左開き / "right": 右開き）。右クリックメニューで変える。
// ffmpegPath: ユーザーが指定した FFmpeg 実行ファイルのパス（未指定なら空文字）。FFmpeg 連携ウィンドウで変える
// ffmpegCheck: 直近の FFmpeg 確認結果（未確認・連携解除時は null）。再起動後も状態を引き継ぐ
export const HIDDEN_DEFAULTS = {
  videoVolume: 100,
  audioVolume: 100,
  videoMuted: false,
  audioMuted: false,
  bookBinding: "left",
  ffmpegPath: "",
  ffmpegCheck: null,
};

// type: "action" の行はボタンだけで、保存する値を持たない（default がない）。
// フィルタを外すと undefined が settings.json に書き込まれてしまう
/** @type {import("./types.d.ts").Settings} */
export const SETTINGS_DEFAULTS = /** @type {import("./types.d.ts").Settings} */ ({
  ...Object.fromEntries(
    SETTINGS_SECTIONS.flatMap((s) =>
      s.items.filter((i) => "default" in i).map((i) => [i.key, i.default])
    )
  ),
  ...HIDDEN_DEFAULTS,
});

// 廃止した項目。古い settings.json に残っていても読み捨てる
// windowPerKind: ウィンドウの大きさと位置を種類ごとに覚えるかの切り替えだった（今は常に種類ごと）
const OBSOLETE_KEYS = [
  "showNavButtons",
  "roundedCorners",
  "videoLoop",
  "wrapAround",
  "sideButtons",
  "windowPerKind",
];

// 選択肢の名前を変えたときの読み替え表（古い settings.json をそのまま読めるようにする）。
// windowSizeMode: 0.1 系までは "fixed" / "flexible" だった
const LEGACY_VALUES = {
  windowSizeMode: { fixed: "free", flexible: "image" },
};

const RANGE_BOUNDS = Object.fromEntries(
  SETTINGS_SECTIONS.flatMap((s) =>
    s.items
      .filter((i) => i.type === "range" && typeof i.min === "number" && typeof i.max === "number")
      .map((i) => [i.key, [i.min, i.max]])
  )
);
RANGE_BOUNDS.videoVolume = [0, 100];
RANGE_BOUNDS.audioVolume = [0, 100];

// 保存値に既定値を補い、欠けたキーのない設定オブジェクトを作る
/**
 * @param {unknown} raw
 * @returns {import("./types.d.ts").Settings}
 */
export function normalizeSettings(raw) {
  const saved = /** @type {Record<string, any>} */ (raw && typeof raw === "object" ? raw : {});
  const settings = { ...SETTINGS_DEFAULTS, ...saved };
  for (const key of OBSOLETE_KEYS) delete settings[key];
  // 動画の終わりはオン / オフ（videoLoop）だった。まだ選んでいなければ引き継ぐ
  if (!("videoEnd" in saved) && "videoLoop" in saved) {
    settings.videoEnd = saved.videoLoop ? "repeat" : "stop";
  }
  // 音量は動画と音楽で共通（videoVolume）だった。音楽の音量がまだ無ければ引き継ぐ
  if (!("audioVolume" in saved) && "videoVolume" in saved) settings.audioVolume = saved.videoVolume;
  // 消音も以前の版では動画と音楽で共通（videoMuted）だった。音楽の消音がまだ無ければ引き継ぐ
  if (!("audioMuted" in saved) && "videoMuted" in saved) settings.audioMuted = saved.videoMuted;
  for (const [key, table] of Object.entries(LEGACY_VALUES)) {
    const value = settings[key];
    // 継承したプロパティ（"constructor" など）を拾わないよう自前の値だけ見る
    if (Object.prototype.hasOwnProperty.call(table, value)) settings[key] = table[value];
  }
  for (const [key, [min, max]] of Object.entries(RANGE_BOUNDS)) {
    const num = Number(settings[key]);
    settings[key] = Number.isFinite(num)
      ? Math.min(max, Math.max(min, num))
      : SETTINGS_DEFAULTS[key];
  }
  return settings;
}

/**
 * settings-changed イベントのペイロードを現在の設定にマージする。
 * 新形式 `{ source, changes }` と旧形式（設定オブジェクト全体）の両方を受け入れる。
 * 送信元が自分自身のウィンドウであれば null を返す。
 *
 * @param {import("./types.d.ts").Settings} current
 * @param {unknown} payload
 * @param {string | null} [ownLabel]
 * @returns {import("./types.d.ts").Settings | null}
 */
export function mergeSettingsEvent(current, payload, ownLabel = null) {
  if (!payload || typeof payload !== "object") return null;
  const obj = /** @type {Record<string, any>} */ (payload);
  if ("changes" in obj && obj.changes && typeof obj.changes === "object") {
    if (ownLabel && obj.source === ownLabel) return null;
    return normalizeSettings({ ...current, ...obj.changes });
  }
  return normalizeSettings({ ...current, ...obj });
}
