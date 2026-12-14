import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { positionBarTip, syncRangeFill } from "../src/viewer/tooltips.js";

describe("tooltips", () => {
  it("syncRangeFill は --fill の値が変わったときだけスタイルを書き換える", () => {
    let fill = "";
    let setCalls = 0;
    const input = {
      min: "0",
      max: "100",
      value: "25",
      style: {
        getPropertyValue(name) {
          return name === "--fill" ? fill : "";
        },
        setProperty(name, value) {
          if (name === "--fill") {
            fill = value;
            setCalls++;
          }
        },
      },
    };

    syncRangeFill(input);
    assert.equal(fill, "0.25");
    assert.equal(setCalls, 1);

    // 同じ値なら再書き込みしない
    syncRangeFill(input);
    assert.equal(setCalls, 1);

    input.value = "50";
    syncRangeFill(input);
    assert.equal(fill, "0.5");
    assert.equal(setCalls, 2);
  });

  it("positionBarTip はすべてのレイアウト読み取りをスタイル書き込みより先に済ませる", () => {
    const ops = [];
    const styleState = { left: "", top: "" };
    const tip = {
      parentElement: {
        getBoundingClientRect() {
          ops.push("read:card");
          return { left: 100, top: 200, width: 400 };
        },
      },
      get offsetWidth() {
        ops.push("read:width");
        return 80;
      },
      get offsetHeight() {
        ops.push("read:height");
        return 30;
      },
      style: {
        set left(v) {
          ops.push("write:left");
          styleState.left = v;
        },
        set top(v) {
          ops.push("write:top");
          styleState.top = v;
        },
      },
    };
    const anchor = {
      getBoundingClientRect() {
        ops.push("read:anchor");
        return { top: 250 };
      },
    };

    positionBarTip(tip, 220, anchor);
    assert.equal(styleState.left, "120px");
    assert.equal(styleState.top, "16px");
    const firstWrite = ops.findIndex((op) => op.startsWith("write:"));
    const lastRead = ops.findLastIndex((op) => op.startsWith("read:"));
    assert.ok(firstWrite > lastRead, `expected all reads before writes: ${ops.join(", ")}`);
  });
});
