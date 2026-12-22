use std::fs;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use crate::ffmpeg::{
    RunError, parse_encoders, parse_mp4_muxer, run_command_with_timeout, validate_ffmpeg_path,
};
use crate::mkv::remux::{MkvOpened, RemuxAudioTrack};

/// FFmpeg の事前プローブ・能力確認のタイムアウト
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// FFmpeg の起動（moov および先頭断片の受信）タイムアウト
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

/// MP4 トップレベルボックス 1 個あたりの読み取り上限（64 MiB）。
/// 壊れたデータで際限なくメモリを確保しないためのガード
const MAX_MP4_BOX_BYTES: usize = 64 * 1024 * 1024;

/// 子プロセスの stderr から保持する末尾バイト数の上限（エラー表示用）
const STDERR_TAIL_BYTES: usize = 4096;

/// OS ごとの映像 H.264 エンコーダ優先順位（ハードウェア支援優先 → ソフトウェアへフォールバック）
#[cfg(target_os = "macos")]
const VIDEO_ENCODER_PRIORITY: &[&str] = &["h264_videotoolbox", "libx264", "libopenh264"];

#[cfg(target_os = "windows")]
const VIDEO_ENCODER_PRIORITY: &[&str] = &[
    "h264_nvenc",
    "h264_qsv",
    "h264_amf",
    "h264_mf",
    "libx264",
    "libopenh264",
];

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const VIDEO_ENCODER_PRIORITY: &[&str] = &["libx264", "libopenh264"];

/// 音声 AAC エンコーダの優先順位（MP4 / MSE で Windows・macOS 共通で再生できる形式）
const AUDIO_ENCODER_PRIORITY: &[&str] = &["aac", "aac_at", "libfdk_aac"];

/// FFmpeg 実行ファイルごとのエンコーダ能力キャッシュ。
/// 動画を開くたびに `-encoders` / `-muxers` や HW エンコーダの試行を繰り返さないようにする
#[derive(Clone, Debug)]
pub(crate) struct CachedEncoderProfile {
    pub(crate) path: PathBuf,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) file_len: u64,
    pub(crate) has_mp4_muxer: bool,
    pub(crate) video_candidates: Vec<String>,
    pub(crate) working_video_encoder: Option<String>,
    pub(crate) audio_encoder: Option<String>,
}

/// アプリ全体で共有する FFmpeg エンコーダ能力キャッシュ
pub(crate) struct FfmpegEncoderCache(pub(crate) Mutex<Option<CachedEncoderProfile>>);

impl FfmpegEncoderCache {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// キャッシュが有効なら返し、無効・未取得なら `-muxers` / `-encoders` から構築して保存する
    pub(crate) fn get_or_probe(&self, ffmpeg_path: &Path) -> Result<CachedEncoderProfile, String> {
        let meta =
            fs::metadata(ffmpeg_path).map_err(|e| format!("FFmpeg を確認できませんでした: {e}"))?;
        let modified = meta.modified().ok();
        let file_len = meta.len();

        if let Ok(guard) = self.0.lock()
            && let Some(cached) = guard.as_ref()
            && cached.path == ffmpeg_path
            && cached.modified == modified
            && cached.file_len == file_len
        {
            return Ok(cached.clone());
        }

        let muxers_out =
            run_command_with_timeout(ffmpeg_path, &["-hide_banner", "-muxers"], PROBE_TIMEOUT)
                .map_err(format_run_error)?;
        let has_mp4_muxer = muxers_out.success && parse_mp4_muxer(&muxers_out.stdout);

        let encoders_out =
            run_command_with_timeout(ffmpeg_path, &["-hide_banner", "-encoders"], PROBE_TIMEOUT)
                .map_err(format_run_error)?;
        if !encoders_out.success {
            return Err("FFmpeg のエンコーダ一覧を取得できませんでした".to_string());
        }
        let (hw, sw, audio) = parse_encoders(&encoders_out.stdout);
        let available_video: Vec<String> = hw.into_iter().chain(sw).collect();

        let video_candidates: Vec<String> = VIDEO_ENCODER_PRIORITY
            .iter()
            .filter(|name| available_video.iter().any(|a| a == **name))
            .map(|s| (*s).to_string())
            .collect();
        let audio_encoder = AUDIO_ENCODER_PRIORITY
            .iter()
            .find(|name| audio.iter().any(|a| a == **name))
            .map(|s| (*s).to_string());

        let profile = CachedEncoderProfile {
            path: ffmpeg_path.to_path_buf(),
            modified,
            file_len,
            has_mp4_muxer,
            video_candidates,
            working_video_encoder: None,
            audio_encoder,
        };
        if let Ok(mut guard) = self.0.lock() {
            *guard = Some(profile.clone());
        }
        Ok(profile)
    }

    /// 実際にフレーム出力に成功した映像エンコーダを記憶し、次回以降 1 発で起動できるようにする。
    /// 優先順位の高いエンコーダ（HW 等）が既に動いている場合は、1 度のフォールバックで格下げしない
    pub(crate) fn remember_working_video_encoder(&self, ffmpeg_path: &Path, encoder: &str) {
        let rank = |name: &str| {
            VIDEO_ENCODER_PRIORITY
                .iter()
                .position(|&p| p == name)
                .unwrap_or(usize::MAX)
        };
        if let Ok(mut guard) = self.0.lock()
            && let Some(cached) = guard.as_mut()
            && cached.path == ffmpeg_path
        {
            let should_replace = cached
                .working_video_encoder
                .as_deref()
                .is_none_or(|cur| rank(encoder) < rank(cur));
            if should_replace {
                cached.working_video_encoder = Some(encoder.to_string());
            }
        }
    }
}

fn format_run_error(err: RunError) -> String {
    match err {
        RunError::Timeout => "FFmpeg が一定時間内に応答しませんでした".to_string(),
        RunError::Spawn(msg) => msg,
    }
}

