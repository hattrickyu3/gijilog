/**
 * zip（APK も同じ形）の中身を取り出す計算。値を返すだけで、外には触らない。
 */
import { inflateRawSync } from "node:zlib";

const END = 0x06054b50;
const ENTRY = 0x02014b50;
const STORED = 0;
const DEFLATED = 8;

/**
 * 約束：
 *   - 目次（zip の末尾）に載っている物を、全部、元の大きさに戻して返す
 *   - 読めない形なら、一部だけを返さずに失敗する（調べ残しを「無かった」と言わないため）
 *   - 4GB を超える形（zip64）は扱わない
 */
export function zipEntries(bytes) {
  let end = bytes.length - 22;
  while (end >= 0 && bytes.readUInt32LE(end) !== END) end -= 1;
  if (end < 0) {
    throw new Error("zip の目次が見つかりません");
  }
  const count = bytes.readUInt16LE(end + 10);
  let at = bytes.readUInt32LE(end + 16);
  const entries = [];
  for (let i = 0; i < count; i += 1) {
    if (bytes.readUInt32LE(at) !== ENTRY) {
      throw new Error("zip の目次が壊れています");
    }
    const method = bytes.readUInt16LE(at + 10);
    const packed = bytes.readUInt32LE(at + 20);
    const size = bytes.readUInt32LE(at + 24);
    const nameSize = bytes.readUInt16LE(at + 28);
    const local = bytes.readUInt32LE(at + 42);
    const name = bytes.toString("utf8", at + 46, at + 46 + nameSize);
    const start = local + 30 + bytes.readUInt16LE(local + 26) + bytes.readUInt16LE(local + 28);
    const body = bytes.subarray(start, start + packed);
    if (method !== STORED && method !== DEFLATED) {
      throw new Error(`${name} は、読めない縮め方です（${method}）`);
    }
    const data = method === STORED ? body : inflateRawSync(body);
    if (data.length !== size) {
      throw new Error(`${name} の大きさが、目次と違います`);
    }
    entries.push({ name, data });
    at += 46 + nameSize + bytes.readUInt16LE(at + 30) + bytes.readUInt16LE(at + 32);
  }
  return entries;
}
