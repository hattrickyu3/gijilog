import { describe, expect, it } from "vitest";

import type { SegmentView } from "../generated/SegmentView";
import {
  continuesSpeaker,
  hintReason,
  isErased,
  lineIdAt,
  lineNear,
  loudnessOf,
  nextLineId,
  rowsOf,
  sectionMoves,
} from "./minutesRows";

function line(id: string, startMs: number, change: Partial<SegmentView> = {}): SegmentView {
  return {
    id,
    trackId: "t",
    startMs,
    endMs: startMs + 900,
    status: "done",
    cut: "pause",
    text: id,
    machineText: id,
    plainText: null,
    speaker: null,
    hasSpeakerNumber: false,
    locked: false,
    ...change,
  };
}

const lines = [line("a", 0), line("b", 1000, { status: "empty", text: null }), line("c", 2000)];
const section = (id: string, atMs: number) => ({ id, atMs, title: id, quotes: [] });

describe("本文の並べ方", () => {
  it("区切りは、同じ時刻の行の直前に出る。無音の行の区切りは次の行の前、末尾の後ろは最後に出る", () => {
    const shown = rowsOf(lines, [section("末", 5000), section("二", 1000), section("頭", 0)]);
    const ids = shown.map((row) =>
      row.type === "line" ? row.line.id : row.type === "section" ? row.section.id : "候補"
    );
    expect(ids).toEqual(["頭", "a", "二", "c", "末"]);
  });

  it("行が無くても区切りは出る", () => {
    expect(rowsOf([], [section("頭", 0)])).toHaveLength(1);
    expect(rowsOf([], [])).toEqual([]);
  });

  it("次の行は、無音の行を飛ばす。最後の行と、知らない行の次は無い", () => {
    expect(nextLineId(lines, "a")).toBe("c");
    expect(nextLineId(lines, "c")).toBeNull();
    expect(nextLineId(lines, "無い")).toBeNull();
  });

  it("次の行は、出していない行も飛ばす", () => {
    const three = [line("a", 0), line("b", 1000), line("c", 2000)];
    expect(nextLineId(three, "a", (one) => one.id !== "b")).toBe("c");
    expect(nextLineId(three, "b", (one) => one.id !== "b")).toBe("c");
  });

  it("続きとみなすのは、すぐ上の行が同じ話者の時だけ。見出しをまたぐ所と、分からない行は続きにしない", () => {
    const by = (label: string | null) => ({
      speaker: label === null ? null : { label, source: "auto" as const },
    });
    const rows = rowsOf(
      [
        line("a", 0, by("話者1")),
        line("b", 1000, by("話者1")),
        line("c", 2000, by("話者2")),
        line("d", 3000, by("話者2")),
        line("e", 4000, by(null)),
        line("f", 5000, by(null)),
      ],
      [section("頭", 3000)]
    );
    const continued = rows.filter((_, index) => continuesSpeaker(rows, index));
    expect(continued.map((row) => row.type === "line" && row.line.id)).toEqual(["b"]);
  });

  it("時刻の所を見せる行は、その時刻かすぐ前の行。前に無ければ最初の行", () => {
    const at = (ms: number) => lineNear(lines, ms)?.id;
    expect([-1, 0, 1500, 2000, 9000].map(at)).toEqual(["a", "a", "a", "c", "c"]);
    expect(lineNear([], 0)).toBeNull();
  });

  it("消した行とみなすのは、人が空にした時だけ", () => {
    expect(isErased(line("x", 0, { text: "", locked: true }))).toBe(true);
    expect(isErased(line("x", 0, { text: "", locked: false }))).toBe(false);
    expect(isErased(line("x", 0, { text: null, locked: false }))).toBe(false);
  });
});

describe("再生の位置と行の対応", () => {
  it("始まりは含み、終わりは含まない。間と、話し声の無い所には行が無い", () => {
    expect(lineIdAt(lines, 0)).toBe("a");
    expect(lineIdAt(lines, 899)).toBe("a");
    expect(lineIdAt(lines, 900)).toBeNull();
    expect(lineIdAt(lines, 1500)).toBeNull();
    expect(lineIdAt(lines, 2000)).toBe("c");
    expect(lineIdAt(lines, 2900)).toBeNull();
  });
});

describe("区切りの候補と、区切りの移動", () => {
  const four = [line("a", 0), line("b", 1000), line("c", 2000), line("d", 3000)];

  it("候補も、その時刻の行の直前に1回だけ出る", () => {
    const hint = { atMs: 2000, quietMs: 3100, reason: "quiet", quotes: [] as string[] } as const;
    const kinds = rowsOf(four, [section("本題", 1000)], [hint]).map((row) => row.type);
    expect(kinds).toEqual(["line", "section", "line", "hint", "line", "line"]);
    expect(hintReason(hint)).toBe("3秒の間");
    expect(hintReason({ ...hint, reason: "phrase" })).toBe("話題を変える言い回し");
    expect(hintReason({ atMs: 2000, quietMs: 0, reason: "topic", quotes: [] })).toBe("話の中身から");
  });

  it("行の始まりへ1行ずつ動く。候補は数えない", () => {
    const hints = [1000, 2000, 3000].map((atMs) => ({ atMs, quietMs: 0, reason: "quiet", quotes: [] as string[] }) as const);
    const rows = rowsOf(four, [section("本題", 2000)], hints);
    expect(sectionMoves(rows, "本題")).toEqual({ up: 1000, down: 3000 });
  });

  it("行の途中の時刻に置いた区切りも、見えている場所から動く", () => {
    const rows = rowsOf(four, [section("今", 1500)]);
    expect(sectionMoves(rows, "今")).toEqual({ up: 1000, down: 3000 });
  });

  it("端とほかの区切りの所へは動かない", () => {
    const at = (id: string, atMs: number) => section(id, atMs);
    const moves = (id: string, ...all: ReturnType<typeof section>[]) =>
      sectionMoves(rowsOf(four, all), id);
    expect(moves("頭", at("頭", 0))).toEqual({ up: null, down: 1000 });
    expect(moves("尾", at("尾", 3000))).toEqual({ up: 2000, down: null });
    expect(moves("外", at("外", 9000))).toEqual({ up: 3000, down: null });
    expect(moves("後", at("前", 1000), at("後", 2000)).up).toBeNull();
    expect(moves("前", at("前", 1000), at("後", 2000)).down).toBeNull();
    expect(moves("後", at("前", 1000), at("後", 3000))).toEqual({ up: 2000, down: null });
    expect(moves("無い")).toEqual({ up: null, down: null });
  });
});

describe("再生の音量", () => {
  it("0〜100% を、再生の部品の 0〜1 にする。外れた値は端に収める", () => {
    expect([0, 5, 50, 100].map(loudnessOf)).toEqual([0, 0.05, 0.5, 1]);
    expect([-1, 101].map(loudnessOf)).toEqual([0, 1]);
  });
});
