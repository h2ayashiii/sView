use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

/// FFmpeg 連携ウィンドウのラベル（tauri.conf.json / capabilities/ffmpeg.json と合わせる）
pub(crate) const FFMPEG_LABEL: &str = "ffmpeg";

/// 確認コマンド 1 回あたりのタイムアウト。
/// 別プログラムや入力待ちで固まるバイナリを誤指定しても応答を返せるようにする
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// 確認コマンドの標準出力 / 標準エラー出力の読み取り上限（1 MiB）。
/// 想定外の巨大出力でメモリを消費し続けないための上限
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// ビルド内蔵を確認する映像ハードウェアエンコーダ（H.264 変換用）
const VIDEO_HW_CANDIDATES: &[&str] = &[
    "h264_videotoolbox",
    "h264_nvenc",
    "h264_qsv",
    "h264_amf",
    "h264_mf",
];

/// ビルド内蔵を確認する映像ソフトウェアエンコーダ（H.264 変換用）
const VIDEO_SW_CANDIDATES: &[&str] = &["libx264", "libopenh264"];

/// ビルド内蔵を確認する音声エンコーダ（AAC / Opus）
const AUDIO_CANDIDATES: &[&str] = &["aac", "aac_at", "libfdk_aac", "libopus", "opus"];

/// FFmpeg ビルドに含まれる主要機能の確認結果
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FfmpegCapabilities {
    /// fragmented MP4 の生成に必要な mp4 マルチプレクサを含むか
    pub(crate) mp4_muxer: bool,
    /// ビルドに含まれるハードウェア H.264 エンコーダ
    pub(crate) video_hw_encoders: Vec<String>,
    /// ビルドに含まれるソフトウェア H.264 エンコーダ
    pub(crate) video_sw_encoders: Vec<String>,
    /// ビルドに含まれる音声エンコーダ
    pub(crate) audio_encoders: Vec<String>,
}

/// FFmpeg 実行ファイルの生存・種別・バージョン・対応機能の確認結果
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FfmpegCheckResult {
    /// 生存・種別・バージョン確認がすべて通ったか
    pub(crate) ok: bool,
    /// 結果の短い見出し
    pub(crate) summary: String,
    /// 失敗時の詳しい理由
    pub(crate) error: Option<String>,
    /// 確認したパス（前後の空白や引用符を取り除いたもの）
    pub(crate) path: String,
    /// 検出した FFmpeg のバージョン文字列（例: "7.1.1"）
    pub(crate) version: Option<String>,
    /// `ffmpeg -version` の先頭行
    pub(crate) version_line: Option<String>,
    /// ビルドに含まれる主要エンコーダ・マルチプレクサ
    pub(crate) capabilities: Option<FfmpegCapabilities>,
    /// 確認した時刻（UNIX ミリ秒）
    pub(crate) checked_at: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RunError {
    Spawn(String),
    Timeout,
}

pub(crate) struct CommandOutput {
    pub(crate) status_code: Option<i32>,
    pub(crate) success: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) stdout_truncated: bool,
}

/// 入力されたパスの前後空白および両端の引用符（エクスプローラーの「パスのコピー」等）を取り除く
pub(crate) fn normalize_input_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

/// 設定に保存されている FFmpeg の実行ファイルパス（未設定・空なら None）
pub(crate) fn configured_ffmpeg_path(app: &AppHandle) -> Option<PathBuf> {
    let raw = crate::settings::settings_value(app, "ffmpegPath")?;
    let normalized = normalize_input_path(&raw);
    if normalized.is_empty() {
        None
    } else {
        Some(PathBuf::from(normalized))
    }
}

/// FFmpeg 連携ウィンドウを開く（設定ウィンドウの「FFmpeg 連携」から）。
/// 設定・ショートカット一覧と同じく、起動時に非表示で作ったものを表示して前面に出すだけ
#[tauri::command]
pub(crate) fn open_ffmpeg_window(app: AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window(FFMPEG_LABEL)
        .ok_or("FFmpeg 連携のウィンドウがありません")?;
    window
        .show()
        .map_err(|e| format!("FFmpeg 連携を表示できません: {e}"))?;
    window
        .set_focus()
        .map_err(|e| format!("FFmpeg 連携を前面にできません: {e}"))
}

