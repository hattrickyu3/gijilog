import { describe, expect, it } from "vitest";

import type { SegmentView } from "../generated/SegmentView";
import type { SpeakerSource } from "../generated/SpeakerSource";
import { rowsOf } from "./minutesRows";
import {
  formatLength,
  liveFilter,
  matchesSpeaker,
  namingChoices,
  SPEAKER_COLORS,
  speakerColors,
  speakersOf,
  speakerTools,
  type SpeakerFilter,
} from "./speakers";

function line(
  id: string,
  label: string | null,
  source: SpeakerSource = "auto",
  change: Partial<SegmentView> = {}
): SegmentView {
  return {
    id,
    trackId: "t",
    startMs: Number(id) * 1000,
    endMs: Number(id) * 1000 + 900,
    status: "done",
    cut: "pause",
    text: id,
    machineText: id,
    plainText: null,
    speaker: label === null ? null : { label, source },
    hasSpeakerNumber: label !== null && source !== "line",
    locked: false,
    ...change,
  };
}

describe("話者の一覧", () => {
  it("出てきた順に1人1つで、長さは行の合計。話し声の無かった行は数えない", () => {
    const lines = [
      line("0", "話者1"),
      line("1", null),
      line("2", "田中", "named"),
      line("3", "話者1"),
      line("4", null, "auto", { status: "empty" }),
    ];
    expect(speakersOf(lines)).toEqual({
      speakers: [
        { label: "話者1", ms: 1800, isAutomatic: true },
        { label: "田中", ms: 900, isAutomatic: false },
      ],
      unknownMs: 900,
    });
  });

  it("同じ名前は、付け方が違っても1人とする", () => {
    const lines = [line("0", "田中", "named"), line("1", "田中", "line")];
    expect(speakersOf(lines).speakers).toEqual([{ label: "田中", ms: 1800, isAutomatic: false }]);
  });

  it("行が無ければ、誰もいない", () => {
    expect(speakersOf([])).toEqual({ speakers: [], unknownMs: 0 });
  });
});

describe("ある人と、ほかの人の分け方（T-31）", () => {
  const labels = ["話者1", "話者2", "話者3", null];
  const lines = labels.map((label, i) => line(`${i}`, label));
  const shown = (filter: SpeakerFilter | null, keepId: string | null = null) =>
    rowsOf(lines, [], [], (one) => one.id === keepId || matchesSpeaker(one, filter)).map(
      (row) => row.type === "line" && row.line.id
    );

  it("分からない行は、どちら側でも消えない", () => {
    expect(shown({ label: "話者1", side: "only" })).toEqual(["0", "3"]);
    expect(shown({ label: "話者1", side: "others" })).toEqual(["1", "2", "3"]);
  });

  it("分かる行は「この人だけ」と「この人以外」のちょうど片方に出る", () => {
    for (const label of ["話者1", "話者2", "話者3"]) {
      for (const one of lines.filter((l) => l.speaker !== null)) {
        const sides = (["only", "others"] as const).filter((side) =>
          matchesSpeaker(one, { label, side })
        );
        expect(sides).toHaveLength(1);
      }
    }
  });

  it("絞り込まなければ、全部の行が出る。直している行は、絞り込んでも消えない", () => {
    expect(shown(null)).toEqual(["0", "1", "2", "3"]);
    expect(shown({ label: "話者1", side: "only" }, "1")).toEqual(["0", "1", "3"]);
  });

  it("選んだ話者がいなくなったら、絞り込みをやめて全部の行を見せる", () => {
    const { speakers } = speakersOf(lines);
    const filter = { label: "話者2", side: "only" } as const;
    expect(liveFilter(filter, speakers)).toBe(filter);
    expect(liveFilter({ ...filter, label: "話者9" }, speakers)).toBeNull();
    expect(liveFilter(null, speakers)).toBeNull();
  });
});

describe("名前の付け方", () => {
  it("番号のある行は、同じ番号の行ぜんぶにも、この行だけにも付けられる", () => {
    expect(namingChoices(line("0", "話者1"), "田中")).toEqual({ all: true, one: true });
  });

  it("番号の無い行は、この行だけ", () => {
    expect(namingChoices(line("0", null), "田中")).toEqual({ all: false, one: true });
  });

  it("空にして外せるのは、人が付けた名前だけ", () => {
    expect(namingChoices(line("0", "話者1"), " ")).toEqual({ all: false, one: false });
    expect(namingChoices(line("0", "田中", "named"), "")).toEqual({ all: true, one: false });
    const onlyHere = line("0", "田中", "line", { hasSpeakerNumber: true });
    expect(namingChoices(onlyHere, "")).toEqual({ all: false, one: true });
  });
});

describe("話者を分けるボタン", () => {
  const ready = { isReady: true, canPlay: true, readOnly: false } as const;

  it("録り終えて、音声があり、まだ分けていないか途中の時だけ出す", () => {
    expect(speakerTools({ ...ready, progress: "notStarted" })).toBe("separate");
    expect(speakerTools({ ...ready, progress: "paused" })).toBe("separate");
    expect(speakerTools({ ...ready, progress: "settled" })).toBe("none");
    expect(speakerTools({ ...ready, canPlay: false, progress: "notStarted" })).toBe("none");
    expect(speakerTools({ ...ready, readOnly: true, progress: "paused" })).toBe("none");
    expect(speakerTools({ ...ready, isReady: false, progress: "paused" })).toBe("none");
  });

  it("停止した後に進めている間は、整理中と出す。録音中は出さない", () => {
    expect(speakerTools({ ...ready, progress: "working" })).toBe("working");
    expect(speakerTools({ ...ready, isReady: false, progress: "working" })).toBe("none");
  });
});

it("帯の色は出てきた順に付き、色の数を超えたら初めから繰り返す", () => {
  const speakers = Array.from({ length: SPEAKER_COLORS + 1 }, (_, at) => ({
    label: `話者${at + 1}`,
    ms: 0,
    isAutomatic: true,
  }));
  expect([...speakerColors(speakers).values()]).toEqual([1, 2, 3, 4, 5, 6, 1]);
  expect(speakerColors([]).size).toBe(0);
});

it("長さの文字。1分に満たない時は秒だけ", () => {
  expect(formatLength(0)).toBe("0秒");
  expect(formatLength(59_999)).toBe("59秒");
  expect(formatLength(60_000)).toBe("1分0秒");
  expect(formatLength(3_725_000)).toBe("62分5秒");
});
