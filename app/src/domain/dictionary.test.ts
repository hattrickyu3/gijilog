import { describe, expect, it } from "vitest";

import type { DictionaryEntryView } from "../generated/DictionaryEntryView";
import { joinWords, riskyWords, searchEntries, splitWords, whyNotHeard } from "./dictionary";

describe("辞書の入力", () => {
  it("読点・コンマ・改行で分け、空のものは除く。英語の空白では分けない", () => {
    expect(splitWords("ハウス、 ハーズ,Machine Learning\n，、")).toEqual([
      "ハウス",
      "ハーズ",
      "Machine Learning",
    ]);
    expect(splitWords(" ")).toEqual([]);
    expect(splitWords(joinWords(["ハウス", "ハーズ"]))).toEqual(["ハウス", "ハーズ"]);
  });

  it("2文字までのかなだけに注意を出す", () => {
    expect(riskyWords(["は", "ハス", "ハウス", "葉", "ai", "ス ス"])).toEqual(["は", "ハス"]);
  });
});

describe("聞き取りに使われない言葉", () => {
  it("使える言葉には何も出さず、使えない言葉には理由を出す", () => {
    expect(whyNotHeard({ forListening: true, listening: "usable" })).toBeNull();
    expect(whyNotHeard({ forListening: true, listening: "tooShort" })).toContain("3文字以上");
    expect(whyNotHeard({ forListening: true, listening: "unknownLetters" })).toContain("書けない文字");
    expect(whyNotHeard({ forListening: false, listening: "tooShort" })).toBe("置き換えだけに使います");
  });
});

describe("辞書を探す", () => {
  const entry = (surface: string, change: Partial<DictionaryEntryView>): DictionaryEntryView => ({
    id: surface,
    surface,
    readings: [],
    variants: [],
    courseName: null,
    enabled: true,
    forListening: true,
    listening: "usable",
    createdAt: "",
    ...change,
  });
  const entries = [
    entry("Haas", { readings: ["ハース"], variants: ["ハウス"] }),
    entry("経営学", { courseName: "経営学入門" }),
  ];
  const found = (query: string) => searchEntries(entries, query).map((e) => e.surface);

  it("どの欄でも、かなの種類と英字の大小を気にせず見つける", () => {
    expect(found("haas")).toEqual(["Haas"]);
    expect(found("はーす")).toEqual(["Haas"]);
    expect(found("ウス")).toEqual(["Haas"]);
    expect(found("入門")).toEqual(["経営学"]);
    expect(found("全体")).toEqual(["Haas"]);
    expect(found(" ")).toEqual(["Haas", "経営学"]);
    expect(found("無い")).toEqual([]);
  });
});
