import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  createVideoPreview,
  quantizePreviewTime,
  VIDEO_PREVIEW_DEBOUNCE_MS,
} from "../src/viewer/video-preview.js";

describe("quantizePreviewTime", () => {
  it("動画の長さに応じて 1〜5 秒刻みへ丸め、末尾直前を超えない", () => {
    assert.equal(VIDEO_PREVIEW_DEBOUNCE_MS, 200);
    assert.equal(quantizePreviewTime(0, 60), 0);
    assert.equal(quantizePreviewTime(-2, 60), 0);
    assert.equal(quantizePreviewTime(12.9, 60), 12);
    // 600 秒（10 分）→ 5 秒刻み
    assert.equal(quantizePreviewTime(14.8, 600), 10);
    assert.equal(quantizePreviewTime(600, 600), 595);
  });
});

describe("createVideoPreview", () => {
  it("デバウンス取得・キャッシュと cacheOnly の挙動", async () => {
    const calls = [];
    const revoked = [];
    let seq = 0;
    const preview = createVideoPreview({
      invoke(cmd, args) {
        calls.push([cmd, args]);
        return Promise.resolve(new Uint8Array([0xff, 0xd8, 0xff, 0xd9]));
      },
      isEnabled: () => true,
      debounceMs: 10,
      cacheMax: 2,
      createObjectURL: () => `blob:thumb-${++seq}`,
      revokeObjectURL: (url) => revoked.push(url),
    });

    const seen = [];
    preview.request({
      path: "/tmp/a.mp4",
      time: 5.4,
      duration: 60,
      onReady: (u) => seen.push(u),
    });
    // 同じ時刻バケット内で動いてもデバウンスをやり直さず、最新のコールバックへ通知する
    const latest = [];
    preview.request({
      path: "/tmp/a.mp4",
      time: 5.6,
      duration: 60,
      onReady: (u) => latest.push(u),
    });
    assert.deepEqual(seen, [null]);
    await new Promise((r) => setTimeout(r, 30));
    assert.deepEqual(calls, [["video_thumbnail", { path: "/tmp/a.mp4", time: 5 }]]);
    assert.deepEqual(latest, ["blob:thumb-1"]);

    // 同じバケットを cacheOnly で呼ぶと即座にキャッシュ URL が返る
    const cached = [];
    preview.request({
      path: "/tmp/a.mp4",
      time: 5.8,
      duration: 60,
      cacheOnly: true,
      onReady: (u) => cached.push(u),
    });
    assert.deepEqual(cached, ["blob:thumb-1"]);
    assert.equal(calls.length, 1);

    // 未キャッシュ時刻を cacheOnly で呼んでも FFmpeg は起動しない
    const missed = [];
    preview.request({
      path: "/tmp/a.mp4",
      time: 20,
      duration: 60,
      cacheOnly: true,
      onReady: (u) => missed.push(u),
    });
    assert.deepEqual(missed, [null]);
    assert.equal(calls.length, 1);

    // cacheMax: 2 を超えると最も古い URL が revoke される
    preview.request({ path: "/tmp/a.mp4", time: 10, duration: 60, onReady: () => {} });
    await new Promise((r) => setTimeout(r, 30));
    preview.request({ path: "/tmp/a.mp4", time: 20, duration: 60, onReady: () => {} });
    await new Promise((r) => setTimeout(r, 30));
    assert.deepEqual(revoked, ["blob:thumb-1"]);

    preview.clear();
    assert.equal(revoked.length, 3);
  });

  it("無効状態では FFmpeg を呼ばずに null を返す", () => {
    let called = false;
    const preview = createVideoPreview({
      invoke() {
        called = true;
        return Promise.resolve(new Uint8Array());
      },
      isEnabled: () => false,
    });
    const out = [];
    preview.request({
      path: "/tmp/a.mp4",
      time: 5,
      duration: 60,
      onReady: (u) => out.push(u),
    });
    assert.equal(called, false);
    assert.deepEqual(out, [null]);
  });

  it("clear() 後に完了した古い通信結果では ObjectURL を作らず破棄する", async () => {
    let resolveFetch = null;
    let created = 0;
    const preview = createVideoPreview({
      invoke() {
        return new Promise((resolve) => {
          resolveFetch = resolve;
        });
      },
      isEnabled: () => true,
      debounceMs: 5,
      createObjectURL: () => `blob:stale-${++created}`,
      revokeObjectURL: () => {},
    });

    const received = [];
    preview.request({
      path: "/tmp/a.mp4",
      time: 5,
      duration: 60,
      onReady: (u) => received.push(u),
    });
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(typeof resolveFetch, "function");

    preview.clear();
    resolveFetch(new Uint8Array([0xff, 0xd8, 0xff, 0xd9]));
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(created, 0);
    assert.deepEqual(received, [null]);
  });
});
