import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  buildCheckViewModel,
  ffmpegStatusBadge,
  formatCheckedAt,
  formatEncoderLabel,
  formatEncoderList,
  matchFfmpegCheck,
  normalizeFfmpegPath,
} from "../src/ffmpeg-format.js";

describe("ffmpeg-format", () => {
  it("normalizeFfmpegPath は前後空白と両端の引用符を取り除く", () => {
    assert.equal(normalizeFfmpegPath(""), "");
    assert.equal(normalizeFfmpegPath("   "), "");
    assert.equal(
      normalizeFfmpegPath('  "C:\\ffmpeg\\bin\\ffmpeg.exe"  '),
      "C:\\ffmpeg\\bin\\ffmpeg.exe"
    );
    assert.equal(normalizeFfmpegPath("'/opt/homebrew/bin/ffmpeg'"), "/opt/homebrew/bin/ffmpeg");
    assert.equal(normalizeFfmpegPath('"unbalanced'), '"unbalanced');
  });

  it("formatEncoderLabel / formatEncoderList は既知エンコーダを分かりやすく表記する", () => {
    assert.equal(formatEncoderLabel("h264_videotoolbox"), "VideoToolbox (h264_videotoolbox)");
    assert.equal(formatEncoderLabel("h264_nvenc"), "NVIDIA NVENC (h264_nvenc)");
    assert.equal(formatEncoderLabel("custom_enc"), "custom_enc");
    assert.equal(
      formatEncoderList(["h264_nvenc", "h264_qsv"]),
      "NVIDIA NVENC (h264_nvenc) / Intel QSV (h264_qsv)"
    );
    assert.equal(formatEncoderList([], "なし"), "なし");
  });

  it("formatCheckedAt は有効な UNIX ミリ秒を日時文字列へ整形する", () => {
    assert.equal(formatCheckedAt(0), "");
    assert.equal(formatCheckedAt(Number.NaN), "");
    assert.match(formatCheckedAt(1735689600000), /^\d{4}\/\d{2}\/\d{2} \d{2}:\d{2}:\d{2}$/);
  });

  it("buildCheckViewModel は成功結果を一覧行へ整形する", () => {
    const vm = buildCheckViewModel({
      ok: true,
      summary: "FFmpeg を確認しました",
      error: null,
      path: "/opt/homebrew/bin/ffmpeg",
      version: "7.1.1",
      versionLine: "ffmpeg version 7.1.1 Copyright (c) 2000-2024 the FFmpeg developers",
      capabilities: {
        mp4Muxer: true,
        videoHwEncoders: ["h264_videotoolbox"],
        videoSwEncoders: ["libx264"],
        audioEncoders: ["aac", "libopus"],
      },
      checkedAt: 1735689600000,
    });
    assert.equal(vm.status, "ok");
    assert.equal(vm.badge, "確認済み");
    assert.equal(vm.error, null);
    assert.equal(vm.warning, null);
    const byLabel = new Map(vm.rows.map((r) => [r.label, r.value]));
    assert.equal(byLabel.get("実行ファイル"), "/opt/homebrew/bin/ffmpeg");
    assert.equal(byLabel.get("バージョン"), "7.1.1");
    assert.equal(byLabel.get("MP4 出力"), "対応 (mp4)");
    assert.equal(byLabel.get("映像 HW 変換"), "VideoToolbox (h264_videotoolbox)");
    assert.equal(byLabel.get("映像 CPU 変換"), "libx264 (CPU)");
    assert.equal(byLabel.get("音声変換"), "AAC (aac) / Opus (libopus)");
  });

  it("buildCheckViewModel は必要な機能が欠けるビルドで警告を付ける", () => {
    const vm = buildCheckViewModel({
      ok: true,
      summary: "FFmpeg を確認しました",
      error: null,
      path: "/usr/bin/ffmpeg",
      version: "7.0",
      versionLine: "ffmpeg version 7.0",
      capabilities: {
        mp4Muxer: false,
        videoHwEncoders: [],
        videoSwEncoders: [],
        audioEncoders: [],
      },
      checkedAt: 1735689600000,
    });
    assert.equal(vm.status, "ok");
    assert.ok(vm.warning?.includes("mp4"));
    assert.ok(vm.warning?.includes("H.264"));
    assert.ok(vm.warning?.includes("音声エンコーダ"));
  });

  it("buildCheckViewModel は失敗結果をエラー表示用に整形する", () => {
    const vm = buildCheckViewModel({
      ok: false,
      summary: "ffprobe が指定されています",
      error: "ffprobe ではなく、ffmpeg 本体の実行ファイルを指定してください",
      path: "/opt/homebrew/bin/ffprobe",
      version: null,
      versionLine: null,
      capabilities: null,
      checkedAt: 1735689600000,
    });
    assert.equal(vm.status, "error");
    assert.equal(vm.badge, "エラー");
    assert.equal(vm.summary, "ffprobe が指定されています");
    assert.match(vm.error ?? "", /ffmpeg 本体/);
    assert.equal(vm.rows[0]?.label, "実行ファイル");
    assert.equal(vm.rows[0]?.value, "/opt/homebrew/bin/ffprobe");
  });

  it("matchFfmpegCheck / ffmpegStatusBadge は連携状態ごとの簡易マークを返す", () => {
    assert.equal(ffmpegStatusBadge("", null), null);

    const okCheck = {
      ok: true,
      summary: "FFmpeg を確認しました",
      error: null,
      path: "/opt/homebrew/bin/ffmpeg",
      version: "7.1.1",
      versionLine: "ffmpeg version 7.1.1",
      capabilities: null,
      checkedAt: 1735689600000,
    };
    assert.equal(matchFfmpegCheck("/opt/homebrew/bin/ffmpeg", okCheck), okCheck);
    assert.equal(matchFfmpegCheck("/other/ffmpeg", okCheck), null);

    const okBadge = ffmpegStatusBadge("/opt/homebrew/bin/ffmpeg", okCheck);
    assert.equal(okBadge?.status, "ok");
    assert.equal(okBadge?.label, "連携済み");
    assert.ok(okBadge?.title.includes("7.1.1"));

    const pendingBadge = ffmpegStatusBadge("/other/ffmpeg", okCheck);
    assert.equal(pendingBadge?.status, "pending");
    assert.equal(pendingBadge?.label, "未確認");

    const errBadge = ffmpegStatusBadge("/opt/homebrew/bin/ffprobe", {
      ...okCheck,
      ok: false,
      summary: "ffprobe が指定されています",
      path: "/opt/homebrew/bin/ffprobe",
    });
    assert.equal(errBadge?.status, "error");
    assert.equal(errBadge?.label, "エラー");
  });
});
