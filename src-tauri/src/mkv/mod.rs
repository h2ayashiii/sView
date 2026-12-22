pub(crate) mod av1;
pub(crate) mod fmp4;
pub(crate) mod mp4;
pub(crate) mod remux;
pub(crate) mod subtitles;
#[cfg(target_os = "macos")]
pub(crate) mod vt;
pub(crate) mod webm;

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering as AtomicOrdering;

use tauri::ipc::Response;
use tauri::{Manager, State};

use crate::ffmpeg_stream::{FfmpegEncoderCache, FfmpegStream, StreamControl};
use crate::state::PerWindow;
#[cfg(test)]
pub(crate) use av1::*;
#[cfg(test)]
pub(crate) use fmp4::*;
#[cfg(test)]
pub(crate) use mp4::*;
#[cfg(test)]
pub(crate) use remux::*;
pub(crate) use remux::{MkvOpened, MkvStream};
#[cfg(test)]
pub(crate) use subtitles::*;
#[cfg(test)]
pub(crate) use webm::*;

// ---- 動画ストリーム（MKV リマックス・macOS AV1 変換・FFmpeg 変換）のコマンド ----

pub(crate) enum VideoStream {
    Remux(Box<MkvStream>),
    Ffmpeg(Box<FfmpegStream>),
}

impl VideoStream {
    fn init_segment(&self) -> Vec<u8> {
        match self {
            Self::Remux(s) => s.init_segment(),
            Self::Ffmpeg(s) => s.init_segment(),
        }
    }

    fn seek(&mut self, time: f64) -> std::io::Result<f64> {
        match self {
            Self::Remux(s) => s.seek(time),
            Self::Ffmpeg(s) => s.seek(time),
        }
    }

    fn read_fragment(&mut self) -> std::io::Result<Vec<u8>> {
        match self {
            Self::Remux(s) => s.read_fragment(),
            Self::Ffmpeg(s) => s.read_fragment(),
        }
    }
}

type MkvStreamEntry = (u64, StreamControl, std::sync::Arc<Mutex<VideoStream>>);

/// ウィンドウごとに開いている動画ストリーム（1 ウィンドウ 1 本。開き直したら前のものは閉じる）
pub(crate) struct MkvStreams {
    pub(crate) entries: PerWindow<Option<MkvStreamEntry>>,
    open_gens: PerWindow<u64>,
}

static NEXT_MKV_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl MkvStreams {
    pub(crate) fn new() -> Self {
        Self {
            entries: PerWindow::new(),
            open_gens: PerWindow::new(),
        }
    }

    pub(crate) fn get(
        &self,
        label: &str,
        id: u64,
    ) -> Result<std::sync::Arc<Mutex<VideoStream>>, String> {
        self.entries
            .with(label, |s| {
                s.as_ref()
                    .filter(|(i, _, _)| *i == id)
                    .map(|(_, _, stream)| stream.clone())
            })
            .flatten()
            .ok_or_else(|| "動画はもう閉じています".to_string())
    }

    /// 新しいオープン処理の世代番号を発行する（前のオープン処理は完了時に破棄される）
    fn begin_open(&self, label: &str) -> u64 {
        let open_id = NEXT_MKV_ID.fetch_add(1, AtomicOrdering::Relaxed);
        self.open_gens.with(label, |g| *g = open_id);
        open_id
    }

    /// 世代が一致しウィンドウがまだ開いている場合のみ登録する。
    /// 競合して古くなった場合やウィンドウが閉じられていた場合は即座に中断して false を返す
    fn commit_open(&self, label: &str, open_id: u64, entry: MkvStreamEntry) -> bool {
        let is_current = self
            .open_gens
            .0
            .lock()
            .ok()
            .and_then(|map| map.get(label).copied())
            == Some(open_id);
        if !is_current {
            entry.1.cancel();
            return false;
        }
        let old = self
            .entries
            .with(label, |s| {
                s.replace(entry).map(|(_, old_control, _)| old_control)
            })
            .flatten();
        if let Some(old_control) = old {
            old_control.cancel();
        }
        true
    }

    pub(crate) fn remove_window(&self, label: &str) {
        self.open_gens.remove(label);
        let old = self
            .entries
            .with(label, |s| s.take().map(|(_, control, _)| control))
            .flatten();
        self.entries.remove(label);
        if let Some(control) = old {
            control.cancel();
        }
    }
}

