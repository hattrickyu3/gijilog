import { describe, expect, it } from "vitest";

import { findPersonalPlaces, remapFlags } from "./buildPlaces.mjs";

const HOME = "C:\\Users\\taro";

describe("組み立てる時の、場所の置きかえ", () => {
  const places = { home: HOME, cargoHome: `${HOME}\\.cargo`, project: `${HOME}\\my app` };

  it("広い場所を先に、狭い場所を後に置く。空白の入った場所も1つの指定のまま", () => {
    expect(remapFlags(places).split("\x1f")).toEqual([
      "--remap-path-prefix=C:\\Users\\taro=home",
      "--remap-path-prefix=C:\\Users\\taro\\.cargo=cargo",
      "--remap-path-prefix=C:\\Users\\taro\\my app=gijilog",
    ]);
  });

  it("前からある指定は消さない", () => {
    expect(remapFlags({ ...places, before: "-Ca=b" }).startsWith("-Ca=b\x1f--remap")).toBe(true);
  });
});

describe("組み立てた物に残った場所を探す", () => {
  const find = (text, encoding = "latin1") => findPersonalPlaces(Buffer.from(text, encoding), HOME);

  it("区切りの書き方と大文字小文字が違っても見つけ、前後を添える", () => {
    for (const text of ["C:\\Users\\taro\\x.rs", "c:/users/TARO/x.rs", "C:\\\\Users\\\\taro\\\\x.rs"]) {
      const { places, names } = find(`\0\0${text}\0`);
      expect(places).toEqual([text]);
      expect(names).toEqual([]);
    }
  });

  it("2バイトで1文字の形も、どちらの位置から始まっても見つける", () => {
    expect(find("C:\\Users\\taro\\a", "utf16le").places).toHaveLength(1);
    const shifted = Buffer.concat([Buffer.from([1]), Buffer.from("C:\\Users\\taro\\a", "utf16le")]);
    expect(findPersonalPlaces(shifted, HOME).places).toHaveLength(1);
  });

  it("場所ではない所の名前は、分けて数える。無ければ空", () => {
    const { places, names } = find("a\0C:\\Users\\taro\\b\0guitarOne\0D:\\taro\0");
    expect(places).toHaveLength(1);
    expect(names).toEqual(["guitarOne", "D:\\taro"]);
    expect(find("cargo\\registry\\src")).toEqual({ places: [], names: [] });
  });
});
