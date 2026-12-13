// FFmpeg 連携ウィンドウの整形・表示モデル生成（DOM や Tauri API に依存しない純粋ロジック）

/** @type {Record<string, string>} */
const ENCODER_LABELS = {
  h264_videotoolbox: "VideoToolbox (h264_videotoolbox)",
  h264_nvenc: "NVIDIA NVENC (h264_nvenc)",
  h264_qsv: "Intel QSV (h264_qsv)",
  h264_amf: "AMD AMF (h264_amf)",
  h264_mf: "Media Foundation (h264_mf)",
  libx264: "libx264 (CPU)",
  libopenh264: "libopenh264 (CPU)",
  aac: "AAC (aac)",
  aac_at: "AudioToolbox AAC (aac_at)",
  libfdk_aac: "FDK-AAC (libfdk_aac)",
  libopus: "Opus (libopus)",
  opus: "Opus (opus)",
};

/**
 * 入力パスの前後空白と両端の引用符（エクスプローラーの「パスのコピー」等）を取り除く
 * @param {string} raw
 * @returns {string}
 */
export function normalizeFfmpegPath(raw) {
  if (typeof raw !== "string") return "";
  const trimmed = raw.trim();
  const doubleQuoted = trimmed.startsWith('"') && trimmed.endsWith('"');
  const singleQuoted = trimmed.startsWith("'") && trimmed.endsWith("'");
  if (trimmed.length >= 2 && (doubleQuoted || singleQuoted)) {
    return trimmed.slice(1, -1).trim();
  }
  return trimmed;
}

/**
 * エンコーダ名を画面表示用の読みやすい表記へ変える
 * @param {string} name
 * @returns {string}
 */
export function formatEncoderLabel(name) {
  return ENCODER_LABELS[name] ?? name;
}

/**
 * UNIX 時刻（ミリ秒）を地域の「YYYY/MM/DD HH:MM:SS」表記にする
 * @param {number} ms
 * @returns {string}
 */
export function formatCheckedAt(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n) => String(n).padStart(2, "0");
  const date = `${d.getFullYear()}/${pad(d.getMonth() + 1)}/${pad(d.getDate())}`;
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  return `${date} ${time}`;
}

/**
 * エンコーダ名の配列を一覧テキストにまとめる
 * @param {string[]} encoders
 * @param {string} emptyText
 * @returns {string}
 */
export function formatEncoderList(encoders, emptyText = "なし") {
  if (!Array.isArray(encoders) || encoders.length === 0) return emptyText;
  return encoders.map(formatEncoderLabel).join(" / ");
}

/**
 * Rust の check_ffmpeg 結果を画面表示用のモデルへ組み立てる
 * @param {import("./types.d.ts").FfmpegCheckResult} result
 * @returns {{
 *   status: "ok" | "error",
 *   badge: string,
 *   summary: string,
 *   error: string | null,
 *   warning: string | null,
 *   rows: Array<{ label: string, value: string }>,
 * }}
 */
export function buildCheckViewModel(result) {
  /** @type {Array<{ label: string, value: string }>} */
  const rows = [];
  if (result.path) {
    rows.push({ label: "実行ファイル", value: result.path });
  }

  if (!result.ok) {
    const checked = formatCheckedAt(result.checkedAt);
    if (checked) rows.push({ label: "確認日時", value: checked });
    return {
      status: "error",
      badge: "エラー",
      summary: result.summary || "FFmpeg を確認できませんでした",
      error: result.error ?? null,
      warning: null,
      rows,
    };
  }

  if (result.version) {
    rows.push({ label: "バージョン", value: result.version });
  }
  if (result.versionLine) {
    rows.push({ label: "詳細", value: result.versionLine });
  }

  /** @type {string[]} */
  const warnings = [];
  const cap = result.capabilities;
  if (cap) {
    rows.push({
      label: "MP4 出力",
      value: cap.mp4Muxer ? "対応 (mp4)" : "非対応",
    });
    rows.push({
      label: "映像 HW 変換",
      value: formatEncoderList(cap.videoHwEncoders, "なし（ビルドに含まれていません）"),
    });
    rows.push({
      label: "映像 CPU 変換",
      value: formatEncoderList(cap.videoSwEncoders, "なし"),
    });
    rows.push({
      label: "音声変換",
      value: formatEncoderList(cap.audioEncoders, "なし"),
    });

    if (!cap.mp4Muxer) {
      warnings.push("mp4 出力に非対応のため、一部の再生補助が動かない場合があります");
    }
    if (cap.videoHwEncoders.length === 0 && cap.videoSwEncoders.length === 0) {
      warnings.push("H.264 映像エンコーダが見つかりません（映像の再変換ができません）");
    }
    if (cap.audioEncoders.length === 0) {
      warnings.push("AAC / Opus 音声エンコーダが見つかりません（音声の変換ができません）");
    }
  }

  const checked = formatCheckedAt(result.checkedAt);
  if (checked) {
    rows.push({ label: "確認日時", value: checked });
  }

  return {
    status: "ok",
    badge: "確認済み",
    summary: result.summary || "FFmpeg を確認しました",
    error: null,
    warning: warnings.length > 0 ? warnings.join("。") : null,
    rows,
  };
}

/**
 * 保存済みの確認結果が指定パスに対応しているならそのオブジェクトを返す（不一致なら null）
 * @param {string} ffmpegPath
 * @param {import("./types.d.ts").FfmpegCheckResult | null | undefined} ffmpegCheck
 * @returns {import("./types.d.ts").FfmpegCheckResult | null}
 */
export function matchFfmpegCheck(ffmpegPath, ffmpegCheck) {
  const path = normalizeFfmpegPath(ffmpegPath);
  if (!path || !ffmpegCheck || typeof ffmpegCheck !== "object") return null;
  return normalizeFfmpegPath(ffmpegCheck.path) === path ? ffmpegCheck : null;
}

/**
 * 設定ウィンドウに表示する FFmpeg 連携の簡易ステータスを返す（未設定時は null）
 * @param {string} ffmpegPath
 * @param {import("./types.d.ts").FfmpegCheckResult | null | undefined} ffmpegCheck
 * @returns {{ status: "ok" | "error" | "pending", label: string, title: string } | null}
 */
export function ffmpegStatusBadge(ffmpegPath, ffmpegCheck) {
  const path = normalizeFfmpegPath(ffmpegPath);
  if (!path) return null;
  const matched = matchFfmpegCheck(path, ffmpegCheck);
  if (matched?.ok) {
    const ver = matched.version ? ` (${matched.version})` : "";
    return { status: "ok", label: "連携済み", title: `FFmpeg 連携済み${ver}: ${path}` };
  }
  if (matched) {
    return {
      status: "error",
      label: "エラー",
      title: matched.summary ? `${matched.summary}: ${path}` : path,
    };
  }
  return { status: "pending", label: "未確認", title: `パス設定済み（未確認）: ${path}` };
}
