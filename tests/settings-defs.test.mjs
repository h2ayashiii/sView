import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  mergeSettingsEvent,
  normalizeSettings,
  SETTINGS_DEFAULTS,
  SETTINGS_SECTIONS,
  SETTINGS_TABS,
} from "../src/settings-defs.js";

describe("settings-defs", () => {
  it("SETTINGS_DEFAULTS には default の無い項目（action / associations）が入らない", () => {
    for (const [key, value] of Object.entries(SETTINGS_DEFAULTS)) {
      assert.notEqual(value, undefined, `${key} が undefined になっています`);
    }
    const actionKeys = SETTINGS_SECTIONS.flatMap((s) =>
      s.items.filter((i) => !("default" in i)).map((i) => i.key)
    );
    assert.ok(actionKeys.length > 0);
    for (const key of actionKeys) {
      assert.equal(key in SETTINGS_DEFAULTS, false, `${key} は既定値に含めない`);
    }
  });

  it("すべてのセクションの tab が SETTINGS_TABS に存在する", () => {
    const tabIds = new Set(SETTINGS_TABS.map((t) => t.id));
    for (const section of SETTINGS_SECTIONS) {
      assert.ok(tabIds.has(section.tab), `未知のタブ: ${section.tab}`);
    }
  });

  it("null / undefined / 空オブジェクトでも既定値で補完される", () => {
    assert.deepEqual(normalizeSettings(null), SETTINGS_DEFAULTS);
    assert.deepEqual(normalizeSettings(undefined), SETTINGS_DEFAULTS);
    assert.deepEqual(normalizeSettings({}), SETTINGS_DEFAULTS);
  });

  it("廃止キー（OBSOLETE_KEYS）は読み捨てられる", () => {
    const result = normalizeSettings({
      showNavButtons: true,
      roundedCorners: false,
      wrapAround: true,
      sideButtons: false,
      windowPerKind: true,
    });
    for (const key of [
      "showNavButtons",
      "roundedCorners",
      "wrapAround",
      "sideButtons",
      "windowPerKind",
    ]) {
      assert.equal(key in result, false, `${key} が残っています`);
    }
  });

  it("古い videoLoop は videoEnd が無いときだけ引き継がれる", () => {
    assert.equal(normalizeSettings({ videoLoop: true }).videoEnd, "repeat");
    assert.equal(normalizeSettings({ videoLoop: false }).videoEnd, "stop");
    assert.equal(normalizeSettings({ videoLoop: true, videoEnd: "next" }).videoEnd, "next");
    assert.equal("videoLoop" in normalizeSettings({ videoLoop: true }), false);
  });

  it("古い videoVolume は audioVolume が無いときだけ引き継がれる", () => {
    assert.equal(normalizeSettings({ videoVolume: 0.4 }).audioVolume, 0.4);
    assert.equal(normalizeSettings({ videoVolume: 0.4, audioVolume: 0.8 }).audioVolume, 0.8);
  });

  it("古い videoMuted は audioMuted が無いときだけ引き継がれる", () => {
    assert.equal(normalizeSettings({ videoMuted: true }).audioMuted, true);
    assert.equal(normalizeSettings({ videoMuted: true, audioMuted: false }).audioMuted, false);
  });

  it("古い windowSizeMode の値（fixed / flexible）を読み替える", () => {
    assert.equal(normalizeSettings({ windowSizeMode: "fixed" }).windowSizeMode, "free");
    assert.equal(normalizeSettings({ windowSizeMode: "flexible" }).windowSizeMode, "image");
  });

  it("LEGACY_VALUES の参照でプロトタイプ継承プロパティを誤変換しない", () => {
    const result = normalizeSettings({ windowSizeMode: "constructor" });
    assert.equal(result.windowSizeMode, "constructor");
  });

  it("全般タブの「操作」と「その他」の間に「機能」があり FFmpeg 連携が入る", () => {
    const general = SETTINGS_SECTIONS.filter((s) => s.tab === "general");
    const ids = general.map((s) => s.id);
    const inputIdx = ids.indexOf("input");
    const featuresIdx = ids.indexOf("features");
    const otherIdx = ids.indexOf("other");
    assert.ok(inputIdx >= 0 && featuresIdx >= 0 && otherIdx >= 0);
    assert.equal(featuresIdx, inputIdx + 1);
    assert.equal(otherIdx, featuresIdx + 1);
    const features = general[featuresIdx];
    assert.equal(features.label, "機能");
    const item = features.items.find((i) => i.key === "openFfmpeg");
    assert.ok(item);
    assert.equal(item.type, "action");
    assert.equal(item.action, "openFfmpeg");
  });

  it("ffmpegPath / ffmpegCheck と videoSeekPreview の既定値を確認する", () => {
    assert.equal(SETTINGS_DEFAULTS.ffmpegPath, "");
    assert.equal(SETTINGS_DEFAULTS.ffmpegCheck, null);
    assert.equal(SETTINGS_DEFAULTS.videoSeekPreview, true);
    assert.equal(
      normalizeSettings({ ffmpegPath: "/opt/homebrew/bin/ffmpeg" }).ffmpegPath,
      "/opt/homebrew/bin/ffmpeg"
    );
    assert.equal(normalizeSettings({ videoSeekPreview: false }).videoSeekPreview, false);
  });

  it("範囲設定と音量は有効な範囲にクランプされ、NaN は既定値に戻る", () => {
    const out = normalizeSettings({
      wheelSensitivity: 99,
      backgroundOpacity: 5,
      videoVolume: 150,
      audioVolume: -10,
    });
    assert.equal(out.wheelSensitivity, 10);
    assert.equal(out.backgroundOpacity, 20);
    assert.equal(out.videoVolume, 100);
    assert.equal(out.audioVolume, 0);

    const bad = normalizeSettings({
      wheelSensitivity: "abc",
      backgroundOpacity: NaN,
      videoVolume: Infinity,
    });
    assert.equal(bad.wheelSensitivity, SETTINGS_DEFAULTS.wheelSensitivity);
    assert.equal(bad.backgroundOpacity, SETTINGS_DEFAULTS.backgroundOpacity);
    assert.equal(bad.videoVolume, SETTINGS_DEFAULTS.videoVolume);
  });

  it("mergeSettingsEvent は差分マージ・自分の source 無視・旧形式互換を処理する", () => {
    const base = { ...SETTINGS_DEFAULTS, videoVolume: 60, showFilename: true };
    // 同じ送信元なら null
    assert.equal(
      mergeSettingsEvent(base, { source: "main", changes: { showFilename: false } }, "main"),
      null
    );
    // 別送信元の差分は既存項目を保持してマージ
    const merged = mergeSettingsEvent(
      base,
      { source: "settings", changes: { showFilename: false, wheelSensitivity: 99 } },
      "main"
    );
    assert.equal(merged.videoVolume, 60);
    assert.equal(merged.showFilename, false);
    assert.equal(merged.wheelSensitivity, 10);
    // 旧形式（設定全体オブジェクト）もマージ可能
    const legacy = mergeSettingsEvent(base, { backgroundOpacity: 80 }, "main");
    assert.equal(legacy.videoVolume, 60);
    assert.equal(legacy.backgroundOpacity, 80);
  });
});
