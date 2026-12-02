import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { createSeekPreview, previewEntries } from "../src/viewer/seek-preview.js";

function withMockBlobUrls(fn) {
  const origCreate = URL.createObjectURL;
  const origRevoke = URL.revokeObjectURL;
  let seq = 0;
  const revoked = [];
  URL.createObjectURL = () => `blob:mock-${++seq}`;
  URL.revokeObjectURL = (url) => revoked.push(url);
  return Promise.resolve()
    .then(() => fn({ revoked, nextThumb: () => `blob:thumb-${++seq}` }))
    .finally(() => {
      URL.createObjectURL = origCreate;
      URL.revokeObjectURL = origRevoke;
    });
}

function wait(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

describe("previewEntries", () => {
  const pages = ["01.jpg", "02.jpg", "03.jpg"];

  it("1 ページ表示では対象エントリ 1 件を返す", () => {
    assert.deepEqual(previewEntries(pages, 1, false, "left"), ["02.jpg"]);
    assert.deepEqual(previewEntries(pages, 1, false, "right"), ["02.jpg"]);
  });

  it("本モードでは綴じ方（左開き / 右開き）に合わせて見開き順を返す", () => {
    assert.deepEqual(previewEntries(pages, 0, true, "left"), ["01.jpg", "02.jpg"]);
    assert.deepEqual(previewEntries(pages, 0, true, "right"), ["02.jpg", "01.jpg"]);
    // 末尾が 1 枚だけのときは 1 枚だけ返す
    assert.deepEqual(previewEntries(pages, 2, true, "right"), ["03.jpg"]);
  });

  it("範囲外のインデックスでは空配列を返す", () => {
    assert.deepEqual(previewEntries(pages, -1, false, "left"), []);
    assert.deepEqual(previewEntries(pages, 3, true, "left"), []);
  });
});

describe("createSeekPreview", () => {
  it("通常ファイルは convertFileSrc を返し、一度見たページや表示中のページは待たずに返す", async () => {
    const preview = createSeekPreview({
      invoke: async () => {
        throw new Error("should not be called");
      },
      convertFileSrc: (p) => `asset://${p}`,
      getArchivePath: () => null,
      peekBlobUrl: () => null,
      getShownEntries: () => ["/img/01.png"],
      debounceMs: 25,
    });

    // 表示中のページは isReady で即座に返る
    assert.equal(preview.isReady(["/img/01.png"]), true);
    let shownUrls = null;
    preview.request(["/img/01.png"], (urls) => {
      shownUrls = urls;
    });
    await wait(5);
    assert.deepEqual(shownUrls, ["asset:///img/01.png"]);

    // 未表示のページはデバウンス後に返り、2 回目以降は即座になる
    assert.equal(preview.isReady(["/img/02.png"]), false);
    let nextUrls = null;
    preview.request(["/img/02.png"], (urls) => {
      nextUrls = urls;
    });
    await Promise.resolve();
    assert.equal(nextUrls, null);
    await wait(40);
    assert.deepEqual(nextUrls, ["asset:///img/02.png"]);
    assert.equal(preview.isReady(["/img/02.png"]), true);

    // evict で未読状態に戻る
    preview.evict("/img/02.png");
    assert.equal(preview.isReady(["/img/02.png"]), false);
  });

  it("書庫画像は縮小サムネイルをキャッシュし、元画像の一時 blob URL はすぐ解放する", async () => {
    await withMockBlobUrls(async ({ revoked, nextThumb }) => {
      let invokes = 0;
      const preview = createSeekPreview({
        invoke: async (_cmd, { entry }) => {
          invokes++;
          return new Uint8Array([entry.length]).buffer;
        },
        convertFileSrc: (p) => `asset://${p}`,
        getArchivePath: () => "/books/sample.cbz",
        peekBlobUrl: () => null,
        getShownEntries: () => [],
        makeThumbnail: async () => nextThumb(),
        debounceMs: 0,
      });

      const first = await new Promise((resolve) => preview.request(["01.jpg"], resolve));
      assert.equal(invokes, 1);
      assert.match(first[0], /^blob:thumb-/);
      // 元画像の一時 blob URL（blob:mock-1）は縮小後に解放済み
      assert.deepEqual(revoked, ["blob:mock-1"]);

      // 2 回目はキャッシュから返るため IPC は増えない
      assert.equal(preview.isReady(["01.jpg"]), true);
      const second = await new Promise((resolve) => preview.request(["01.jpg"], resolve));
      assert.deepEqual(second, first);
      assert.equal(invokes, 1);
    });
  });

  it("peekBlobUrl にヒットした書庫画像は再展開せず、元の blob URL も解放しない", async () => {
    await withMockBlobUrls(async ({ revoked, nextThumb }) => {
      let invokes = 0;
      const preview = createSeekPreview({
        invoke: async () => {
          invokes++;
          return new Uint8Array([1]).buffer;
        },
        convertFileSrc: (p) => `asset://${p}`,
        getArchivePath: () => "/books/sample.cbz",
        peekBlobUrl: (entry) => (entry === "01.jpg" ? "blob:existing-1" : null),
        getShownEntries: () => ["01.jpg"],
        makeThumbnail: async (src) => {
          assert.equal(src, "blob:existing-1");
          return nextThumb();
        },
        debounceMs: 0,
      });

      const urls = await new Promise((resolve) => preview.request(["01.jpg"], resolve));
      assert.equal(invokes, 0);
      assert.match(urls[0], /^blob:thumb-/);
      assert.deepEqual(revoked, []);
    });
  });

  it("素早く切り替えたときは途中のページを読み込まず最後の要求だけを通知する", async () => {
    await withMockBlobUrls(async ({ nextThumb }) => {
      const requested = [];
      const preview = createSeekPreview({
        invoke: async (_cmd, { entry }) => {
          requested.push(entry);
          return new Uint8Array([1]).buffer;
        },
        convertFileSrc: (p) => `asset://${p}`,
        getArchivePath: () => "/books/sample.cbz",
        peekBlobUrl: () => null,
        getShownEntries: () => [],
        makeThumbnail: async () => nextThumb(),
        debounceMs: 25,
      });

      const received = [];
      preview.request(["01.jpg"], (u) => received.push(["01", u]));
      preview.request(["02.jpg"], (u) => received.push(["02", u]));
      preview.request(["03.jpg"], (u) => received.push(["03", u]));

      await wait(50);
      assert.deepEqual(requested, ["03.jpg"]);
      assert.equal(received.length, 1);
      assert.equal(received[0][0], "03");
    });
  });

  it("キャッシュ上限を超えると古いサムネイルから解放し、clear 時に進行中の結果も破棄する", async () => {
    await withMockBlobUrls(async ({ revoked, nextThumb }) => {
      let resolvePending;
      const preview = createSeekPreview({
        invoke: (_cmd, { entry }) => {
          if (entry === "slow.jpg") {
            return new Promise((resolve) => {
              resolvePending = resolve;
            });
          }
          return Promise.resolve(new Uint8Array([1]).buffer);
        },
        convertFileSrc: (p) => `asset://${p}`,
        getArchivePath: () => "/books/sample.cbz",
        peekBlobUrl: () => null,
        getShownEntries: () => [],
        makeThumbnail: async () => nextThumb(),
        debounceMs: 0,
        cacheMax: 2,
      });

      const u1 = (await new Promise((r) => preview.request(["01.jpg"], r)))[0];
      const u2 = (await new Promise((r) => preview.request(["02.jpg"], r)))[0];
      const u3 = (await new Promise((r) => preview.request(["03.jpg"], r)))[0];

      // 上限 2 件なので最初のサムネイル u1 が解放されている
      assert.ok(revoked.includes(u1));
      assert.ok(!revoked.includes(u2));
      assert.ok(!revoked.includes(u3));

      // 読み込み中に clear しても、遅れて返った結果は反映されずキャッシュにも残らない
      let lateCalled = false;
      preview.request(["slow.jpg"], () => {
        lateCalled = true;
      });
      preview.clear();
      assert.ok(revoked.includes(u2));
      assert.ok(revoked.includes(u3));

      resolvePending(new Uint8Array([1]).buffer);
      await wait(10);
      assert.equal(lateCalled, false);
      assert.equal(preview.isReady(["slow.jpg"]), false);
    });
  });
});
