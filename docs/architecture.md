# 全体構成

## 設計方針

- **軽量** — フロントエンドはフレームワーク・バンドラなしの素の HTML/CSS/JS。バックエンドは Rust。UI は OS 標準の WebView（WebView2 / WKWebView）を使うため、バイナリは数MB程度です
- 動画・音楽は特許ライセンスの掛かるコーデックを同梱せず、OS の WebView が再生できる形式を扱います（macOS の AV1 非対応機向けのみロイヤリティフリーの `rav1d` を同梱。[動画](specs/video.md)・[音楽](specs/audio.md)）
- 通信は一切しません（自動更新もありません）

## プロジェクト構成

```
sView/
├── src/                     # フロントエンド（素の HTML/CSS/JS、ビルド不要。ネイティブ ES Modules で読み込む）
│   ├── index.html           # 本体ウィンドウ（<script type="module" src="main.js">）
│   ├── main.js              # 本体ウィンドウのエントリーポイント（表示制御、ナビゲーション、再生、ウィンドウ制御、入力処理）
│   ├── viewer/              # 本体ウィンドウの責務別 ES モジュール
│   │   ├── media-session.js # OS のメディアキー・再生コントロール連携（Media Session API）
│   │   ├── media-types.js   # 対応拡張子・MIME・パス/時間/色のユーティリティ
│   │   ├── archive-cache.js # 書庫内画像の遅延ロード・LRU blob キャッシュ
│   │   ├── audio-tracks.js  # 音声トラックの一覧・選択・ラベル生成
│   │   ├── subtitles.js     # MKV / FFmpeg オンデマンド字幕の読み込み・VTTCue 表示・メニュー項目生成
│   │   ├── chapters.js      # 動画チャプターの判定・シークバー目盛り計算・メニュー項目生成
│   │   ├── video-preview.js # FFmpeg による動画シークバーのサムネイルプレビュー取得・LRU キャッシュ
│   │   ├── tooltips.js      # スライダーの塗り分け・吹き出し位置計算
│   │   ├── wheel.js         # ホイール操作の軸固定・感度しきい値・音量調整
│   │   ├── delete-confirm.js # 削除確認ダイアログ
│   │   └── context-menu.js  # 右クリックメニュー・サブメニューの表示と操作
│   ├── mkv-player.js        # macOS で MKV・AV1 を MSE で再生する（Rust が詰め直し / 変換した fragmented MP4 を流す）
│   ├── style.css            # オーバーレイ UI（自動表示・自動非表示）・再生操作カード・コンテキストメニュー
│   ├── settings.html        # 設定ウィンドウ
│   ├── settings.js          # 設定ウィンドウの UI 生成・保存
│   ├── settings.css         # 設定ウィンドウ・ショートカット一覧・ファイルの情報の見た目（本体と同じ配色）
│   ├── settings-defs.js     # 設定項目の定義（本体と設定ウィンドウで共有）
│   ├── shortcuts.html       # ショートカット一覧ウィンドウ（設定ウィンドウから開く）
│   ├── shortcuts.js         # ショートカット一覧の内容（main.js のキー操作の写し）
│   ├── info.html            # ファイルの情報ウィンドウ（右クリックメニュー / I キーで開く）
│   ├── info.js              # ファイルの情報の表示（Rust の media_info の結果を並べる）
│   ├── info-format.js       # ファイルの情報の日時の書き方・コピー用テキスト
│   ├── ffmpeg.html          # FFmpeg 連携ウィンドウ（設定ウィンドウの「機能」から開く）
│   ├── ffmpeg.js            # FFmpeg 実行ファイルの指定・保存・確認結果の表示
│   ├── ffmpeg-format.js     # FFmpeg パス正規化・エンコーダ表記・確認結果の整形
│   ├── theme.js             # 設定ウィンドウ・ショートカット一覧・ファイルの情報・FFmpeg 連携の配色を設定から作る
│   └── audio-artwork.svg    # アートワークの無い音楽ファイルに出す既定の絵
├── src-tauri/
│   ├── src/
│   │   ├── main.rs          # sview_lib::run() を呼ぶだけ
│   │   ├── lib.rs           # Tauri アプリ起動（run()）・コマンド登録・ウィンドウ生成/終了ライフサイクル
│   │   ├── media.rs         # 対応拡張子・MediaKind / WindowKindKey・自然順ソート
│   │   ├── state.rs         # ウィンドウごとの管理状態（PerWindow・AspectLock・FolderWatcher 等）
│   │   ├── archive.rs       # zip / cbz 書庫のキャッシュ・一覧・画像取り出し
│   │   ├── listing.rs       # フォルダ/書庫の一覧作成・ゴミ箱への移動（trash）
│   │   ├── audio.rs         # 音楽のタグとアートワークの読み取り（lofty）
│   │   ├── ffmpeg.rs        # FFmpeg 連携ウィンドウの表示と実行ファイルの生存・種別・バージョン・対応機能確認
│   │   ├── ffmpeg_stream.rs # 外部 FFmpeg による非対応動画・音声の fMP4 リアルタイム変換（映像 copy 優先）・HW エンコーダキャッシュ
│   │   ├── ffmpeg_media.rs  # 外部 FFmpeg による動画メタデータ（チャプター・音声・字幕一覧）・オンデマンド WebVTT 字幕・シークサムネイル取得
│   │   ├── info/            # ファイルの情報（画像の解像度・Exif / 動画のトラック / 音楽の形式とタグ）・情報ウィンドウ
│   │   ├── watcher.rs       # フォルダの変更監視（notify）
│   │   ├── window.rs        # ウィンドウの大きさ・位置の保存（window.json）・縦横比維持・ドラッグ制御
│   │   ├── settings.rs      # 設定（settings.json）の読み書き・設定/ショートカットウィンドウの表示
│   │   ├── logging.rs       # ログ初期化・パニックフック・ファイルマネージャーで表示
│   │   ├── assoc.rs         # OS への拡張子関連付けの共通インターフェースとコマンド
│   │   ├── mkv/             # MKV 字幕抽出（subtitles.rs）・macOS 向けリマックス/変換（remux.rs / fmp4.rs / mp4.rs / av1.rs / vt.rs）
│   │   ├── platform/        # OS 固有実装（windows.rs: レジストリ関連付け・WM_SIZING / macos.rs: LaunchServices・NSTrackingArea 等）
│   │   └── tests.rs         # ユニットテスト
│   ├── tauri.conf.json      # ウィンドウ設定（フレームレス等）・CSP・バンドル設定・関連付け
│   ├── tauri.macos.conf.json # macOS ビルド時に上書きする関連付け設定（HEIC / HEIF を含む）
│   ├── testdata/            # テストで読むファイル（字幕・リマックス・AV1 変換を確かめる小さな動画）
│   ├── capabilities/        # ウィンドウごとにフロントエンドへ許可する API の定義
│   ├── installer-hooks.nsh  # Windows インストーラ（NSIS）のフック。旧ユーザー単位インストールの後始末
│   ├── installer/           # インストーラの見た目（Windows のインストーラの画像、macOS の dmg の背景）
│   └── icons/               # アプリのアイコン
├── tests/                   # フロントエンドのユニットテスト（node:test、依存追加なし）
├── docs/                    # 仕様（specs/）・全体構成・開発手順
├── scripts/                 # ビルドスクリプト、リリース時にタグのバージョンを反映する set-version.mjs、
│                            # THIRD-PARTY-NOTICES を作り直す gen-third-party-notices.mjs
├── .github/
│   ├── workflows/ci.yml     # PR / main への push で Biome・フロントエンドテスト・cargo fmt / clippy / test
│   ├── workflows/build.yml  # タグ・手動実行で配布ビルド（タグはリリースも）
│   ├── release-notes/       # タグ名と同じ .md を置くとリリースノートに使われる
│   └── ISSUE_TEMPLATE/      # 不具合報告のテンプレート
├── biome.json               # JS / CSS / JSON の Lint・フォーマット設定（Biome）
├── CHANGELOG.md             # 変更履歴
├── AGENTS.md                # AI エージェント向けの指示
├── .agents/rules/           # AI エージェント向けの実装メモ（話題別。該当ファイルを触るときだけ読み込まれる）
├── LICENSE                  # Commons Clause + MIT
└── THIRD-PARTY-NOTICES      # 配布バイナリに含まれる第三者ソフトウェアのライセンス表示
```

