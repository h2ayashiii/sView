import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  DEFAULT_PLAYBACK_RATE,
  formatPlaybackRate,
  FRAME_STEP_S,
  isDefaultPlaybackRate,
  nextFrameTime,
  PLAYBACK_RATES,
  playbackRateMenuItem,
  stepPlaybackRate,
} from "../src/viewer/playback.js";

describe("playback", () => {
  it("formatPlaybackRate は整数を .0x、小数をそのまま x 付きで整形する", () => {
    assert.equal(formatPlaybackRate(0.25), "0.25x");
    assert.equal(formatPlaybackRate(0.5), "0.5x");
    assert.equal(formatPlaybackRate(1), "1.0x");
    assert.equal(formatPlaybackRate(1.5), "1.5x");
    assert.equal(formatPlaybackRate(2), "2.0x");
  });

  it("isDefaultPlaybackRate は 1.0x のみ true を返す", () => {
    assert.equal(isDefaultPlaybackRate(DEFAULT_PLAYBACK_RATE), true);
    assert.equal(isDefaultPlaybackRate(1.0001), true);
    assert.equal(isDefaultPlaybackRate(1.25), false);
    assert.equal(isDefaultPlaybackRate(0.75), false);
  });

  it("stepPlaybackRate はプリセットに沿って 1 段階ずつ変化し両端で止まる", () => {
    assert.equal(stepPlaybackRate(1, 1), 1.25);
    assert.equal(stepPlaybackRate(1, -1), 0.75);
    assert.equal(stepPlaybackRate(2, 1), 2);
    assert.equal(stepPlaybackRate(0.25, -1), 0.25);
    assert.equal(stepPlaybackRate(1.5, 0), 1.5);
    // プリセット外の値からも直近の次 / 前のプリセットへ移る
    assert.equal(stepPlaybackRate(1.1, 1), 1.25);
    assert.equal(stepPlaybackRate(1.1, -1), 1);
  });

  it("nextFrameTime は 1/30 秒単位で前後し、端では無駄なシークを起こさないよう null を返す", () => {
    const forward = nextFrameTime(10, 60, 1);
    assert.ok(forward !== null);
    assert.ok(Math.abs(forward - (10 + FRAME_STEP_S)) < 1e-9);

    const back = nextFrameTime(10, 60, -1);
    assert.ok(back !== null);
    assert.ok(Math.abs(back - (10 - FRAME_STEP_S)) < 1e-9);

    // 先頭付近から戻ると 0 秒で止まり、0 秒からは null を返す
    assert.equal(nextFrameTime(0.01, 60, -1), 0);
    assert.equal(nextFrameTime(0, 60, -1), null);

    // 末尾付近から進むと duration - 1ms で止まり（ended を踏まない）、それ以降は null を返す
    assert.equal(nextFrameTime(59.99, 60, 1), 59.999);
    assert.equal(nextFrameTime(59.999, 60, 1), null);
    assert.equal(nextFrameTime(60, 60, 1), null);
    // 再生終了位置（duration）から 1 コマ戻す操作は有効
    const fromEnded = nextFrameTime(60, 60, -1);
    assert.ok(fromEnded !== null);
    assert.ok(Math.abs(fromEnded - (60 - FRAME_STEP_S)) < 1e-9);

    assert.equal(nextFrameTime(0, Number.NaN, 1), null);
    assert.equal(nextFrameTime(0, 0, 1), null);
    assert.equal(nextFrameTime(10, 60, 0), null);
  });

  it("playbackRateMenuItem は全プリセットをラジオ項目で並べ、現在値にチェックを付ける", () => {
    let selected = null;
    const item = playbackRateMenuItem(1.5, (r) => {
      selected = r;
    });
    assert.equal(item.label, "再生速度");
    assert.equal(item.submenu.length, PLAYBACK_RATES.length);

    const standard = item.submenu.find((s) => s.label === "1.0x（標準）");
    assert.ok(standard);
    assert.equal(standard.radio, true);
    assert.equal(standard.checked, false);

    const active = item.submenu.find((s) => s.label === "1.5x");
    assert.ok(active);
    assert.equal(active.checked, true);

    standard.action();
    assert.equal(selected, 1);
  });
});
