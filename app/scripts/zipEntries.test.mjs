import { deflateRawSync } from "node:zlib";
import { describe, expect, it } from "vitest";

import { zipEntries } from "./zipEntries.mjs";

/** 1つだけ入った zip。中身の縮め方と、目次に書く大きさを選べる */
function zip(name, data, { method = 8, size = data.length } = {}) {
  const body = method === 8 ? deflateRawSync(data) : data;
  const local = Buffer.alloc(30);
  local.writeUInt16LE(name.length, 26);
  const entry = Buffer.alloc(46);
  entry.writeUInt32LE(0x02014b50, 0);
  entry.writeUInt16LE(method, 10);
  entry.writeUInt32LE(body.length, 20);
  entry.writeUInt32LE(size, 24);
  entry.writeUInt16LE(name.length, 28);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(30 + name.length + body.length, 16);
  return Buffer.concat([local, Buffer.from(name), body, entry, Buffer.from(name), end]);
}

describe("APK の中身を取り出す", () => {
  const data = Buffer.from("C:/Users/taro/x.rs".repeat(20));

  it("縮めた物も、そのままの物も、元に戻す", () => {
    for (const method of [0, 8]) {
      expect(zipEntries(zip("lib/a.so", data, { method }))).toEqual([{ name: "lib/a.so", data }]);
    }
  });

  it("読めない形なら、黙って飛ばさずに失敗する", () => {
    expect(() => zipEntries(Buffer.from("zip ではない"))).toThrow("目次");
    expect(() => zipEntries(zip("a", data, { method: 12 }))).toThrow("縮め方");
    expect(() => zipEntries(zip("a", data, { size: 1 }))).toThrow("大きさ");
  });
});