/// 指定されたパスの FFmpeg について、生存・種別・バージョン・主要エンコーダを確認する。
/// 外部プロセスを起動するため async コマンドで実行し、UI スレッドを止めない
#[tauri::command(async)]
pub(crate) fn check_ffmpeg(path: String) -> FfmpegCheckResult {
    check_ffmpeg_path(&path, CHECK_TIMEOUT)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn failure(path: String, summary: &str, error: impl Into<String>) -> FfmpegCheckResult {
    FfmpegCheckResult {
        ok: false,
        summary: summary.to_string(),
        error: Some(error.into()),
        path,
        version: None,
        version_line: None,
        capabilities: None,
        checked_at: now_millis(),
    }
}

/// 実行前にパスの存在・ファイル種別・OS ごとの実行可否を確かめる
pub(crate) fn validate_ffmpeg_path(path: &Path) -> Result<(), (&'static str, String)> {
    if path.as_os_str().is_empty() {
        return Err((
            "パスが未指定です",
            "FFmpeg の実行ファイルのパスを指定してください".to_string(),
        ));
    }
    let meta = fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (
                "ファイルが見つかりません",
                "指定されたパスにファイルが存在しません。移動または削除されていないか確認してください"
                    .to_string(),
            )
        } else {
            (
                "ファイルを確認できません",
                format!("ファイル情報を読めませんでした: {e}"),
            )
        }
    })?;
    if !meta.is_file() {
        return Err((
            "実行ファイルではありません",
            "フォルダではなく FFmpeg の実行ファイルを指定してください".to_string(),
        ));
    }
    #[cfg(windows)]
    {
        let is_exe = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if !is_exe {
            return Err((
                "実行ファイルではありません",
                "Windows では FFmpeg の実行ファイル（.exe）を指定してください".to_string(),
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err((
                "実行権限がありません",
                "指定されたファイルに実行権限が付いていません（chmod +x 等を確認してください）"
                    .to_string(),
            ));
        }
    }
    Ok(())
}

/// 上限バイト数まで読み取り、残りは破棄して子プロセスのパイプ詰まりを防ぐ。
/// 戻り値は (読み取ったバイト列, 上限を超えて切り捨てたか)
fn read_capped<R: Read>(mut reader: R, limit: usize) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    let mut limited = (&mut reader).take(limit as u64);
    let _ = limited.read_to_end(&mut buf);
    let mut truncated = false;
    let mut drain = [0u8; 4096];
    while let Ok(n) = reader.read(&mut drain) {
        if n == 0 {
            break;
        }
        truncated = true;
    }
    (buf, truncated)
}

