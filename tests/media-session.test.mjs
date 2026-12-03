import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { createMediaSessionController, detectImageMime } from "../src/viewer/media-session.js";

class FakeMediaMetadata {
  constructor(init = {}) {
    this.title = init.title ?? "";
    this.artist = init.artist ?? "";
    this.album = init.album ?? "";
    this.artwork = init.artwork ?? [];
  }
}

function createFakeMediaSession({ unsupportedActions = [] } = {}) {
  const handlers = new Map();
  const positionStates = [];
  return {
    metadata: null,
    playbackState: "none",
    handlers,
    positionStates,
    setActionHandler(action, handler) {
      if (unsupportedActions.includes(action)) {
        throw new TypeError(`Unsupported action: ${action}`);
      }
      handlers.set(action, handler);
    },
    setPositionState(state) {
      positionStates.push(state ?? null);
    },
  };
}

describe("detectImageMime", () => {
  it("マジックバイトから主要な画像形式の MIME タイプを判定する", () => {
    assert.equal(detectImageMime(new Uint8Array([0xff, 0xd8, 0xff, 0xe0])), "image/jpeg");
    assert.equal(detectImageMime(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d])), "image/png");
    assert.equal(detectImageMime(new Uint8Array([0x47, 0x49, 0x46, 0x38, 0x39])), "image/gif");
    assert.equal(detectImageMime(new Uint8Array([0x42, 0x4d, 0x00, 0x00])), "image/bmp");
    assert.equal(
      detectImageMime(
        new Uint8Array([0x52, 0x49, 0x46, 0x46, 0, 0, 0, 0, 0x57, 0x45, 0x42, 0x50])
      ),
      "image/webp"
    );
    assert.equal(
      detectImageMime(
        new Uint8Array([0, 0, 0, 0x20, 0x66, 0x74, 0x79, 0x70, 0x61, 0x76, 0x69, 0x66])
      ),
      "image/avif"
    );
    assert.equal(
      detectImageMime(
        new Uint8Array([0, 0, 0, 0x20, 0x66, 0x74, 0x79, 0x70, 0x68, 0x65, 0x69, 0x63])
      ),
      "image/heic"
    );
  });

  it("不明なデータや短すぎるバイト列には空文字を返す", () => {
    assert.equal(detectImageMime(null), "");
    assert.equal(detectImageMime(new Uint8Array([0xff, 0xd8])), "");
    assert.equal(detectImageMime(new Uint8Array([1, 2, 3, 4])), "");
  });
});

