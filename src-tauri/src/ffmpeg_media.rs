use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use tauri::AppHandle;
use tauri::ipc::Response;

use crate::ffmpeg::{
    RunError, configured_ffmpeg_path, run_command_with_timeout, run_command_with_timeout_capped,
    validate_ffmpeg_path,
};
use crate::mkv::remux::RemuxAudioTrack;
use crate::mkv::subtitles::SubtitleCue;

/// メタデータ読み取り（ヘッダのみ）のタイムアウト
const METADATA_TIMEOUT: Duration = Duration::from_secs(5);

/// サムネイル 1 枚抽出のタイムアウト
const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(4);

/// 字幕抽出のタイムアウト（数 GB の動画の全編スキャンに対応）
const SUBTITLE_TIMEOUT: Duration = Duration::from_secs(20);

/// 字幕 WebVTT 出力の読み取り上限（32 MiB）
const MAX_SUBTITLE_OUTPUT_BYTES: usize = 32 * 1024 * 1024;

/// テキスト字幕として WebVTT 抽出できるコーデック名（小文字）
const TEXT_SUBTITLE_CODECS: &[&str] = &[
    "subrip",
    "srt",
    "ass",
    "ssa",
    "mov_text",
    "webvtt",
    "text",
    "ttml",
    "sami",
    "microdvd",
    "realtext",
    "subviewer",
    "subviewer1",
    "mpl2",
    "jacosub",
];

/// 動画のチャプター情報
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VideoChapter {
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) title: String,
}

/// FFmpeg で検出したテキスト字幕トラックのメタ情報（本文は選択時にオンデマンド抽出）
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VideoSubtitleMeta {
    /// FFmpeg の `-map 0:s:<index>` に渡す 0 始まりの字幕ストリーム番号
    pub(crate) index: usize,
    pub(crate) name: String,
    pub(crate) language: String,
    pub(crate) codec: String,
}

/// 動画の軽量メタデータ（1 回のヘッダ読み取りでチャプター・音声・字幕をまとめて返す）
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VideoMetadata {
    pub(crate) chapters: Vec<VideoChapter>,
    pub(crate) audio_tracks: Vec<RemuxAudioTrack>,
    pub(crate) subtitle_tracks: Vec<VideoSubtitleMeta>,
}

/// コーデック名が WebVTT として抽出可能なテキスト字幕か判定する
pub(crate) fn is_text_subtitle_codec(codec: &str) -> bool {
    let lower = codec.trim().to_ascii_lowercase();
    TEXT_SUBTITLE_CODECS.iter().any(|c| *c == lower)
}