/// 実行中のストリームをロック待ちなしで中断・終了させる制御ハンドル
#[derive(Clone)]
pub(crate) struct StreamControl {
    pub(crate) abort: Arc<AtomicBool>,
    pub(crate) child: Arc<Mutex<Option<Child>>>,
}

impl StreamControl {
    pub(crate) fn from_abort(abort: Arc<AtomicBool>) -> Self {
        Self {
            abort,
            child: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn new() -> Self {
        Self {
            abort: Arc::new(AtomicBool::new(false)),
            child: Arc::new(Mutex::new(None)),
        }
    }

    /// 中断フラグを立て、FFmpeg 子プロセスが動いていれば即座に終了させてパイプ読み取りを解放する
    pub(crate) fn cancel(&self) {
        self.abort.store(true, Ordering::Release);
        if let Ok(mut guard) = self.child.lock()
            && let Some(child) = guard.take()
        {
            reap_child(child);
        }
    }
}

/// 子プロセスを即座に終了させ、wait() の完了待ちは別スレッドで非同期に回収する
fn reap_child(mut child: Child) {
    let _ = child.kill();
    thread::spawn(move || {
        let _ = child.wait();
    });
}

/// `ffmpeg -hide_banner -nostdin -i <path>` から抽出した動画メタ情報
#[derive(Clone, Debug, Default)]
pub(crate) struct ProbedMedia {
    pub(crate) duration: Option<f64>,
    pub(crate) has_video: bool,
    pub(crate) video_fps: Option<f64>,
    pub(crate) video_odd_size: bool,
    pub(crate) audio_tracks: Vec<RemuxAudioTrack>,
}

/// `Duration: HH:MM:SS.xx` のような時刻文字列を秒数へ変換する
pub(crate) fn parse_ffmpeg_duration(text: &str) -> Option<f64> {
    let token = text
        .split(',')
        .next()?
        .trim()
        .trim_start_matches("Duration:")
        .trim();
    if token.eq_ignore_ascii_case("N/A") {
        return None;
    }
    let mut parts = token.split(':');
    let hours: f64 = parts.next()?.trim().parse().ok()?;
    let mins: f64 = parts.next()?.trim().parse().ok()?;
    let secs: f64 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_some() || !hours.is_finite() || !mins.is_finite() || !secs.is_finite() {
        return None;
    }
    let total = hours * 3600.0 + mins * 60.0 + secs;
    (total > 0.0).then_some(total)
}

/// `Stream #0:1(jpn): Audio: ac3, ...` のような行から言語コードを取り出す
fn parse_stream_language(header: &str) -> Option<String> {
    // `Stream #0:1(jpn)` または `Stream #0:1[0x2](eng)` の `(` 〜 `)` を探す
    let after_hash = header.split('#').nth(1)?;
    let start = after_hash.find('(')?;
    let rest = &after_hash[start + 1..];
    let end = rest.find(')')?;
    let lang = rest[..end].trim();
    if lang.is_empty() || lang.eq_ignore_ascii_case("und") {
        None
    } else {
        Some(lang.to_string())
    }
}

/// 映像ストリーム行から `WxH` を探し、幅・高さのいずれかが奇数か判定する
fn parse_odd_dimensions(details: &str) -> bool {
    for part in details.split(',') {
        let token = part.split_whitespace().next().unwrap_or("");
        if let Some((w, h)) = token.split_once('x')
            && w.len() >= 2
            && h.len() >= 2
            && let (Ok(wi), Ok(hi)) = (w.parse::<u32>(), h.parse::<u32>())
            && wi > 0
            && hi > 0
        {
            return (wi & 1 == 1) || (hi & 1 == 1);
        }
    }
    false
}

/// 映像ストリーム行から FPS（`23.98 fps` / `30 tbr` 等）を抽出する
fn parse_video_fps(details: &str) -> Option<f64> {
    for suffix in [" fps", " tbr"] {
        for part in details.split(',') {
            let trimmed = part.trim();
            if let Some(num) = trimmed.strip_suffix(suffix)
                && let Ok(v) = num.trim().parse::<f64>()
                && v.is_finite()
                && (1.0..=240.0).contains(&v)
            {
                return Some(v);
            }
        }
    }
    None
}

/// `ffmpeg -hide_banner -nostdin -i <path>` の stderr を解析して再生時間・映像・音声情報を返す
pub(crate) fn parse_probe_output(stderr: &str) -> ProbedMedia {
    let mut media = ProbedMedia::default();
    let mut current_audio: Option<usize> = None;

    for raw_line in stderr.lines() {
        let trimmed = raw_line.trim();
        if let Some(rest) = trimmed.strip_prefix("Duration:") {
            if media.duration.is_none() {
                media.duration = parse_ffmpeg_duration(rest);
            }
            current_audio = None;
            continue;
        }
        if trimmed.starts_with("Stream #0:") {
            current_audio = None;
            if let Some(idx) = trimmed.find(": Video:") {
                let details = trimmed[idx + ": Video:".len()..].trim();
                // カバー画像（attached pic）は映像トラックとして扱わない
                if !media.has_video && !details.contains("attached pic") {
                    media.has_video = true;
                    media.video_odd_size = parse_odd_dimensions(details);
                    media.video_fps = parse_video_fps(details);
                }
            } else if let Some(idx) = trimmed.find(": Audio:") {
                let header = &trimmed[..idx];
                let details = trimmed[idx + ": Audio:".len()..].trim();
                let codec_token = details
                    .split([',', '(', ' '])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase();
                let codec = if codec_token.is_empty() {
                    "AUDIO".to_string()
                } else {
                    codec_token
                };
                let language = parse_stream_language(header);
                let default = details.contains("(default)");
                media.audio_tracks.push(RemuxAudioTrack {
                    name: None,
                    language,
                    codec,
                    // FFmpeg が AAC へ変換して出力するため、WebView / MSE で再生可能として扱う
                    codec_string: Some("mp4a.40.2".to_string()),
                    default,
                });
                current_audio = Some(media.audio_tracks.len() - 1);
            }
            continue;
        }
        // 直前の音声ストリームに紐づく Metadata の title を拾う
        if let Some(audio_idx) = current_audio {
            if trimmed.starts_with("Input #")
                || trimmed.starts_with("Chapter #")
                || trimmed.starts_with("Output #")
            {
                current_audio = None;
            } else if let Some((k, v)) = trimmed.split_once(':')
                && k.trim().eq_ignore_ascii_case("title")
            {
                let title = v.trim();
                if !title.is_empty() {
                    media.audio_tracks[audio_idx].name = Some(title.to_string());
                }
            }
        }
    }

    media
}

fn probe_media(ffmpeg_path: &Path, input_path: &Path) -> Result<ProbedMedia, String> {
    let input_str = input_path.to_string_lossy();
    let out = run_command_with_timeout(
        ffmpeg_path,
        &["-hide_banner", "-nostdin", "-i", input_str.as_ref()],
        PROBE_TIMEOUT,
    )
    .map_err(format_run_error)?;
    let media = parse_probe_output(&out.stderr);
    if !media.has_video {
        return Err("このファイルには映像トラックがありません".to_string());
    }
    Ok(media)
}

/// エンコーダごとの軽量・低遅延オプションと FFmpeg コマンド引数を組み立てる
pub(crate) fn build_ffmpeg_args(
    input_path: &Path,
    seek_sec: f64,
    audio_index: Option<usize>,
    video_encoder: &str,
    audio_encoder: Option<&str>,
    fps: Option<f64>,
    odd_size: bool,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-nostdin".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];

    if seek_sec > 0.0 {
        args.push("-ss".to_string());
        args.push(format!("{seek_sec:.3}"));
    }

    args.push("-i".to_string());
    args.push(input_path.to_string_lossy().into_owned());

    // 映像は先頭の映像ストリーム（大文字 V でカバー画像を除外）、音声は指定されたトラックのみ（字幕・データは除外）
    args.push("-map".to_string());
    args.push("0:V:0".to_string());
    if let (Some(idx), Some(_)) = (audio_index, audio_encoder) {
        args.push("-map".to_string());
        args.push(format!("0:a:{idx}"));
    } else {
        args.push("-an".to_string());
    }
    args.push("-sn".to_string());
    args.push("-dn".to_string());

    // 映像エンコーダ設定（"copy" のときは無変換で音声だけ変換する軽量モード）
    args.push("-c:v".to_string());
    args.push(video_encoder.to_string());
    if video_encoder != "copy" {
        match video_encoder {
            "h264_videotoolbox" => {
                args.extend(
                    ["-realtime", "true", "-b:v", "8M", "-maxrate", "12M"].map(String::from),
                );
            }
            "h264_nvenc" => {
                args.extend(
                    ["-preset", "fast", "-rc", "vbr", "-cq", "23", "-b:v", "0"].map(String::from),
                );
            }
            "h264_qsv" => {
                args.extend(["-preset", "veryfast", "-global_quality", "23"].map(String::from));
            }
            "h264_amf" => {
                args.extend(["-quality", "speed"].map(String::from));
            }
            "h264_mf" => {
                args.extend(["-rate_control", "quality", "-quality", "75"].map(String::from));
            }
            "libx264" => {
                args.extend(
                    ["-preset", "veryfast", "-crf", "23", "-tune", "zerolatency"].map(String::from),
                );
            }
            "libopenh264" => {
                args.extend(["-b:v", "6M"].map(String::from));
            }
            _ => {}
        }

        // 10bit / 4:4:4 素材でも HW エンコーダおよび WebView で確実に再生できるよう 8bit 4:2:0 に揃える
        args.push("-pix_fmt".to_string());
        args.push("yuv420p".to_string());

        // 奇数解像度の動画のみ 2 の倍数へ丸める（偶数解像度ではフィルタを通さず負荷を避ける）
        if odd_size {
            args.push("-vf".to_string());
            args.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string());
        }

        // 約 1 秒ごとのキーフレーム（起動・シーク応答を速くし、1 断片あたりのメモリを抑える）
        let gop = fps.map(|f| (f.round() as u32).clamp(24, 60)).unwrap_or(30);
        args.push("-g".to_string());
        args.push(gop.to_string());
        args.push("-bf".to_string());
        args.push("0".to_string());
    }

    // 音声エンコーダ設定（多チャンネルはステレオへ揃えて WebView 互換性を保つ）
    if let (Some(_), Some(a_enc)) = (audio_index, audio_encoder) {
        args.push("-c:a".to_string());
        args.push(a_enc.to_string());
        args.push("-b:a".to_string());
        args.push("192k".to_string());
        args.push("-ac".to_string());
        args.push("2".to_string());
    }

    // MSE 向け fragmented MP4 を標準出力へ流す
    args.extend(
        [
            "-f",
            "mp4",
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
            "pipe:1",
        ]
        .map(String::from),
    );

    args
}

// ---- fragmented MP4 ボックスパーサ & tfdt 時刻シフト ----

/// ストリームから MP4 トップレベルボックスを 1 つ丸ごと（ヘッダ含む）読み取る。EOF なら Ok(None)
pub(crate) fn read_mp4_box<R: Read>(r: &mut R) -> io::Result<Option<([u8; 4], Vec<u8>)>> {
    let mut header = [0u8; 8];
    if !read_exact_or_eof(r, &mut header)? {
        return Ok(None);
    }
    let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    let kind = [header[4], header[5], header[6], header[7]];

    let (total_size, header_len, ext) = if size32 == 1 {
        let mut ext = [0u8; 8];
        r.read_exact(&mut ext)?;
        let size64 = u64::from_be_bytes(ext);
        if !(16..=MAX_MP4_BOX_BYTES as u64).contains(&size64) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MP4 ボックスのサイズが不正です",
            ));
        }
        (size64 as usize, 16usize, Some(ext))
    } else {
        if !(8..=MAX_MP4_BOX_BYTES).contains(&(size32 as usize)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MP4 ボックスのサイズが不正です",
            ));
        }
        (size32 as usize, 8usize, None)
    };

    let mut buf = vec![0u8; total_size];
    buf[..8].copy_from_slice(&header);
    if let Some(ext) = ext {
        buf[8..16].copy_from_slice(&ext);
    }
    r.read_exact(&mut buf[header_len..])?;
    Ok(Some((kind, buf)))
}

