import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  formatInfoTime,
  INFO_TOGGLE_GUARD_MS,
  infoToText,
  shouldCloseInfoOnKey,
} from "../src/info-format.js";

describe("info-format", () => {
  it("日時の行は地域の時刻で書き、不正な値は空にする", () => {
    const ms = Date.UTC(2024, 4, 6, 7, 8, 9);
    assert.equal(formatInfoTime(ms, "en-US"), new Date(ms).toLocaleString("en-US"));
    assert.equal(formatInfoTime(Number.NaN), "");
  });

  it("コピー用のテキストは見出しごとに「名前: 値」を並べ、空の欄は飛ばす", () => {
    const ms = Date.UTC(2024, 0, 1);
    const text = infoToText(
      {
        name: "photo.jpg",
        kind: "image",
        sections: [
          {
            title: "ファイル",
            rows: [
              { label: "サイズ", value: "1.00 KB（1,024 バイト）" },
              { label: "更新日時", value: "2024-01-01 00:00:00 UTC", time: ms },
            ],
          },
          { title: "空", rows: [] },
          { title: "画像", rows: [{ label: "解像度", value: "640 × 480" }] },
        ],
      },
      "en-US"
    );
    assert.equal(
      text,
      [
        "photo.jpg",
        "",
        "【ファイル】",
        "サイズ: 1.00 KB（1,024 バイト）",
        `更新日時: ${new Date(ms).toLocaleString("en-US")}`,
        "",
        "【画像】",
        "解像度: 640 × 480",
        "",
      ].join("\n")
    );
  });

  it("情報ウィンドウを開いた直後の I やリピートでは閉じず、一定時間後の I と Esc で閉じる", () => {
    const openedAt = 1000;

    // 開いた直後の i / I は無視する
    for (const key of ["i", "I"]) {
      assert.equal(shouldCloseInfoOnKey({ key }, openedAt, openedAt), false);
      assert.equal(
        shouldCloseInfoOnKey({ key }, openedAt, openedAt + INFO_TOGGLE_GUARD_MS - 1),
        false
      );
      // 待ち時間を過ぎたら閉じる
      assert.equal(
        shouldCloseInfoOnKey({ key }, openedAt, openedAt + INFO_TOGGLE_GUARD_MS),
        true
      );
      // キーリピート・IME 変換中・修飾キー付きは無視する
      assert.equal(shouldCloseInfoOnKey({ key, repeat: true }, openedAt, openedAt + 1000), false);
      assert.equal(
        shouldCloseInfoOnKey({ key, isComposing: true }, openedAt, openedAt + 1000),
        false
      );
      assert.equal(shouldCloseInfoOnKey({ key, ctrlKey: true }, openedAt, openedAt + 1000), false);
      assert.equal(shouldCloseInfoOnKey({ key, metaKey: true }, openedAt, openedAt + 1000), false);
      assert.equal(shouldCloseInfoOnKey({ key, altKey: true }, openedAt, openedAt + 1000), false);
    }

    // Esc は開いた直後でも即閉じる（リピートや修飾キー付きは除く）
    assert.equal(shouldCloseInfoOnKey({ key: "Escape" }, openedAt, openedAt), true);
    assert.equal(shouldCloseInfoOnKey({ key: "Escape", repeat: true }, openedAt, openedAt), false);
    assert.equal(
      shouldCloseInfoOnKey({ key: "Escape", isComposing: true }, openedAt, openedAt),
      false
    );

    // 関係ないキーでは閉じない
    assert.equal(shouldCloseInfoOnKey({ key: "a" }, openedAt, openedAt + 1000), false);
  });
});