/// `Stream #0:1(jpn): ...` のような行から言語コードを取り出す（`und` は空）
fn parse_lang(header: &str) -> Option<String> {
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

/// `Chapter #0:0: start 0.000000, end 90.500000` の行から `(start, end)` を取り出す
fn parse_chapter_bounds(line: &str) -> Option<(f64, f64)> {
    let start_idx = line.find("start ")?;
    let after_start = &line[start_idx + "start ".len()..];
    let comma = after_start.find(',')?;
    let start: f64 = after_start[..comma].trim().parse().ok()?;
    let after_comma = &after_start[comma + 1..];
    let end_idx = after_comma.find("end ")?;
    let end_str = after_comma[end_idx + "end ".len()..]
        .split([',', ' '])
        .next()?
        .trim();
    let end: f64 = end_str.parse().ok()?;
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end < start {
        return None;
    }
    Some((start, end))
}

/// `ffmpeg -hide_banner -nostdin -i <path>` の stderr からチャプター・音声・テキスト字幕をまとめて抽出する
pub(crate) fn parse_video_metadata(stderr: &str) -> VideoMetadata {
    enum ActiveTarget {
        None,
        Chapter(usize),
        Audio(usize),
        Subtitle(usize),
    }

    let mut meta = VideoMetadata::default();
    let mut active = ActiveTarget::None;
    let mut subtitle_stream_idx: usize = 0;

    for raw_line in stderr.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("Chapter #0:") {
            if let Some((start, end)) = parse_chapter_bounds(trimmed) {
                meta.chapters.push(VideoChapter {
                    start,
                    end,
                    title: String::new(),
                });
                active = ActiveTarget::Chapter(meta.chapters.len() - 1);
            } else {
                active = ActiveTarget::None;
            }
            continue;
        }
        if trimmed.starts_with("Stream #0:") {
            active = ActiveTarget::None;
            if let Some(idx) = trimmed.find(": Audio:") {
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
                let language = parse_lang(header);
                let default = details.contains("(default)");
                meta.audio_tracks.push(RemuxAudioTrack {
                    name: None,
                    language,
                    codec,
                    codec_string: Some("mp4a.40.2".to_string()),
                    default,
                });
                active = ActiveTarget::Audio(meta.audio_tracks.len() - 1);
            } else if let Some(idx) = trimmed.find(": Subtitle:") {
                let header = &trimmed[..idx];
                let details = trimmed[idx + ": Subtitle:".len()..].trim();
                let codec_token = details.split([',', '(', ' ']).next().unwrap_or("").trim();
                let current_idx = subtitle_stream_idx;
                subtitle_stream_idx += 1;
                if is_text_subtitle_codec(codec_token) {
                    meta.subtitle_tracks.push(VideoSubtitleMeta {
                        index: current_idx,
                        name: String::new(),
                        language: parse_lang(header).unwrap_or_default(),
                        codec: codec_token.to_ascii_uppercase(),
                    });
                    active = ActiveTarget::Subtitle(meta.subtitle_tracks.len() - 1);
                }
            }
            continue;
        }
        if trimmed.starts_with("Input #")
            || trimmed.starts_with("Output #")
            || trimmed.starts_with("Duration:")
        {
            active = ActiveTarget::None;
            continue;
        }

        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("title")
        {
            let title = v.trim();
            if !title.is_empty() {
                match active {
                    ActiveTarget::Chapter(i) => {
                        meta.chapters[i].title = title.to_string();
                    }
                    ActiveTarget::Audio(i) => {
                        meta.audio_tracks[i].name = Some(title.to_string());
                    }
                    ActiveTarget::Subtitle(i) => {
                        meta.subtitle_tracks[i].name = title.to_string();
                    }
                    ActiveTarget::None => {}
                }
            }
        }
    }

    // タイトルが無いチャプターは「チャプター 1」などの連番で補う
    for (i, ch) in meta.chapters.iter_mut().enumerate() {
        if ch.title.is_empty() {
            ch.title = format!("チャプター {}", i + 1);
        }
    }

    meta
}

/// FFmpeg を使って動画のチャプター・音声・テキスト字幕のメタ情報を軽量に読む
/// 直近 8 件を (ffmpeg, path, 更新日時, サイズ) でキャッシュし、情報ウィンドウ開閉時の重複起動を避ける
pub(crate) fn probe_video_metadata(
    ffmpeg_path: &Path,
    video_path: &Path,
) -> Result<VideoMetadata, String> {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;

    type CacheKey = (PathBuf, PathBuf, Option<SystemTime>, u64);
    static META_CACHE: OnceLock<Mutex<VecDeque<(CacheKey, VideoMetadata)>>> = OnceLock::new();
    const MAX_META_CACHE: usize = 8;

    if let Err((summary, detail)) = validate_ffmpeg_path(ffmpeg_path) {
        return Err(format!("FFmpeg を使えません（{summary}）: {detail}"));
    }
    let key = std::fs::metadata(video_path).ok().map(|m| {
        (
            ffmpeg_path.to_path_buf(),
            video_path.to_path_buf(),
            m.modified().ok(),
            m.len(),
        )
    });
    if let Some(ref k) = key
        && let Ok(mut cache) = META_CACHE
            .get_or_init(|| Mutex::new(VecDeque::new()))
            .lock()
        && let Some(pos) = cache.iter().position(|(ck, _)| ck == k)
    {
        let entry = cache.remove(pos).expect("position in range");
        let meta = entry.1.clone();
        cache.push_back(entry);
        return Ok(meta);
    }
    let input = video_path.to_string_lossy();
    let out = run_command_with_timeout(
        ffmpeg_path,
        &["-hide_banner", "-nostdin", "-i", input.as_ref()],
        METADATA_TIMEOUT,
    )
    .map_err(|e| match e {
        RunError::Timeout => "FFmpeg の応答がタイムアウトしました".to_string(),
        RunError::Spawn(msg) => msg,
    })?;
    let meta = parse_video_metadata(&out.stderr);
    if let Some(k) = key
        && let Ok(mut cache) = META_CACHE
            .get_or_init(|| Mutex::new(VecDeque::new()))
            .lock()
    {
        cache.retain(|(ck, _)| ck != &k);
        cache.push_back((k, meta.clone()));
        while cache.len() > MAX_META_CACHE {
            cache.pop_front();
        }
    }
    Ok(meta)
}