/// 1 バイト目が EOF なら Ok(false)、途中 EOF は UnexpectedEof、全バイト読めたら Ok(true)
fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut offset = 0;
    while offset < buf.len() {
        match r.read(&mut buf[offset..]) {
            Ok(0) => {
                if offset == 0 {
                    return Ok(false);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "MP4 ボックスの途中でストリームが終了しました",
                ));
            }
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// バッファ内の子ボックスを順に返すイテレータ `(kind, body_slice)`
fn iter_child_boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos.checked_add(8).is_some_and(|e| e <= data.len()) {
        let size32 = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        let kind = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (size, hdr) = if size32 == 1 {
            if pos.checked_add(16).is_none_or(|e| e > data.len()) {
                break;
            }
            let s64 = u64::from_be_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
            ]);
            let Ok(size) = usize::try_from(s64) else {
                break;
            };
            if size < 16 {
                break;
            }
            (size, 16usize)
        } else if size32 == 0 {
            (data.len() - pos, 8usize)
        } else if (size32 as usize) < 8 {
            break;
        } else {
            (size32 as usize, 8usize)
        };
        let Some(end) = pos.checked_add(size) else {
            break;
        };
        if end > data.len() {
            break;
        }
        out.push((kind, &data[pos + hdr..end]));
        pos = end;
    }
    out
}

