import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MkvPlayer, unpackDual } from "../src/mkv-player.js";

function makeRanges(pairs) {
  return {
    length: pairs.length,
    start(i) {
      return pairs[i][0];
    },
    end(i) {
      return pairs[i][1];
    },
  };
}

function makeFakeSourceBuffer() {
  const listeners = new Map();
  const appended = [];
  const removed = [];
  const emit = (type) => {
    for (const fn of [...(listeners.get(type) ?? [])]) fn();
  };
  return {
    buffered: makeRanges([]),
    updating: false,
    appended,
    removed,
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    appendBuffer(data) {
      appended.push(Array.from(data));
      queueMicrotask(() => emit("updateend"));
    },
    remove(start, end) {
      removed.push([start, end]);
      queueMicrotask(() => emit("updateend"));
    },
  };
}

describe("MkvPlayer", () => {
  it("nudgeGap が自ら進めた currentTime の seeking イベントで seekTarget を立てない", () => {
    const video = { currentTime: 50.0 };
    const player = new MkvPlayer(video, "/tmp/sample.mp4");
    player.sourceBuffer = {
      buffered: makeRanges([[50.025, 51.067]]),
    };
    player.afterReset = true;

    player.nudgeGap(false);
    assert.ok(Math.abs(video.currentTime - 50.026) < 1e-6);
    assert.equal(player.afterReset, false);

    // WebKit が currentTime 代入に対して非同期で発火する seeking イベントを模倣
    player.onSeeking();
    assert.equal(player.seekTarget, null);

    // その後にユーザーが別位置へシークした場合は通常どおり seekTarget に記録される
    video.currentTime = 80.0;
    player.onSeeking();
    assert.equal(player.seekTarget, 80.0);
  });

  it("waiting 時に範囲末尾の微小な隙間があれば次の範囲へ飛び越す", () => {
    const video = { currentTime: 51.015 };
    const player = new MkvPlayer(video, "/tmp/sample.mp4");
    player.sourceBuffer = {
      buffered: makeRanges([
        [50.0, 51.04],
        [51.08, 52.1],
      ]),
    };

    // 通常の append 直後（stalled=false）ではジャンプしない
    player.nudgeGap(false);
    assert.equal(video.currentTime, 51.015);

    // waiting 発火時（stalled=true）には次の範囲の先頭へ進める
    player.nudgeGap(true);
    assert.ok(Math.abs(video.currentTime - 51.081) < 1e-6);
    player.onSeeking();
    assert.equal(player.seekTarget, null);
  });

  it("canContinueFromBuffer は変換モードで 1 秒以内の先送りだけ継続扱いにする", () => {
    const video = { currentTime: 10.0 };
    const player = new MkvPlayer(video, "/tmp/sample.mp4");
    player.info = { transcoded: true };
    player.sourceBuffer = {
      buffered: makeRanges([[9.5, 11.0]]),
    };

    assert.equal(player.canContinueFromBuffer(10.5), true);
    assert.equal(player.canContinueFromBuffer(11.8), true);
    assert.equal(player.canContinueFromBuffer(12.5), false);
    assert.equal(player.canContinueFromBuffer(3.0), false);
  });

  it("mkv_read 実行中にバッファ外へシークしたら mkv_cancel_read で中断し整合性を保つ", () => {
    const canceled = [];
    globalThis.window = /** @type {any} */ ({
      __TAURI__: {
        core: {
          invoke(cmd, args) {
            if (cmd === "mkv_cancel_read") canceled.push(args.id);
            return Promise.resolve();
          },
        },
      },
    });
    try {
      const video = { currentTime: 40.0 };
      const player = new MkvPlayer(video, "/tmp/sample.mp4");
      player.id = 7;
      player.info = { transcoded: true };
      player.reading = true;
      player.sourceBuffer = {
        buffered: makeRanges([[0.0, 3.0]]),
      };

      player.onSeeking();
      assert.deepEqual(canceled, [7]);
      assert.equal(player.readCanceled, true);
      // 中断した後は Rust 側のデコード位置が途中になるため、元のバッファ内へ戻っても再シークさせる
      assert.equal(player.canContinueFromBuffer(1.5), false);
    } finally {
      delete globalThis.window;
    }
  });

  it("先頭フレームが 0 秒より少し後ろにある短い動画のループ時に再変換せず先頭へ進める", async () => {
    const video = { currentTime: 0.0 };
    const player = new MkvPlayer(video, "/tmp/sample.mp4");
    player.info = { transcoded: true };
    player.eof = true;
    player.sourceBuffer = {
      buffered: makeRanges([[0.033, 5.0]]),
    };

    assert.equal(player.canContinueFromBuffer(0.0), true);
    await player.seek(0.0);
    assert.ok(Math.abs(video.currentTime - 0.034) < 1e-6);
  });

  it("Opus 音声は audio/webm で判定し、分離パックを映像・音声それぞれの SourceBuffer に投入・削除する", async () => {
    assert.equal(MkvPlayer.audioMime("opus"), 'audio/webm; codecs="opus"');
    assert.equal(MkvPlayer.audioMime("mp4a.40.2"), null);

    const probed = [];
    const origMS = globalThis.MediaSource;
    globalThis.MediaSource = /** @type {any} */ ({
      isTypeSupported(mime) {
        probed.push(mime);
        return (
          mime === 'audio/webm; codecs="opus"' ||
          mime === 'video/mp4; codecs="avc1.64001F,mp4a.40.2"'
        );
      },
    });
    try {
      const video = { currentTime: 0.0 };
      const player = new MkvPlayer(video, "/tmp/sample.webm");
      player.info = {
        videoCodec: "avc1.64001F",
        audioCodec: "opus",
        separateAudio: true,
      };
      assert.equal(player.audioPlayable({ codecString: "opus" }), true);
      assert.equal(player.audioPlayable({ codecString: "mp4a.40.2" }), true);
      assert.equal(player.audioPlayable({ codecString: null }), false);
      assert.deepEqual(probed, [
        'audio/webm; codecs="opus"',
        'video/mp4; codecs="avc1.64001F,mp4a.40.2"',
      ]);

      // [video_len=3][1,2,3][4,5] の分離パックを展開して 2 本の SourceBuffer へ振り分ける
      const packed = new Uint8Array([0, 0, 0, 3, 1, 2, 3, 4, 5]);
      const [v, a] = unpackDual(packed);
      assert.deepEqual(Array.from(v), [1, 2, 3]);
      assert.deepEqual(Array.from(a), [4, 5]);

      const vBuf = makeFakeSourceBuffer();
      const aBuf = makeFakeSourceBuffer();
      player.sourceBuffer = vBuf;
      player.audioBuffer = aBuf;

      await player.appendWithRoom(packed);
      assert.deepEqual(vBuf.appended, [[1, 2, 3]]);
      assert.deepEqual(aBuf.appended, [[4, 5]]);

      vBuf.buffered = makeRanges([[0, 5]]);
      aBuf.buffered = makeRanges([[0, 5]]);
      await player.remove(0, Infinity);
      assert.deepEqual(vBuf.removed, [[0, 5]]);
      assert.deepEqual(aBuf.removed, [[0, 5]]);
    } finally {
      if (origMS === undefined) delete globalThis.MediaSource;
      else globalThis.MediaSource = origMS;
    }
  });

  it("分離音声モードでシーク直後に音声だけ数 ms 後ろから始まるとき共通区間の頭へ進める", () => {
    const video = { currentTime: 5.0 };
    const player = new MkvPlayer(video, "/tmp/sample.webm");
    player.info = { separateAudio: true };
    player.afterReset = true;
    player.sourceBuffer = { buffered: makeRanges([[5.0, 10.0]]) };
    player.audioBuffer = { buffered: makeRanges([[5.013, 10.0]]) };

    // 映像だけ見れば 5.0 はバッファ内だが、音声が 5.013 からなので 5.014 へ進めて停止を防ぐ
    player.nudgeGap(false);
    assert.ok(Math.abs(video.currentTime - 5.014) < 1e-6);

    // 映像が既に 0 秒からあるのに無音イントロで音声が 15 秒後から始まる場合は大ジャンプしない
    video.currentTime = 2.0;
    player.afterReset = true;
    player.sourceBuffer = { buffered: makeRanges([[0.0, 30.0]]) };
    player.audioBuffer = { buffered: makeRanges([[15.0, 30.0]]) };
    player.nudgeGap(false);
    assert.equal(video.currentTime, 2.0);
  });

  it("途中区間の先頭から 1 コマ戻したとき前へ押し戻さず再シークし、変換モードは少し手前から変換する", async () => {
    const seeks = [];
    globalThis.window = /** @type {any} */ ({
      __TAURI__: {
        core: {
          invoke(cmd, args) {
            if (cmd === "mkv_seek") seeks.push(args.time);
            return Promise.resolve(args.time);
          },
        },
      },
    });
    try {
      const video = { currentTime: 49.97 };
      const player = new MkvPlayer(video, "/tmp/sample.mp4");
      player.id = 3;
      player.info = { transcoded: true };
      const vBuf = makeFakeSourceBuffer();
      vBuf.buffered = makeRanges([[50.0, 52.0]]);
      player.sourceBuffer = vBuf;

      // 50.0 秒始まりのバッファに対して 49.97 秒（約 1 コマ手前）は未バッファ扱いになる
      assert.equal(player.canContinueFromBuffer(49.97), false);
      await player.seek(49.97);
      // 50.001 秒へ押し戻されず、0.15 秒手前（49.82 秒）へシークして直前の数コマをまとめて確保する
      assert.equal(video.currentTime, 49.97);
      assert.equal(seeks.length, 1);
      assert.ok(Math.abs(seeks[0] - 49.82) < 1e-6);
    } finally {
      delete globalThis.window;
    }
  });

  it("useFfmpeg: true のときは mkv_open ではなく ffmpeg_open を呼んで開く", async () => {
    const calls = [];
    const prevMediaSource = globalThis.MediaSource;
    globalThis.MediaSource = /** @type {any} */ ({
      isTypeSupported: () => true,
    });
    globalThis.window = /** @type {any} */ ({
      __TAURI__: {
        core: {
          invoke(cmd, args) {
            calls.push([cmd, args]);
            if (cmd === "ffmpeg_open") {
              return Promise.resolve({
                id: 9,
                videoCodec: "avc1.4D401F",
                audioCodec: "mp4a.40.2",
                separateAudio: false,
                duration: 120,
                audioTracks: [
                  {
                    name: "日本語",
                    language: "jpn",
                    codec: "AC3",
                    codecString: "mp4a.40.2",
                    default: true,
                  },
                ],
                audio: 0,
                transcoded: true,
                canTranscode: false,
              });
            }
            return Promise.resolve();
          },
        },
      },
    });
    try {
      const player = new MkvPlayer({}, "/tmp/sample.mkv", { useFfmpeg: true });
      await player.open(null);
      assert.equal(calls.length, 1);
      assert.equal(calls[0][0], "ffmpeg_open");
      assert.deepEqual(calls[0][1], { path: "/tmp/sample.mkv", audio: null, videoCopy: false });
      assert.equal(player.id, 9);
      assert.equal(player.info.transcoded, true);
      assert.equal(player.aheadSeconds(), 6);
      assert.equal(player.audioTracks.length, 1);
      assert.equal(player.audioTracks[0].disabled, false);
    } finally {
      delete globalThis.window;
      if (prevMediaSource === undefined) delete globalThis.MediaSource;
      else globalThis.MediaSource = prevMediaSource;
    }
  });

  it("canFfmpegAudio 時は非対応音声を救済し選択可にする", async () => {
    const prevMediaSource = globalThis.MediaSource;
    globalThis.MediaSource = /** @type {any} */ ({
      isTypeSupported: (mime) => mime === 'video/mp4; codecs="avc1.64001F"',
    });
    const fallbacks = [];
    globalThis.window = /** @type {any} */ ({
      __TAURI__: {
        core: {
          invoke(cmd) {
            if (cmd === "mkv_open") {
              return Promise.resolve({
                id: 11,
                videoCodec: "avc1.64001F",
                audioCodec: null,
                separateAudio: false,
                duration: 60,
                audioTracks: [
                  {
                    name: "日本語",
                    language: "jpn",
                    codec: "AC3",
                    codecString: null,
                    default: true,
                  },
                ],
                audio: 0,
                transcoded: false,
                canTranscode: false,
              });
            }
            return Promise.resolve();
          },
        },
      },
    });
    try {
      const player = new MkvPlayer({}, "/tmp/sample.mkv", {
        canFfmpegAudio: true,
        onAudioFallback: (idx) => {
          fallbacks.push(idx);
          return true;
        },
      });
      await player.open(null);
      assert.deepEqual(fallbacks, [0]);
      assert.equal(player.audioTracks[0].disabled, false);
      assert.equal(player.audioTracks[0].needsFfmpeg, true);
    } finally {
      delete globalThis.window;
      if (prevMediaSource === undefined) delete globalThis.MediaSource;
      else globalThis.MediaSource = prevMediaSource;
    }
  });

  it("EOF 後は timeupdate 相当の onEvent で不要な起床を行わず、waitOnly の idle は通知で起きる", async () => {
    const player = new MkvPlayer({ currentTime: 10, paused: true }, "/tmp/sample.mkv");
    player.eof = true;

    let woke = false;
    const waiting = player.idle(true).then(() => {
      woke = true;
    });

    // EOF 後に seekTarget が無ければ onEvent では起きない
    player.onEvent();
    await Promise.resolve();
    assert.equal(woke, false);

    // シークや destroy の通知では即座に起きる
    player.notify();
    await waiting;
    assert.equal(woke, true);
  });
});
