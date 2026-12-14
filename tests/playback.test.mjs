import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  createVideoSeeker,
  DEFAULT_PLAYBACK_RATE,
  FRAME_STEP_S,
  formatPlaybackRate,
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

function makeFakeVideo(currentTime = 10, duration = 60) {
  let time = currentTime;
  const writes = [];
  return {
    duration,
    seeking: false,
    writes,
    get currentTime() {
      return time;
    },
    set currentTime(v) {
      time = v;
      writes.push(v);
      this.seeking = true;
    },
    finishSeek() {
      this.seeking = false;
    },
  };
}

describe("createVideoSeeker", () => {
  it("コマ戻し・コマ送り連打時は seeking 中に割り込まず seeked でまとめて 1 回シークする", () => {
    const video = makeFakeVideo(10, 60);
    let paused = true;
    const seeker = createVideoSeeker({
      video,
      canStepFrame: () => paused,
      canSeek: () => true,
    });

    // 1 回目は即座に currentTime へ反映される
    assert.equal(seeker.stepFrame(-1, false), true);
    assert.equal(video.writes.length, 1);
    assert.ok(Math.abs(video.currentTime - (10 - FRAME_STEP_S)) < 1e-9);

    // seeking 中の連打（repeat=false）はデコードを中断せず予約にまとめる
    assert.equal(seeker.stepFrame(-1, false), true);
    assert.equal(seeker.stepFrame(-1, false), true);
    assert.equal(video.writes.length, 1);

    // seeking 中の押しっぱなし（repeat=true）は間引く
    assert.equal(seeker.stepFrame(-1, true), false);
    assert.equal(video.writes.length, 1);

    // seeked 完了で溜まった 2 コマ分を 1 回のシークで反映する
    video.finishSeek();
    assert.equal(seeker.onSeeked(), true);
    assert.equal(video.writes.length, 2);
    assert.ok(Math.abs(video.currentTime - (10 - 3 * FRAME_STEP_S)) < 1e-9);

    // 次の seeked では追加シークしない
    video.finishSeek();
    assert.equal(seeker.onSeeked(), false);
    assert.equal(video.writes.length, 2);

    // 再生再開で未処理のコマ送り予約は破棄される
    assert.equal(seeker.stepFrame(-1, false), true);
    assert.equal(seeker.stepFrame(-1, false), true);
    paused = false;
    seeker.clearPendingFrameSteps();
    video.finishSeek();
    assert.equal(seeker.onSeeked(), false);
  });

  it("連打中に逆方向キーで相殺された場合は余分なシークを発行しない", () => {
    const video = makeFakeVideo(10, 60);
    const seeker = createVideoSeeker({
      video,
      canStepFrame: () => true,
      canSeek: () => true,
    });

    seeker.stepFrame(-1, false);
    seeker.stepFrame(-1, false);
    seeker.stepFrame(1, false);
    assert.equal(video.writes.length, 1);

    video.finishSeek();
    assert.equal(seeker.onSeeked(), false);
    assert.equal(video.writes.length, 1);
  });

  it("相対シーク連打は seeking 中に目標時刻を合算し、押しっぱなしは間引く", () => {
    const video = makeFakeVideo(10, 60);
    const seeker = createVideoSeeker({
      video,
      canStepFrame: () => true,
      canSeek: () => true,
    });

    assert.equal(seeker.seekBy(5, false), 15);
    assert.equal(video.writes.length, 1);

    // 押しっぱなしはデコード完了まで間引く
    assert.equal(seeker.seekBy(5, true), null);
    assert.equal(seeker.pendingTime(), null);

    // 連打・ホイール連続入力は目標時刻を積み上げて seeked 時に 1 回で追従する
    assert.equal(seeker.seekBy(5, false), 20);
    assert.equal(seeker.seekBy(5, false), 25);
    assert.equal(seeker.pendingTime(), 25);
    assert.equal(video.writes.length, 1);

    video.finishSeek();
    assert.equal(seeker.onSeeked(), true);
    assert.equal(video.writes.length, 2);
    assert.equal(video.currentTime, 25);
    assert.equal(seeker.pendingTime(), null);

    // 端（0 秒）でさらに戻しても同値シークは発行しない
    video.finishSeek();
    video.currentTime = 0;
    video.finishSeek();
    const before = video.writes.length;
    assert.equal(seeker.seekBy(-5, false), 0);
    assert.equal(video.writes.length, before);
  });

  it("シークバーのドラッグ中は最新の目標位置だけを保持して seeked 時に反映する", () => {
    const video = makeFakeVideo(0, 100);
    const seeker = createVideoSeeker({
      video,
      canStepFrame: () => true,
      canSeek: () => true,
    });

    assert.equal(seeker.seekTo(20), 20);
    assert.equal(video.writes.length, 1);

    // ドラッグ中の連続 input はデコードを中断せず最後の値で上書きする
    assert.equal(seeker.seekTo(35), 35);
    assert.equal(seeker.seekTo(50), 50);
    assert.equal(seeker.seekTo(120), 100);
    assert.equal(seeker.pendingTime(), 100);
    assert.equal(video.writes.length, 1);

    video.finishSeek();
    assert.equal(seeker.onSeeked(), true);
    assert.equal(video.writes.length, 2);
    assert.equal(video.currentTime, 100);

    // reset で保留中のシークを破棄する
    seeker.seekTo(10);
    assert.equal(seeker.pendingTime(), 10);
    seeker.reset();
    assert.equal(seeker.pendingTime(), null);
    video.finishSeek();
    assert.equal(seeker.onSeeked(), false);
  });
});