/// ボックス先頭バイトから本体開始オフセット（通常 8 / 64bit 拡張 16）を返す
fn box_header_len(box_bytes: &[u8]) -> Option<usize> {
    if box_bytes.len() < 8 {
        return None;
    }
    if box_bytes[..4] == [0, 0, 0, 1] {
        (box_bytes.len() >= 16).then_some(16)
    } else {
        Some(8)
    }
}

/// `moov` ボックスから取り出した MSE 用のコーデック文字列とトラック別 timescale
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MoovInfo {
    pub(crate) video_codec: String,
    pub(crate) has_audio: bool,
    pub(crate) timescales: Vec<(u32, u32)>,
}

/// `moov` ボックス本体（ヘッダ含む）から track_id ごとの timescale と `avc1.PPCCLL` を抽出する
pub(crate) fn parse_moov_info(moov_box: &[u8]) -> MoovInfo {
    let body = box_header_len(moov_box).map_or(&[][..], |h| &moov_box[h..]);
    let mut video_codec: Option<String> = None;
    let mut has_audio = false;
    let mut timescales = Vec::new();

    for (kind, trak_body) in iter_child_boxes(body) {
        if &kind != b"trak" {
            continue;
        }
        let mut track_id: Option<u32> = None;
        let mut timescale: Option<u32> = None;
        for (ckind, cbody) in iter_child_boxes(trak_body) {
            if &ckind == b"tkhd" && cbody.len() >= 20 {
                let version = cbody[0];
                let id_off = if version == 1 { 20 } else { 12 };
                if cbody.len() >= id_off + 4 {
                    track_id = Some(u32::from_be_bytes([
                        cbody[id_off],
                        cbody[id_off + 1],
                        cbody[id_off + 2],
                        cbody[id_off + 3],
                    ]));
                }
            } else if &ckind == b"mdia" {
                for (mkind, mbody) in iter_child_boxes(cbody) {
                    if &mkind == b"mdhd" && mbody.len() >= 20 {
                        let version = mbody[0];
                        let ts_off = if version == 1 { 20 } else { 12 };
                        if mbody.len() >= ts_off + 4 {
                            timescale = Some(u32::from_be_bytes([
                                mbody[ts_off],
                                mbody[ts_off + 1],
                                mbody[ts_off + 2],
                                mbody[ts_off + 3],
                            ]));
                        }
                    } else if &mkind == b"minf" {
                        for (ikind, ibody) in iter_child_boxes(mbody) {
                            if &ikind != b"stbl" {
                                continue;
                            }
                            for (skind, sbody) in iter_child_boxes(ibody) {
                                if &skind != b"stsd" || sbody.len() < 8 {
                                    continue;
                                }
                                // FullBox(4) + entry_count(4) の後ろにサンプルエントリが並ぶ
                                for (ekind, ebody) in iter_child_boxes(&sbody[8..]) {
                                    if &ekind == b"avc1" || &ekind == b"avc3" {
                                        // VisualSampleEntry 固定部（78 バイト）の後ろに avcC がある
                                        if ebody.len() > 78 {
                                            for (xkind, xbody) in iter_child_boxes(&ebody[78..]) {
                                                if &xkind == b"avcC" && xbody.len() >= 4 {
                                                    video_codec = Some(format!(
                                                        "avc1.{:02X}{:02X}{:02X}",
                                                        xbody[1], xbody[2], xbody[3]
                                                    ));
                                                }
                                            }
                                        }
                                    } else if &ekind == b"hvc1" || &ekind == b"hev1" {
                                        video_codec = Some("hvc1.1.6.L120.B0".to_string());
                                        if ebody.len() > 78 {
                                            for (xkind, xbody) in iter_child_boxes(&ebody[78..]) {
                                                if &xkind == b"hvcC" && xbody.len() >= 13 {
                                                    let profile = xbody[1] & 0x1F;
                                                    let tier = if xbody[1] & 0x20 != 0 {
                                                        'H'
                                                    } else {
                                                        'L'
                                                    };
                                                    let level = xbody[12];
                                                    video_codec = Some(format!(
                                                        "hvc1.{profile}.4.{tier}{level}.B0"
                                                    ));
                                                }
                                            }
                                        }
                                    } else if &ekind == b"vp09" {
                                        video_codec = Some("vp09.00.10.08".to_string());
                                    } else if &ekind == b"av01" {
                                        video_codec = Some("av01.0.04M.08".to_string());
                                    } else if &ekind == b"mp4a" {
                                        has_audio = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let (Some(id), Some(ts)) = (track_id, timescale)
            && ts > 0
        {
            timescales.push((id, ts));
        }
    }

    MoovInfo {
        video_codec: video_codec.unwrap_or_else(|| "avc1.42E01E".to_string()),
        has_audio,
        timescales,
    }
}

/// シーク後に FFmpeg が 0 基準で出力した `moof` の `tfdt`（baseMediaDecodeTime）へ
/// シーク時刻ぶんのオフセットを加算する。v0 (32bit) が `u32::MAX` を超える場合は v1 (64bit) へ
/// 昇格させ、`tfdt` / `traf` / `moof` サイズと `trun` の `data_offset` を補正する
pub(crate) fn shift_moof_tfdt(moof_box: &mut Vec<u8>, timescales: &[(u32, u32)], offset_sec: f64) {
    if offset_sec <= 0.0 || moof_box.len() < 8 || &moof_box[4..8] != b"moof" {
        return;
    }
    let Some(hdr_len) = box_header_len(moof_box) else {
        return;
    };
    let mut pos = hdr_len;
    let mut total_growth = 0usize;
    while pos.checked_add(8).is_some_and(|e| e <= moof_box.len()) {
        let size = u32::from_be_bytes([
            moof_box[pos],
            moof_box[pos + 1],
            moof_box[pos + 2],
            moof_box[pos + 3],
        ]) as usize;
        let kind = [
            moof_box[pos + 4],
            moof_box[pos + 5],
            moof_box[pos + 6],
            moof_box[pos + 7],
        ];
        if size < 8 || pos.checked_add(size).is_none_or(|e| e > moof_box.len()) {
            break;
        }
        let mut next_size = size;
        if &kind == b"traf" {
            let growth = shift_traf_tfdt(moof_box, pos, size, timescales, offset_sec);
            next_size += growth;
            total_growth += growth;
        }
        pos += next_size;
    }

    if total_growth > 0 {
        // moof 全体のサイズを更新
        if hdr_len == 8 {
            let new_moof = moof_box.len() as u32;
            moof_box[0..4].copy_from_slice(&new_moof.to_be_bytes());
        } else if hdr_len == 16 {
            let new_moof = moof_box.len() as u64;
            moof_box[8..16].copy_from_slice(&new_moof.to_be_bytes());
        }
        // moof のバイト長が増えたぶん、moof 先頭基準の traf 内の trun.data_offset を増やす
        let delta_off = total_growth as i32;
        let mut p = hdr_len;
        let mut traf_index = 0usize;
        while p.checked_add(8).is_some_and(|e| e <= moof_box.len()) {
            let size = u32::from_be_bytes([
                moof_box[p],
                moof_box[p + 1],
                moof_box[p + 2],
                moof_box[p + 3],
            ]) as usize;
            let kind = [
                moof_box[p + 4],
                moof_box[p + 5],
                moof_box[p + 6],
                moof_box[p + 7],
            ];
            if size < 8 || p.checked_add(size).is_none_or(|e| e > moof_box.len()) {
                break;
            }
            if &kind == b"traf" {
                let mut base_is_moof = traf_index == 0;
                let mut q = p + 8;
                let traf_end = p + size;
                while q.checked_add(8).is_some_and(|e| e <= traf_end) {
                    let csize = u32::from_be_bytes([
                        moof_box[q],
                        moof_box[q + 1],
                        moof_box[q + 2],
                        moof_box[q + 3],
                    ]) as usize;
                    let ckind = [
                        moof_box[q + 4],
                        moof_box[q + 5],
                        moof_box[q + 6],
                        moof_box[q + 7],
                    ];
                    if csize < 8 || q.checked_add(csize).is_none_or(|e| e > traf_end) {
                        break;
                    }
                    if &ckind == b"tfhd" && csize >= 16 {
                        let tf_flags = u32::from_be_bytes([
                            0,
                            moof_box[q + 9],
                            moof_box[q + 10],
                            moof_box[q + 11],
                        ]);
                        if tf_flags & 0x00_0001 != 0 {
                            base_is_moof = false;
                            // 明示的な base_data_offset が同じファイル内を指す場合は moof 伸長分だけずらす
                            if csize >= 24 {
                                let cur = u64::from_be_bytes([
                                    moof_box[q + 16],
                                    moof_box[q + 17],
                                    moof_box[q + 18],
                                    moof_box[q + 19],
                                    moof_box[q + 20],
                                    moof_box[q + 21],
                                    moof_box[q + 22],
                                    moof_box[q + 23],
                                ]);
                                let updated = cur.saturating_add(total_growth as u64);
                                moof_box[q + 16..q + 24].copy_from_slice(&updated.to_be_bytes());
                            }
                        } else if tf_flags & 0x02_0000 != 0 {
                            base_is_moof = true;
                        }
                        break;
                    }
                    q += csize;
                }
                if base_is_moof {
                    let mut q = p + 8;
                    while q.checked_add(8).is_some_and(|e| e <= traf_end) {
                        let csize = u32::from_be_bytes([
                            moof_box[q],
                            moof_box[q + 1],
                            moof_box[q + 2],
                            moof_box[q + 3],
                        ]) as usize;
                        let ckind = [
                            moof_box[q + 4],
                            moof_box[q + 5],
                            moof_box[q + 6],
                            moof_box[q + 7],
                        ];
                        if csize < 8 || q.checked_add(csize).is_none_or(|e| e > traf_end) {
                            break;
                        }
                        if &ckind == b"trun" && csize >= 20 {
                            let flags = u32::from_be_bytes([
                                0,
                                moof_box[q + 9],
                                moof_box[q + 10],
                                moof_box[q + 11],
                            ]);
                            if flags & 0x01 != 0 {
                                let cur = i32::from_be_bytes([
                                    moof_box[q + 16],
                                    moof_box[q + 17],
                                    moof_box[q + 18],
                                    moof_box[q + 19],
                                ]);
                                let updated = cur.saturating_add(delta_off);
                                moof_box[q + 16..q + 20].copy_from_slice(&updated.to_be_bytes());
                            }
                        }
                        q += csize;
                    }
                }
                traf_index += 1;
            }
            p += size;
        }
    }
}

/// 1 つの `traf` 内の `tfdt` をシフトする。v0 -> v1 昇格で増えたバイト数（0 または 4）を返す
fn shift_traf_tfdt(
    moof_box: &mut Vec<u8>,
    traf_pos: usize,
    traf_size: usize,
    timescales: &[(u32, u32)],
    offset_sec: f64,
) -> usize {
    let traf_start = traf_pos + 8;
    let traf_end = traf_pos + traf_size;

    // 1 パス目: tfhd から track_id を取得
    let mut track_id: Option<u32> = None;
    let mut pos = traf_start;
    while pos.checked_add(8).is_some_and(|e| e <= traf_end) {
        let size = u32::from_be_bytes([
            moof_box[pos],
            moof_box[pos + 1],
            moof_box[pos + 2],
            moof_box[pos + 3],
        ]) as usize;
        let kind = [
            moof_box[pos + 4],
            moof_box[pos + 5],
            moof_box[pos + 6],
            moof_box[pos + 7],
        ];
        if size < 8 || pos.checked_add(size).is_none_or(|e| e > traf_end) {
            break;
        }
        if &kind == b"tfhd" && size >= 16 {
            track_id = Some(u32::from_be_bytes([
                moof_box[pos + 12],
                moof_box[pos + 13],
                moof_box[pos + 14],
                moof_box[pos + 15],
            ]));
            break;
        }
        pos += size;
    }

    let Some(tid) = track_id else { return 0 };
    let Some(&(_, timescale)) = timescales.iter().find(|&&(id, _)| id == tid) else {
        return 0;
    };
    let delta = (offset_sec * timescale as f64).round().max(0.0) as u64;
    if delta == 0 {
        return 0;
    }

    // 2 パス目: tfdt の baseMediaDecodeTime に delta を加算
    pos = traf_start;
    while pos.checked_add(8).is_some_and(|e| e <= traf_end) {
        let size = u32::from_be_bytes([
            moof_box[pos],
            moof_box[pos + 1],
            moof_box[pos + 2],
            moof_box[pos + 3],
        ]) as usize;
        let kind = [
            moof_box[pos + 4],
            moof_box[pos + 5],
            moof_box[pos + 6],
            moof_box[pos + 7],
        ];
        if size < 8 || pos.checked_add(size).is_none_or(|e| e > traf_end) {
            break;
        }
        if &kind == b"tfdt" && size >= 16 {
            let version = moof_box[pos + 8];
            if version == 1 && size >= 20 {
                let cur = u64::from_be_bytes([
                    moof_box[pos + 12],
                    moof_box[pos + 13],
                    moof_box[pos + 14],
                    moof_box[pos + 15],
                    moof_box[pos + 16],
                    moof_box[pos + 17],
                    moof_box[pos + 18],
                    moof_box[pos + 19],
                ]);
                let next = cur.saturating_add(delta);
                moof_box[pos + 12..pos + 20].copy_from_slice(&next.to_be_bytes());
                return 0;
            } else if version == 0 {
                let cur = u32::from_be_bytes([
                    moof_box[pos + 12],
                    moof_box[pos + 13],
                    moof_box[pos + 14],
                    moof_box[pos + 15],
                ]) as u64;
                let next = cur.saturating_add(delta);
                if next <= u32::MAX as u64 {
                    moof_box[pos + 12..pos + 16].copy_from_slice(&(next as u32).to_be_bytes());
                    return 0;
                }
                // 32bit を超える場合は v1 (64bit) へ昇格させて時刻の張り付きを防ぐ
                let new_tfdt_size = (size + 4) as u32;
                let new_traf_size = (traf_size + 4) as u32;
                moof_box[pos..pos + 4].copy_from_slice(&new_tfdt_size.to_be_bytes());
                moof_box[pos + 8] = 1;
                let be = next.to_be_bytes();
                moof_box[pos + 12..pos + 16].copy_from_slice(&be[..4]);
                moof_box.splice(pos + 16..pos + 16, be[4..].iter().copied());
                moof_box[traf_pos..traf_pos + 4].copy_from_slice(&new_traf_size.to_be_bytes());
                return 4;
            }
            break;
        }
        pos += size;
    }
    0
}

/// 実行中の FFmpeg 子プロセスと、MSE 向け fMP4 断片の読み取り状態
pub(crate) struct FfmpegStream {
    ffmpeg_path: PathBuf,
    input_path: PathBuf,
    video_encoder: String,
    audio_encoder: Option<String>,
    audio_index: Option<usize>,
    fps: Option<f64>,
    odd_size: bool,
    control: StreamControl,
    init: Vec<u8>,
    timescales: Vec<(u32, u32)>,
    base_offset_sec: f64,
    reader: Option<BufReader<ChildStdout>>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    /// 起動直後に先行読み取りした最初の 1 断片（HW エンコーダの実動作確認を兼ねる）
    pending_fragment: Option<Vec<u8>>,
    eof: bool,
}

impl FfmpegStream {
    /// 外部 FFmpeg で動画を開き、最適なエンコーダ（video_copy 時は無変換優先 → HW → CPU）で始める
    pub(crate) fn open(
        ffmpeg_path: &Path,
        cache: &FfmpegEncoderCache,
        input_path: &Path,
        audio: Option<i64>,
        video_copy: bool,
    ) -> Result<(Self, MkvOpened), String> {
        if let Err((summary, detail)) = validate_ffmpeg_path(ffmpeg_path) {
            return Err(format!("FFmpeg を使えません（{summary}）: {detail}"));
        }

        let profile = cache.get_or_probe(ffmpeg_path)?;
        if !profile.has_mp4_muxer {
            return Err("指定された FFmpeg は MP4 出力に対応していません".to_string());
        }
        if !video_copy && profile.video_candidates.is_empty() {
            return Err("指定された FFmpeg に H.264 映像エンコーダが含まれていません".to_string());
        }

        let probed = probe_media(ffmpeg_path, input_path)?;
        let selected_audio = select_audio_track(
            &probed.audio_tracks,
            audio,
            profile.audio_encoder.as_deref(),
        );

        // video_copy 時は映像無変換を先頭にし、失敗すれば通常の HW/CPU 変換へフォールバックする
        let mut candidates = Vec::new();
        if video_copy {
            candidates.push("copy".to_string());
        }
        if let Some(working) = &profile.working_video_encoder
            && profile.video_candidates.iter().any(|c| c == working)
        {
            candidates.push(working.clone());
        }
        for c in &profile.video_candidates {
            if !candidates.contains(c) {
                candidates.push(c.clone());
            }
        }

        let mut last_err = String::from("FFmpeg での変換を開始できませんでした");
        for encoder in candidates {
            let mut stream = Self {
                ffmpeg_path: ffmpeg_path.to_path_buf(),
                input_path: input_path.to_path_buf(),
                video_encoder: encoder.clone(),
                audio_encoder: profile.audio_encoder.clone(),
                audio_index: selected_audio,
                fps: probed.video_fps,
                odd_size: probed.video_odd_size,
                control: StreamControl::new(),
                init: Vec::new(),
                timescales: Vec::new(),
                base_offset_sec: 0.0,
                reader: None,
                stderr_tail: Arc::new(Mutex::new(Vec::new())),
                pending_fragment: None,
                eof: false,
            };

            match stream.start_and_verify() {
                Ok(moov_info) => {
                    let copied = encoder == "copy";
                    if !copied {
                        cache.remember_working_video_encoder(ffmpeg_path, &encoder);
                    }
                    let audio_label = selected_audio
                        .map(|i| i.to_string())
                        .unwrap_or_else(|| "none".to_string());
                    let file_display = input_path.display();
                    log::info!(
                        "FFmpeg 再生を開始: encoder={encoder} audio={audio_label} file={file_display}"
                    );
                    let opened = MkvOpened {
                        id: 0,
                        video_codec: moov_info.video_codec,
                        audio_codec: if moov_info.has_audio {
                            Some("mp4a.40.2".to_string())
                        } else {
                            None
                        },
                        separate_audio: false,
                        duration: probed.duration,
                        audio_tracks: probed.audio_tracks,
                        audio: selected_audio,
                        transcoded: !copied,
                        can_transcode: copied && !profile.video_candidates.is_empty(),
                    };
                    return Ok((stream, opened));
                }
                Err(e) => {
                    log::warn!("FFmpeg エンコーダ {encoder} での変換に失敗しました: {e}");
                    stream.stop_child();
                    last_err = e;
                }
            }
        }

        Err(format!(
            "FFmpeg でこの動画を変換できませんでした: {last_err}"
        ))
    }

    pub(crate) fn control(&self) -> StreamControl {
        self.control.clone()
    }

    pub(crate) fn init_segment(&self) -> Vec<u8> {
        self.init.clone()
    }

    /// 最初の `moov` と 1 断片目まで読み、エンコーダが実機で動作するか確かめる
    fn start_and_verify(&mut self) -> Result<MoovInfo, String> {
        let control = self.control.clone();
        let timed_out = Arc::new(AtomicBool::new(false));
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let timed_out_bg = timed_out.clone();
        let done_bg = done.clone();
        thread::spawn(move || {
            let (lock, cvar) = &*done_bg;
            let guard = match lock.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            let (guard, wait_res) = match cvar.wait_timeout_while(guard, STARTUP_TIMEOUT, |d| !*d) {
                Ok(res) => res,
                Err(e) => e.into_inner(),
            };
            if !*guard && wait_res.timed_out() {
                timed_out_bg.store(true, Ordering::Release);
                control.cancel();
            }
        });

        struct WatchdogGuard(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for WatchdogGuard {
            fn drop(&mut self) {
                let (lock, cvar) = &*self.0;
                if let Ok(mut d) = lock.lock() {
                    *d = true;
                    cvar.notify_all();
                }
            }
        }
        let _watchdog = WatchdogGuard(done);

        let result = (|| {
            let (init, moov_info) = self.spawn_and_read_init(0.0)?;
            self.init = init;
            self.timescales = moov_info.timescales.clone();
            // 最初の 1 断片を読んで HW エンコーダの初期化失敗を確実に検出する
            let first = self
                .read_next_fragment_raw()
                .map_err(|e| self.with_stderr(e.to_string()))?;
            if first.is_empty() {
                return Err(self.with_stderr("映像データが出力されませんでした".to_string()));
            }
            self.pending_fragment = Some(first);
            Ok(moov_info)
        })();

        if timed_out.load(Ordering::Acquire) {
            return Err("FFmpeg の起動がタイムアウトしました".to_string());
        }
        result
    }

    /// 指定秒数へシークし、FFmpeg をその位置から起動し直す
    pub(crate) fn seek(&mut self, time: f64) -> io::Result<f64> {
        self.stop_child();
        self.control.abort.store(false, Ordering::Release);
        self.pending_fragment = None;
        self.eof = false;
        self.base_offset_sec = if time.is_finite() && time > 0.0 {
            time
        } else {
            0.0
        };

        let (_, moov_info) = self
            .spawn_and_read_init(self.base_offset_sec)
            .map_err(io::Error::other)?;
        self.timescales = moov_info.timescales;
        Ok(self.base_offset_sec)
    }

    /// 次の断片（moof + mdat）を読む。終端または中断時は空 Vec を返す
    pub(crate) fn read_fragment(&mut self) -> io::Result<Vec<u8>> {
        if self.control.abort.load(Ordering::Acquire) {
            return Ok(Vec::new());
        }
        if let Some(frag) = self.pending_fragment.take() {
            return Ok(frag);
        }
        if self.eof {
            return Ok(Vec::new());
        }
        self.read_next_fragment_raw()
    }

    fn spawn_and_read_init(&mut self, seek_sec: f64) -> Result<(Vec<u8>, MoovInfo), String> {
        self.stop_child();
        if self.control.abort.load(Ordering::Acquire) {
            return Err("FFmpeg の起動が中断されました".to_string());
        }
        let args = build_ffmpeg_args(
            &self.input_path,
            seek_sec,
            self.audio_index,
            &self.video_encoder,
            self.audio_encoder.as_deref(),
            self.fps,
            self.odd_size,
        );

        let mut cmd = Command::new(&self.ffmpeg_path);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("FFmpeg を起動できませんでした: {e}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "FFmpeg の出力パイプを開けませんでした".to_string())?;
        let stderr_pipe = child.stderr.take();
        let stderr_tail = Arc::new(Mutex::new(Vec::with_capacity(STDERR_TAIL_BYTES)));
        self.stderr_tail = stderr_tail.clone();
        if let Some(mut err_reader) = stderr_pipe {
            thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while let Ok(n) = err_reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut guard) = stderr_tail.lock() {
                        guard.extend_from_slice(&buf[..n]);
                        if guard.len() > STDERR_TAIL_BYTES {
                            let drop_len = guard.len() - STDERR_TAIL_BYTES;
                            guard.drain(..drop_len);
                        }
                    }
                }
            });
        }

        match self.control.child.lock() {
            Ok(mut guard) => {
                if self.control.abort.load(Ordering::Acquire) {
                    drop(guard);
                    reap_child(child);
                    return Err("FFmpeg の起動が中断されました".to_string());
                }
                *guard = Some(child);
            }
            Err(_) => {
                reap_child(child);
                return Err("FFmpeg の状態管理が壊れています".to_string());
            }
        }
        self.reader = Some(BufReader::with_capacity(64 * 1024, stdout));

        let mut init = Vec::new();
        loop {
            if self.control.abort.load(Ordering::Acquire) {
                return Err("FFmpeg の起動が中断されました".to_string());
            }
            let read_res = {
                let reader = self
                    .reader
                    .as_mut()
                    .ok_or_else(|| "FFmpeg の出力ストリームが閉じられました".to_string())?;
                read_mp4_box(reader)
            };
            let Some((kind, box_bytes)) = read_res.map_err(|e| self.with_stderr(e.to_string()))?
            else {
                return Err(self.with_stderr("FFmpeg がヘッダを出力せずに終了しました".to_string()));
            };
            init.extend_from_slice(&box_bytes);
            if &kind == b"moov" {
                let info = parse_moov_info(&box_bytes);
                return Ok((init, info));
            }
        }
    }

    fn read_next_fragment_raw(&mut self) -> io::Result<Vec<u8>> {
        let Some(reader) = self.reader.as_mut() else {
            self.eof = true;
            return Ok(Vec::new());
        };
        let mut moof: Option<Vec<u8>> = None;
        loop {
            if self.control.abort.load(Ordering::Relaxed) {
                return Ok(Vec::new());
            }
            let next = match read_mp4_box(reader) {
                Ok(v) => v,
                Err(_) if self.control.abort.load(Ordering::Relaxed) => return Ok(Vec::new()),
                Err(e) => return Err(e),
            };
            let Some((kind, mut box_bytes)) = next else {
                self.eof = true;
                return Ok(Vec::new());
            };
            match &kind {
                b"moof" => {
                    shift_moof_tfdt(&mut box_bytes, &self.timescales, self.base_offset_sec);
                    moof = Some(box_bytes);
                }
                b"mdat" => {
                    if let Some(mut out) = moof.take() {
                        out.extend_from_slice(&box_bytes);
                        return Ok(out);
                    }
                }
                b"mfra" => {
                    // 末尾のランダムアクセス索引ボックス。ここが来たら終端
                    self.eof = true;
                    return Ok(Vec::new());
                }
                _ => {
                    // styp / sidx / free などは飛ばして次の moof/mdat を待つ
                }
            }
        }
    }

    fn with_stderr(&self, fallback: String) -> String {
        if let Ok(guard) = self.stderr_tail.lock()
            && !guard.is_empty()
        {
            let text = String::from_utf8_lossy(&guard);
            let last_line = text.lines().rev().map(str::trim).find(|l| !l.is_empty());
            if let Some(line) = last_line {
                return format!("{fallback} ({line})");
            }
        }
        fallback
    }

    fn stop_child(&mut self) {
        self.reader = None;
        if let Ok(mut guard) = self.control.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for FfmpegStream {
    fn drop(&mut self) {
        self.control.abort.store(true, Ordering::Relaxed);
        self.stop_child();
    }
}

fn select_audio_track(
    tracks: &[RemuxAudioTrack],
    requested: Option<i64>,
    audio_encoder: Option<&str>,
) -> Option<usize> {
    if tracks.is_empty() || audio_encoder.is_none() {
        return None;
    }
    match requested {
        Some(n) if n < 0 => None,
        Some(n) => {
            let idx = n as usize;
            (idx < tracks.len()).then_some(idx)
        }
        None => tracks.iter().position(|t| t.default).or(Some(0)),
    }
}