describe("createMediaSessionController", () => {
  it("曲名・アーティスト・アルバム・アートワークを設定し、clearArtwork で画像だけ外せる", () => {
    const session = createFakeMediaSession();
    const ctrl = createMediaSessionController({
      mediaSession: session,
      MediaMetadataCtor: FakeMediaMetadata,
    });

    ctrl.updateMetadata({
      title: "Track 1",
      artist: "Artist A",
      album: "Album X",
      artworkSrc: "blob:cover",
      artworkType: "image/jpeg",
    });
    assert.deepEqual(
      { ...session.metadata },
      {
        title: "Track 1",
        artist: "Artist A",
        album: "Album X",
        artwork: [{ src: "blob:cover", type: "image/jpeg" }],
      }
    );

    ctrl.clearArtwork();
    assert.deepEqual(
      { ...session.metadata },
      {
        title: "Track 1",
        artist: "Artist A",
        album: "Album X",
        artwork: [],
      }
    );

    ctrl.updateMetadata({
      title: "Track 2",
      artworkSrc: "blob:unknown",
    });
    assert.deepEqual(session.metadata.artwork, [{ src: "blob:unknown" }]);
  });

  it("前後のトラック有無に応じてハンドラを登録・無効化し、各操作をコールバックへ伝える", () => {
    const session = createFakeMediaSession();
    const calls = [];
    const ctrl = createMediaSessionController({
      mediaSession: session,
      MediaMetadataCtor: FakeMediaMetadata,
      seekStep: 5,
      onPlay: () => calls.push(["play"]),
      onPause: () => calls.push(["pause"]),
      onStop: () => calls.push(["stop"]),
      onPrev: () => calls.push(["prev"]),
      onNext: () => calls.push(["next"]),
      onSeekBy: (s) => calls.push(["seekBy", s]),
      onSeekTo: (t) => calls.push(["seekTo", t]),
    });

    ctrl.updateActions({ active: true, canPrev: false, canNext: true });
    assert.equal(session.handlers.get("previoustrack"), null);
    assert.equal(typeof session.handlers.get("nexttrack"), "function");

    session.handlers.get("play")();
    session.handlers.get("pause")();
    session.handlers.get("stop")();
    session.handlers.get("nexttrack")();
    session.handlers.get("seekbackward")({});
    session.handlers.get("seekforward")({ seekOffset: 10 });
    session.handlers.get("seekto")({ seekTime: 42.5 });
    session.handlers.get("seekto")({ seekTime: Number.NaN });

    assert.deepEqual(calls, [
      ["play"],
      ["pause"],
      ["stop"],
      ["next"],
      ["seekBy", -5],
      ["seekBy", 10],
      ["seekTo", 42.5],
    ]);

    ctrl.updateActions({ active: true, canPrev: true, canNext: false });
    assert.equal(typeof session.handlers.get("previoustrack"), "function");
    assert.equal(session.handlers.get("nexttrack"), null);
    session.handlers.get("previoustrack")();
    assert.deepEqual(calls.at(-1), ["prev"]);
  });

  it("未対応のアクションが例外を投げても残りのハンドラ登録を続ける", () => {
    const session = createFakeMediaSession({ unsupportedActions: ["stop", "seekto"] });
    const ctrl = createMediaSessionController({
      mediaSession: session,
      MediaMetadataCtor: FakeMediaMetadata,
    });

    assert.doesNotThrow(() => {
      ctrl.updateActions({ active: true, canPrev: true, canNext: true });
    });
    assert.equal(typeof session.handlers.get("play"), "function");
    assert.equal(typeof session.handlers.get("nexttrack"), "function");
    assert.equal(session.handlers.has("stop"), false);
  });

  it("再生状態と再生位置を反映し、範囲外や未確定の長さは安全に扱う", () => {
    const session = createFakeMediaSession();
    const ctrl = createMediaSessionController({
      mediaSession: session,
      MediaMetadataCtor: FakeMediaMetadata,
    });

    ctrl.updatePlaybackState({
      active: true,
      paused: false,
      duration: 120,
      currentTime: 30,
      playbackRate: 1,
    });
    assert.equal(session.playbackState, "playing");
    assert.deepEqual(session.positionStates.at(-1), {
      duration: 120,
      playbackRate: 1,
      position: 30,
    });

    ctrl.updatePlaybackState({
      active: true,
      paused: true,
      duration: 120,
      currentTime: 999,
      playbackRate: 0,
    });
    assert.equal(session.playbackState, "paused");
    assert.deepEqual(session.positionStates.at(-1), {
      duration: 120,
      playbackRate: 1,
      position: 120,
    });

    ctrl.updatePlaybackState({
      active: true,
      paused: true,
      duration: Number.NaN,
      currentTime: 0,
    });
    assert.equal(session.positionStates.at(-1), null);
  });

  it("clear でメタデータ・再生状態・位置・すべてのハンドラを解放する", () => {
    const session = createFakeMediaSession();
    const ctrl = createMediaSessionController({
      mediaSession: session,
      MediaMetadataCtor: FakeMediaMetadata,
    });

    ctrl.updateMetadata({ title: "Song" });
    ctrl.updateActions({ active: true, canPrev: true, canNext: true });
    ctrl.updatePlaybackState({ active: true, paused: false, duration: 60, currentTime: 10 });

    ctrl.clear();
    assert.equal(session.metadata, null);
    assert.equal(session.playbackState, "none");
    assert.equal(session.positionStates.at(-1), null);
    for (const handler of session.handlers.values()) {
      assert.equal(handler, null);
    }
  });

  it("mediaSession が無い環境でも例外を投げない", () => {
    const ctrl = createMediaSessionController({ mediaSession: null, MediaMetadataCtor: null });
    assert.doesNotThrow(() => {
      ctrl.updateMetadata({ title: "Song" });
      ctrl.clearArtwork();
      ctrl.updateActions({ active: true, canPrev: true, canNext: true });
      ctrl.updatePlaybackState({ active: true, paused: false, duration: 60, currentTime: 10 });
      ctrl.clear();
    });
  });
});
