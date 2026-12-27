import { describe, expect, it } from "vitest";

import type { SegmentView } from "../generated/SegmentView";
import { changedParts, countHits, lineGroups } from "./corrections";

/** 印を付けた文から、直した後の文を組み立てる */
function rebuilt(before: string, from: string, to: string): [string, number] {
  const parts = changedParts(before, from, to);
  return [
    parts.map((part) => (part.type === "same" ? part.text : to)).join(""),
    parts.filter((part) => part.type === "changed").length,
  ];
}

describe("変わる所の印", () => {
  // Rust 側（correction/rules.rs）のテストと同じ例
  it("左から順に、重ねずに選ぶ", () => {
    expect(rebuilt("ハウスとハウス", "ハウス", "Haas")).toEqual(["HaasとHaas", 2]);
    expect(rebuilt("あああ", "ああ", "い")).toEqual(["いあ", 1]);
    expect(rebuilt("ab", "a", "ba")).toEqual(["bab", 1]);
    expect(rebuilt("えー、次", "えー、", "")).toEqual(["次", 1]);
    expect(rebuilt("無い", "ハウス", "Haas")).toEqual(["無い", 0]);
    expect(rebuilt("無い", "", "Haas")).toEqual(["無い", 0]);
  });

  it("もう直っている所は選ばない", () => {
    expect(rebuilt("田中と田中さん", "田中", "田中さん")).toEqual(["田中さんと田中さん", 1]);
    expect(rebuilt("お田中", "田中", "お田中")).toEqual(["お田中", 0]);
  });
});

describe("件数と範囲", () => {
  it("外した行は数えない", () => {
    const hit = (segmentId: string, places: number) => ({
      segmentId,
      places,
      startMs: 0,
      before: "",
      after: "",
    });
    const hits = [hit("a", 2), hit("b", 1)];
    expect(countHits(hits, new Set())).toEqual({ places: 3, lines: 2 });
    expect(countHits(hits, new Set(["a", "無い"]))).toEqual({ places: 1, lines: 1 });
    expect(countHits([], new Set())).toEqual({ places: 0, lines: 0 });
  });

  it("行を区切りごとにまとめ、行の無い区切りは出さない", () => {
    const line = (id: string, startMs: number) => ({ id, startMs, text: "あ".repeat(30) }) as SegmentView;
    const section = (atMs: number, title: string) => ({ id: title, atMs, title, quotes: [] });
    const groups = lineGroups(
      [line("a", 0), line("b", 61_000)],
      [section(61_000, ""), section(90_000, "末")]
    );
    expect(groups.map((g) => [g.title, g.lines.map((l) => l.id)])).toEqual([
      [null, ["a"]],
      ["1:01", ["b"]],
    ]);
    expect(groups[0].lines[0].label).toBe(`0:00　${"あ".repeat(24)}`);
  });
});
