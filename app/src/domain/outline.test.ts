import { describe, expect, it } from "vitest";

import type { SectionHintView } from "../generated/SectionHintView";
import type { SectionView } from "../generated/SectionView";
import type { SegmentView } from "../generated/SegmentView";
import { copyText, headingOf, quotesBelow, ticksOf, topicAt, topicsOf } from "./outline";

const line = (startMs: number, text: string | null, speaker?: string): SegmentView => ({
  id: `l${startMs}`,
  trackId: "t",
  startMs,
  endMs: startMs + 1_000,
  status: text === null ? "queued" : "done",
  cut: "pause",
  text,
  machineText: text,
  plainText: null,
  locked: false,
  speaker: speaker ? { label: speaker, source: "auto" } : null,
  hasSpeakerNumber: false,
});
const section = (atMs: number, title: string, quotes: string[] = []): SectionView => ({
  id: `s${atMs}`,
  atMs,
  title,
  quotes,
});
const hint = (atMs: number, quotes: string[]): SectionHintView => ({
  atMs,
  quietMs: 0,
  reason: "topic",
  quotes,
});

describe("話題の並び", () => {
  it("0から終わりまで、すき間なく続く。区切りより前は、初めの1文で示す", () => {
    const segments = [line(400, "はい、始めます。今日は記憶の話です。"), line(5_000, "次です。"), line(9_000, "最後です。")];
    const topics = topicsOf(
      { segments, sections: [section(9_000, "まとめ", ["最後です。"])], sectionHints: [hint(5_000, ["次です。"])] },
      12_000
    );
    expect(topics).toEqual([
      { kind: "start", atMs: 0, endMs: 5_000, heading: "はい、始めます。" },
      { kind: "hint", atMs: 5_000, endMs: 9_000, heading: "次です。" },
      { kind: "section", atMs: 9_000, endMs: 12_000, heading: "まとめ" },
    ]);
    expect([0, 4_999, 5_000, 99_000].map((ms) => topicAt(topics, ms))).toEqual([0, 0, 1, 2]);
  });

  it("初めの行に区切りがあれば、それが先頭。文字が無ければ空", () => {
    const sections = [section(400, "導入")];
    const segments = [line(400, "はい。")];
    expect(topicsOf({ segments, sections, sectionHints: [] }, 2_000)).toEqual([
      { kind: "section", atMs: 0, endMs: 2_000, heading: "導入" },
    ]);
    expect(topicsOf({ segments: [line(0, null)], sections, sectionHints: [] }, 2_000)).toEqual([]);
  });

  it("見出しは題名が先。代表文は、見出しかその下の1か所に必ず出る", () => {
    for (const place of [section(0, "題名", ["一", "二"]), section(0, "", ["一", "二"]), section(0, "", [])]) {
      const shown = [headingOf(place), ...quotesBelow(place)];
      for (const quote of place.quotes) {
        expect(shown.filter((text) => text === quote)).toHaveLength(1);
      }
    }
    expect(headingOf(section(0, ""))).toBe("");
  });
});

describe("時間の目盛り", () => {
  it("0から始まり、多くても4つで、終わりに重ならない", () => {
    expect(ticksOf(0)).toEqual([0]);
    expect(ticksOf(88 * 60_000)).toEqual([0, 30, 60].map((m) => m * 60_000));
    for (const minutes of [1, 3, 17, 59, 61, 240, 900, 5_000]) {
      const ticks = ticksOf(minutes * 60_000);
      expect(ticks[0]).toBe(0);
      expect(ticks.length).toBeLessThanOrEqual(4);
      expect(ticks.at(-1)).toBeLessThan(minutes * 60_000);
    }
  });
});

describe("全文の写し", () => {
  it("文字のある行だけを時刻の順に、認めた区切りの見出しを付けて写す", () => {
    const text = copyText(
      "記憶の話",
      [line(0, "始めます。", "話者1"), line(2_000, null), line(3_000, "質問です。"), line(4_000, "")],
      [section(3_000, "", ["質問です。"])]
    );
    expect(text).toBe("記憶の話\n\n0:00 話者1：始めます。\n\n■ 0:03 質問です。\n0:03 質問です。");
  });
});