/// FFmpeg 設定時のみ動画のメタデータ（チャプター・音声・テキスト字幕一覧）を返す。
/// FFmpeg 未設定のときは空のメタデータを即座に返す（プロセス起動なし）
#[tauri::command(async)]
pub(crate) fn video_metadata(app: AppHandle, path: String) -> Result<VideoMetadata, String> {
    let Some(ffmpeg_path) = configured_ffmpeg_path(&app) else {
        return Ok(VideoMetadata::default());
    };
    let target = Path::new(&path);
    if !crate::media::is_video(target) {
        return Ok(VideoMetadata::default());
    }
    probe_video_metadata(&ffmpeg_path, target)
}

/// WebVTT のタイムスタンプ（`HH:MM:SS.mmm` または `MM:SS.mmm`）を秒数に変換する
pub(crate) fn parse_vtt_timestamp(token: &str) -> Option<f64> {
    let cleaned = token.trim().replace(',', ".");
    let parts: Vec<&str> = cleaned.split(':').collect();
    match parts.as_slice() {
        [m, s] => {
            let mins: f64 = m.parse().ok()?;
            let secs: f64 = s.parse().ok()?;
            let total = mins * 60.0 + secs;
            total.is_finite().then_some(total)
        }
        [h, m, s] => {
            let hours: f64 = h.parse().ok()?;
            let mins: f64 = m.parse().ok()?;
            let secs: f64 = s.parse().ok()?;
            let total = hours * 3600.0 + mins * 60.0 + secs;
            total.is_finite().then_some(total)
        }
        _ => None,
    }
}

/// WebVTT テキストを `SubtitleCue` の配列へパースする
pub(crate) fn parse_webvtt(vtt: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let normalized = vtt.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim();
        if let Some((left, right)) = line.split_once("-->") {
            let start = parse_vtt_timestamp(left);
            let end_token = right.split_whitespace().next().unwrap_or("");
            let end = parse_vtt_timestamp(end_token);
            i += 1;
            let mut text_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                text_lines.push(lines[i].trim_end());
                i += 1;
            }
            if let (Some(start), Some(end)) = (start, end)
                && end > start
            {
                let text = text_lines.join("\n").trim().to_string();
                if !text.is_empty() {
                    cues.push(SubtitleCue { start, end, text });
                }
            }
        } else {
            i += 1;
        }
    }

    cues
}

/// FFmpeg で指定されたテキスト字幕ストリーム（`0:s:<stream_index>`）を WebVTT 抽出して返す
pub(crate) fn extract_subtitle_cues(
    ffmpeg_path: &Path,
    video_path: &Path,
    stream_index: usize,
) -> Result<Vec<SubtitleCue>, String> {
    if let Err((summary, detail)) = validate_ffmpeg_path(ffmpeg_path) {
        return Err(format!("FFmpeg を使えません（{summary}）: {detail}"));
    }
    let input = video_path.to_string_lossy();
    let map_arg = format!("0:s:{stream_index}");
    let out = run_command_with_timeout_capped(
        ffmpeg_path,
        &[
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-i",
            input.as_ref(),
            "-map",
            &map_arg,
            "-f",
            "webvtt",
            "pipe:1",
        ],
        SUBTITLE_TIMEOUT,
        MAX_SUBTITLE_OUTPUT_BYTES,
    )
    .map_err(|e| match e {
        RunError::Timeout => "字幕の読み込みがタイムアウトしました".to_string(),
        RunError::Spawn(msg) => msg,
    })?;
    if !out.success {
        return Err("字幕を抽出できませんでした".to_string());
    }
    if out.stdout_truncated {
        log::warn!(
            "字幕出力が上限 ({} bytes) を超えたため読み込みを中止しました: {}",
            MAX_SUBTITLE_OUTPUT_BYTES,
            video_path.display()
        );
        return Err("字幕データが大きすぎるため読み込めませんでした".to_string());
    }
    Ok(parse_webvtt(&out.stdout))
}