/// シェルを経由せず外部コマンドを直接起動し、タイムアウト付きで出力を集める（既定上限 1 MiB）
pub(crate) fn run_command_with_timeout(
    path: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<CommandOutput, RunError> {
    run_command_with_timeout_capped(path, args, timeout, MAX_OUTPUT_BYTES)
}

/// stdout の最大読み取りバイト数を指定して外部コマンドを実行する
pub(crate) fn run_command_with_timeout_capped(
    path: &Path,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<CommandOutput, RunError> {
    let mut cmd = Command::new(path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: コンソールウィンドウが一瞬点滅しないようにする
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| RunError::Spawn(format!("プロセスを起動できませんでした: {e}")))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = thread::spawn(move || {
        stdout_pipe
            .map(|r| read_capped(r, max_stdout_bytes))
            .unwrap_or_default()
    });
    let stderr_thread = thread::spawn(move || {
        stderr_pipe
            .map(|r| read_capped(r, MAX_OUTPUT_BYTES).0)
            .unwrap_or_default()
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    // 子孫プロセスがパイプを保持している場合に join() が永久ブロックしないよう切り離す
                    thread::spawn(move || {
                        let _ = child.wait();
                    });
                    drop(stdout_thread);
                    drop(stderr_thread);
                    return Err(RunError::Timeout);
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                thread::spawn(move || {
                    let _ = child.wait();
                });
                drop(stdout_thread);
                drop(stderr_thread);
                return Err(RunError::Spawn(format!(
                    "プロセスの状態を確認できませんでした: {e}"
                )));
            }
        }
    };

    let (stdout, stdout_truncated) = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(CommandOutput {
        status_code: status.code(),
        success: status.success(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        stdout_truncated,
    })
}

/// `ffmpeg -hide_banner -version` の出力から種別とバージョンを取り出す。
/// 返り値は `(バージョン文字列, 先頭行)`
pub(crate) fn parse_ffmpeg_version(
    stdout: &str,
) -> Result<(String, String), (&'static str, String)> {
    let first_line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or((
            "FFmpeg として確認できません",
            "バージョン情報が返りませんでした。別のプログラムを指定している可能性があります"
                .to_string(),
        ))?;

    let lower = first_line.to_ascii_lowercase();
    if lower.starts_with("ffprobe version ") {
        return Err((
            "ffprobe が指定されています",
            "ffprobe ではなく、ffmpeg 本体の実行ファイルを指定してください".to_string(),
        ));
    }
    if lower.starts_with("ffplay version ") {
        return Err((
            "ffplay が指定されています",
            "ffplay ではなく、ffmpeg 本体の実行ファイルを指定してください".to_string(),
        ));
    }
    if !lower.starts_with("ffmpeg version ") {
        return Err((
            "FFmpeg ではないプログラムです",
            "出力が FFmpeg のバージョン形式と一致しません。ffmpeg 本体の実行ファイルを指定してください"
                .to_string(),
        ));
    }

    let rest = &first_line["ffmpeg version ".len()..];
    let version = rest.split_whitespace().next().unwrap_or("").trim();
    if version.is_empty() {
        return Err((
            "バージョンを取得できません",
            "FFmpeg のバージョン文字列を読み取れませんでした".to_string(),
        ));
    }
    Ok((version.to_string(), first_line.to_string()))
}

/// `ffmpeg -hide_banner -muxers` の出力に mp4 マルチプレクサが含まれるかを判定する
pub(crate) fn parse_mp4_muxer(stdout: &str) -> bool {
    let mut in_list = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !in_list {
            // FFmpeg 6 以前は "--"、FFmpeg 7 以降は "---"（列増設）で区切られる
            if trimmed.len() >= 2 && trimmed.bytes().all(|b| b == b'-') {
                in_list = true;
            }
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(flags) = parts.next() else { continue };
        let Some(names) = parts.next() else { continue };
        if !flags.contains('E') {
            continue;
        }
        if names.split(',').any(|n| n.eq_ignore_ascii_case("mp4")) {
            return true;
        }
    }
    false
}

/// `ffmpeg -hide_banner -encoders` の出力から主要エンコーダの有無を抽出する
pub(crate) fn parse_encoders(stdout: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut video_found = std::collections::HashSet::new();
    let mut audio_found = std::collections::HashSet::new();
    let mut in_list = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !in_list {
            if trimmed.starts_with("------") {
                in_list = true;
            }
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(flags) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        let lower = name.to_ascii_lowercase();
        if flags.starts_with('V') {
            video_found.insert(lower);
        } else if flags.starts_with('A') {
            audio_found.insert(lower);
        }
    }

    let pick = |candidates: &[&str], set: &std::collections::HashSet<String>| -> Vec<String> {
        candidates
            .iter()
            .filter(|c| set.contains(**c))
            .map(|c| (*c).to_string())
            .collect()
    };

    (
        pick(VIDEO_HW_CANDIDATES, &video_found),
        pick(VIDEO_SW_CANDIDATES, &video_found),
        pick(AUDIO_CANDIDATES, &audio_found),
    )
}

/// 指定パスの検証からコマンド実行・能力確認までをまとめて行う（テスト用に timeout 指定可）
pub(crate) fn check_ffmpeg_path(raw_path: &str, timeout: Duration) -> FfmpegCheckResult {
    let normalized = normalize_input_path(raw_path);
    let path = Path::new(&normalized);

    if let Err((summary, detail)) = validate_ffmpeg_path(path) {
        return failure(normalized, summary, detail);
    }

    let version_out = match run_command_with_timeout(path, &["-hide_banner", "-version"], timeout) {
        Ok(out) => out,
        Err(RunError::Timeout) => {
            return failure(
                normalized,
                "応答がありませんでした",
                "一定時間内に終了しませんでした。別のプログラムを指定している可能性があります",
            );
        }
        Err(RunError::Spawn(msg)) => {
            return failure(normalized, "実行できませんでした", msg);
        }
    };

    if !version_out.success {
        let code = version_out
            .status_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "不明".to_string());
        let first_err = version_out
            .stderr
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty());
        let detail = match first_err {
            Some(line) => format!("終了コード {code}: {line}"),
            None => format!("終了コード {code} で異常終了しました"),
        };
        return failure(normalized, "実行に失敗しました", detail);
    }

    let (version, version_line) = match parse_ffmpeg_version(&version_out.stdout) {
        Ok(v) => v,
        Err((summary, detail)) => return failure(normalized, summary, detail),
    };

    // 対応機能チェック（失敗しても FFmpeg 自体の確認結果は返す）
    let mp4_muxer = run_command_with_timeout(path, &["-hide_banner", "-muxers"], timeout)
        .ok()
        .filter(|o| o.success)
        .map(|o| parse_mp4_muxer(&o.stdout))
        .unwrap_or(false);

    let (video_hw_encoders, video_sw_encoders, audio_encoders) =
        run_command_with_timeout(path, &["-hide_banner", "-encoders"], timeout)
            .ok()
            .filter(|o| o.success)
            .map(|o| parse_encoders(&o.stdout))
            .unwrap_or_default();

    FfmpegCheckResult {
        ok: true,
        summary: "FFmpeg を確認しました".to_string(),
        error: None,
        path: normalized,
        version: Some(version),
        version_line: Some(version_line),
        capabilities: Some(FfmpegCapabilities {
            mp4_muxer,
            video_hw_encoders,
            video_sw_encoders,
            audio_encoders,
        }),
        checked_at: now_millis(),
    }
}