バックエンド（`src-tauri/src/`）が受け持つのは次の処理です。

- ファイル一覧の作成（`listing.rs` / `media.rs`）と、圧縮フォルダからの画像の取り出し（`archive.rs`）
- フォルダの変更の監視（`watcher.rs` / `notify`）、ゴミ箱への移動（`listing.rs` / `trash`）
- 音楽のタグとアートワークの読み取り（`audio.rs` / `lofty`）
- ファイルの情報の読み取り（`info/`）。画像の解像度は `imagesize`、Exif は `kamadak-exif`、動画は MP4 の moov（`mkv/mp4.rs` のボックス読み取りを共用）と Matroska のヘッダ（`matroska-demuxer`）、音楽は `lofty`
- MKV のテキスト字幕（SRT / ASS）の取り出し（`mkv/subtitles.rs`）と、macOS での MKV / AV1 再生のための fragmented MP4 リマックスおよび `rav1d` + VideoToolbox リアルタイム変換（`mkv/remux.rs` / `mkv/fmp4.rs` / `mkv/mp4.rs` / `mkv/av1.rs` / `mkv/vt.rs`）
- 外部 FFmpeg 実行ファイルの検証（`ffmpeg.rs`）。生存・種別・バージョンおよび利用可能な主要エンコーダ・マルチプレクサの確認
- 設定（`settings.rs` / `settings.json`）とウィンドウの大きさ・位置（`window.rs` / `window.json`）の保存・縦横比維持
- 起動時に渡されたファイルの受け取り（`lib.rs`）、OS への関連付け（`assoc.rs` / `platform/`）、ログ（`logging.rs`）