/// 動画の指定したテキスト字幕トラックをオンデマンドで抽出する
#[tauri::command(async)]
pub(crate) fn video_subtitle_cues(
    app: AppHandle,
    path: String,
    stream_index: usize,
) -> Result<Vec<SubtitleCue>, String> {
    let ffmpeg_path = configured_ffmpeg_path(&app)
        .ok_or_else(|| "FFmpeg のパスが設定されていません".to_string())?;
    extract_subtitle_cues(&ffmpeg_path, Path::new(&path), stream_index)
}

/// 指定時刻の 1 フレームを軽量な JPEG サムネイル（最大幅 320px）として抽出する
pub(crate) fn extract_thumbnail_jpeg(
    ffmpeg_path: &Path,
    video_path: &Path,
    time_sec: f64,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::thread;
    use std::time::Instant;

    if let Err((summary, detail)) = validate_ffmpeg_path(ffmpeg_path) {
        return Err(format!("FFmpeg を使えません（{summary}）: {detail}"));
    }
    let t = if time_sec.is_finite() && time_sec > 0.0 {
        time_sec
    } else {
        0.0
    };
    let ss_arg = format!("{t:.3}");
    let input = video_path.to_string_lossy();

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-ss",
        &ss_arg,
        "-i",
        input.as_ref(),
        "-map",
        "0:V:0",
        "-frames:v",
        "1",
        "-vf",
        "scale='min(320,iw)':-2",
        "-q:v",
        "6",
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("サムネイルの生成を起動できませんでした: {e}"))?;
    let stdout_pipe = child.stdout.take();
    // 最大 512 KiB（320px JPEG は通常 10〜30 KiB 程度）
    const MAX_THUMB_BYTES: usize = 512 * 1024;
    let reader_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let mut limited = (&mut r).take(MAX_THUMB_BYTES as u64);
            let _ = limited.read_to_end(&mut buf);
            let mut drain = [0u8; 4096];
            while let Ok(n) = r.read(&mut drain) {
                if n == 0 {
                    break;
                }
            }
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    thread::spawn(move || {
                        let _ = child.wait();
                    });
                    drop(reader_thread);
                    return Err("サムネイルの生成がタイムアウトしました".to_string());
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                thread::spawn(move || {
                    let _ = child.wait();
                });
                drop(reader_thread);
                return Err(format!("サムネイル生成の確認に失敗しました: {e}"));
            }
        }
    };

    let bytes = reader_thread.join().unwrap_or_default();
    if !status.success() || bytes.is_empty() {
        return Err("サムネイルを生成できませんでした".to_string());
    }
    Ok(bytes)
}

/// シークバーホバー時の動画サムネイル（JPEG バイト列）を返す。
/// FFmpeg 未設定時はエラーを返す（フロント側では未設定時にそもそも呼ばない）
#[tauri::command(async)]
pub(crate) fn video_thumbnail(app: AppHandle, path: String, time: f64) -> Result<Response, String> {
    let ffmpeg_path = configured_ffmpeg_path(&app)
        .ok_or_else(|| "FFmpeg のパスが設定されていません".to_string())?;
    let bytes = extract_thumbnail_jpeg(&ffmpeg_path, Path::new(&path), time, THUMBNAIL_TIMEOUT)?;
    Ok(Response::new(bytes))
}

/// 秒数を「M:SS」または「H:MM:SS」形式にする（ファイルの情報ウィンドウのチャプター表示用）
pub(crate) fn format_chapter_time(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// 「ファイルの情報」ウィンドウ向けに、FFmpeg 設定時のみチャプター一覧セクションを返す
pub(crate) fn info_chapter_section(
    app: &AppHandle,
    video_path: &Path,
) -> Option<crate::info::InfoSection> {
    let ffmpeg_path = configured_ffmpeg_path(app)?;
    let meta = probe_video_metadata(&ffmpeg_path, video_path).ok()?;
    if meta.chapters.is_empty() {
        return None;
    }
    let mut section = crate::info::InfoSection::new("チャプター");
    for (i, ch) in meta.chapters.iter().enumerate() {
        let label = format!("{}  {}", i + 1, format_chapter_time(ch.start));
        section.push(&label, ch.title.clone());
    }
    Some(section)
}