/// この動画を Rust 側のストリーム経路（MKV リマックス / AV1 変換）で再生する必要があるかを返す。
/// - Windows 等では常に false（OS の WebView がそのまま再生する）
/// - macOS の M3 以降（AV1 ハードウェアデコード対応）では MKV 以外 false（ファイル I/O なし）
/// - macOS の M1 / M2 世代など非対応機ではコンテナヘッダだけを高速に覗き、AV1 なら true を返す
#[tauri::command(async)]
pub(crate) fn video_needs_stream(path: String) -> bool {
    #[cfg(target_os = "macos")]
    {
        let p = Path::new(&path);
        if crate::media::has_ext(p, &["mkv"]) {
            return true;
        }
        if av1::hw_av1_decode_supported() {
            return false;
        }
        remux::is_av1_video(p)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

/// 動画を開いて fMP4 ストリーム（リマックスまたは AV1 変換）を始める。
/// `audio` は鳴らす音声の番号（None なら既定の音声、負なら音声なし）。
/// `transcode` は AV1 の強制ソフトウェア変換指定（None なら環境に応じて自動判定）
#[tauri::command(async)]
pub(crate) fn mkv_open(
    window: tauri::Window,
    streams: State<MkvStreams>,
    path: String,
    audio: Option<i64>,
    transcode: Option<bool>,
) -> Result<MkvOpened, String> {
    let label = window.label();
    let open_id = streams.begin_open(label);
    let (stream, mut opened) = MkvStream::open_with_options(Path::new(&path), audio, transcode)?;
    opened.id = open_id;
    let control = StreamControl::from_abort(stream.abort_flag());
    let entry = (
        opened.id,
        control,
        std::sync::Arc::new(Mutex::new(VideoStream::Remux(Box::new(stream)))),
    );
    if !streams.commit_open(label, open_id, entry) {
        return Err("動画の切り替えにより読み込みを中断しました".to_string());
    }
    Ok(opened)
}

/// ユーザーが設定した外部 FFmpeg で動画を開き、fMP4 ストリーム変換を始める。
/// 通常の WebView や既存のリマックス経路で再生できない動画コーデックからのフォールバック専用
#[tauri::command(async)]
pub(crate) fn ffmpeg_open(
    app: tauri::AppHandle,
    window: tauri::Window,
    path: String,
    audio: Option<i64>,
    video_copy: Option<bool>,
) -> Result<MkvOpened, String> {
    let ffmpeg_path = crate::ffmpeg::configured_ffmpeg_path(&app)
        .ok_or_else(|| "FFmpeg のパスが設定されていません".to_string())?;
    let streams = app.state::<MkvStreams>();
    let cache = app.state::<FfmpegEncoderCache>();
    let label = window.label();
    let open_id = streams.begin_open(label);
    let (stream, mut opened) = FfmpegStream::open(
        &ffmpeg_path,
        &cache,
        Path::new(&path),
        audio,
        video_copy.unwrap_or(false),
    )?;
    opened.id = open_id;
    let control = stream.control();
    let entry = (
        opened.id,
        control,
        std::sync::Arc::new(Mutex::new(VideoStream::Ffmpeg(Box::new(stream)))),
    );
    if !streams.commit_open(label, open_id, entry) {
        return Err("動画の切り替えにより読み込みを中断しました".to_string());
    }
    Ok(opened)
}

/// 初期化セグメント（ftyp + moov）
#[tauri::command(async)]
pub(crate) fn mkv_init(
    window: tauri::Window,
    streams: State<MkvStreams>,
    id: u64,
) -> Result<Response, String> {
    let stream = streams.get(window.label(), id)?;
    let stream = stream.lock().map_err(|_| "動画を読めません".to_string())?;
    Ok(Response::new(stream.init_segment()))
}

/// `time` 秒の直前のキーフレームから読むようにする。戻り値はそのキーフレームの時刻（秒）。
/// フロントエンド（mkv-player.js）は mkv_read / mkv_seek を同時に 1 つしか出さない
#[tauri::command(async)]
pub(crate) fn mkv_seek(
    window: tauri::Window,
    streams: State<MkvStreams>,
    id: u64,
    time: f64,
) -> Result<f64, String> {
    let stream = streams.get(window.label(), id)?;
    let mut stream = stream.lock().map_err(|_| "動画を読めません".to_string())?;
    stream
        .seek(time)
        .map_err(|e| format!("動画を読めません: {e}"))
}

/// 次の断片（moof + mdat）。終わりまで読んだら空
#[tauri::command(async)]
pub(crate) fn mkv_read(
    window: tauri::Window,
    streams: State<MkvStreams>,
    id: u64,
) -> Result<Response, String> {
    let stream = streams.get(window.label(), id)?;
    let mut stream = stream.lock().map_err(|_| "動画を読めません".to_string())?;
    stream
        .read_fragment()
        .map(Response::new)
        .map_err(|e| format!("動画を読めません: {e}"))
}

/// シーク連打時に実行中の mkv_read（AV1 変換ループ / FFmpeg 読み取り）をロック待ちなしで中断させる
#[tauri::command]
pub(crate) fn mkv_cancel_read(window: tauri::Window, streams: State<MkvStreams>, id: u64) {
    let control = streams
        .entries
        .with(window.label(), |s| {
            s.as_ref()
                .filter(|(cur_id, _, _)| *cur_id == id)
                .map(|(_, control, _)| control.clone())
        })
        .flatten();
    if let Some(control) = control {
        control.cancel();
    }
}

/// 動画ストリームを閉じる（実行中の変換があれば中断してファイル・子プロセスを手放す）
#[tauri::command]
pub(crate) fn mkv_close(window: tauri::Window, streams: State<MkvStreams>, id: u64) {
    let control = streams
        .entries
        .with(window.label(), |s| {
            s.take_if(|(i, _, _)| *i == id)
                .map(|(_, control, _)| control)
        })
        .flatten();
    if let Some(control) = control {
        control.cancel();
    }
}