## ウィンドウ

| ウィンドウ | ページ | 内容 |
| --- | --- | --- |
| `main` | `index.html` | 本体。macOS で Finder / Dock から追加で開いたファイルは `viewer-N` という同じ作りのウィンドウで開く |
| `settings` | `settings.html` | 設定ウィンドウ。閉じても隠すだけ |
| `shortcuts` | `shortcuts.html` | ショートカット一覧。閉じても隠すだけ |
| `info` | `info.html` | ファイルの情報。閉じても隠すだけ。出すファイルは Rust 側（`InfoTargetState`）が覚えていて、`info-target` イベントで届く |
| `ffmpeg` | `ffmpeg.html` | FFmpeg 連携ウィンドウ。閉じても隠すだけ |

どれも `tauri.conf.json` に定義し、起動時に Rust 側（`create_configured_windows`）で作ります。許可する API はウィンドウごとに `capabilities/` の別ファイル（`default.json` / `settings.json` / `shortcuts.json` / `info.json` / `ffmpeg.json`）で決めています。

## プラットフォーム別の注意点

### Windows — カラープロファイル

Windows は色管理をアプリケーションレベルで行うため、ビュアー側で ICC プロファイルを扱う必要があります。sView は画像を**再エンコードせず元ファイルのまま** WebView2（Chromium）に渡して表示します。Chromium は埋め込み ICC プロファイルを解釈し、モニタのカラープロファイルへ変換して描画するため、広色域モニタでも色が過飽和にならず正しく表示されます（プロファイルなしの画像は sRGB として扱われます）。

### macOS — マウスボタン

macOS はマウスの「進む/戻る」ボタンの扱いが Windows と異なり、OS 標準の機能ではありません。sView はサイドボタンを DOM の `button 3 / 4` イベントとして直接ハンドリングするため、多くのマウス（Logicool 等）でそのまま動作します。ベンダー製ユーティリティ（Logi Options+ など）がボタンを別機能に割り当てている場合は、そちらの設定が優先される点に注意してください。その場合は、画像ではキーボードの `←` `→`、動画・音楽では再生操作カードの ⏮ ⏭ ボタンで前後のファイルへ移れます。

また、フレームレス・透過ウィンドウの実現に `macOSPrivateApi` を使用しています。Mac App Store 配布を行う場合はこの設定を外す必要があります。
