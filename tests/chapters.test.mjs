import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  chapterAtTime,
  chapterMarkerRatios,
  chapterMenuItem,
  formatSeekTipText,
} from "../src/viewer/chapters.js";

const SAMPLE = [
  { start: 0, end: 90, title: "オープニング" },
  { start: 90, end: 300, title: "本編" },
  { start: 300, end: 360, title: "" },
];

describe("chapters", () => {
  it("chapterAtTime が現在位置のチャプターを返す", () => {
    assert.equal(chapterAtTime([], 10), -1);
    assert.equal(chapterAtTime(SAMPLE, 0), 0);
    assert.equal(chapterAtTime(SAMPLE, 89.9), 0);
    assert.equal(chapterAtTime(SAMPLE, 90), 1);
    assert.equal(chapterAtTime(SAMPLE, 310), 2);
  });

  it("chapterMarkerRatios が先頭・末尾を除く境界比率を返す", () => {
    const ratios = chapterMarkerRatios(SAMPLE, 360);
    assert.equal(ratios.length, 2);
    assert.ok(Math.abs(ratios[0] - 90 / 360) < 1e-6);
    assert.ok(Math.abs(ratios[1] - 300 / 360) < 1e-6);
  });

  it("formatSeekTipText がチャプタータイトルがあれば時刻に添える", () => {
    assert.equal(formatSeekTipText(95, SAMPLE), "1:35 · 本編");
    assert.equal(formatSeekTipText(305, SAMPLE), "5:05");
    assert.equal(formatSeekTipText(10, []), "0:10");
  });

  it("chapterMenuItem が現在チャプターにチェックを付けてメニューを生成する", () => {
    const empty = chapterMenuItem([], 0, () => {});
    assert.equal(empty.disabled, true);
    assert.deepEqual(empty.submenu, []);

    const jumped = [];
    const menu = chapterMenuItem(SAMPLE, 100, (t) => jumped.push(t));
    assert.equal(menu.disabled, false);
    assert.equal(menu.submenu.length, 3);
    assert.equal(menu.submenu[1].checked, true);
    assert.equal(menu.submenu[2].label, "5:00  チャプター 3");
    menu.submenu[0].action();
    assert.deepEqual(jumped, [0]);
  });
});
