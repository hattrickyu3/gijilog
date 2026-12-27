import { describe, expect, it } from "vitest";

import type { SummaryView } from "../generated/SummaryView";
import {
  choiceBefore,
  formatWhen,
  highlightTool,
  lineMarks,
  summaryOf,
} from "./notes";

const picked = (segmentId: string, isKept: boolean) => ({ segmentId, atMs: 0, text: "文", isKept });

describe("重要な発言の道具", () => {
  const ready = { progress: "notStarted", isReady: true, readOnly: false, hasText: true } as const;

  it("録り終えた、文字のある、変えられる議事録にだけ出す", () => {
    expect(highlightTool(ready)).toBe("pick");
    expect(highlightTool({ ...ready, isReady: false })).toBe("none");
    expect(highlightTool({ ...ready, readOnly: true })).toBe("none");
    expect(highlightTool({ ...ready, hasText: false })).toBe("none");
  });

  it("進み具合で変わる", () => {
    expect(highlightTool({ ...ready, progress: "working" })).toBe("working");
    expect(highlightTool({ ...ready, progress: "old" })).toBe("again");
    expect(highlightTool({ ...ready, progress: "done" })).toBe("none");
  });
});

describe("人の「入れる」「外す」", () => {
  const shown = [picked("a", false), picked("b", true)];

  it("一覧に出ている行にだけ印が付く", () => {
    const marks = lineMarks(shown);
    expect([marks.get("a"), marks.get("b"), marks.get("c")]).toEqual(["auto", "kept", undefined]);
  });

  it("元に戻す時は、前に決めていた値に戻す", () => {
    expect(choiceBefore("a", shown, ["c"])).toBeNull();
    expect(choiceBefore("b", shown, ["c"])).toBe(true);
    expect(choiceBefore("c", shown, ["c"])).toBe(false);
    expect(choiceBefore("d", shown, ["c"])).toBeNull();
  });
});

describe("要約", () => {
  const summary = (scope: SummaryView["scope"], model: string): SummaryView => ({
    scope,
    points: [],
    isEdited: false,
    isOld: false,
    titleIdea: null,
    company: "Anthropic",
    model,
    createdAt: "2026-12-25T10:30:00+09:00",
  });

  it("場所を取り違えない", () => {
    const all = [
      summary({ type: "whole" }, "全体"),
      summary({ type: "section", id: "1" }, "一つ目"),
      summary({ type: "section", id: "2" }, "二つ目"),
    ];
    expect(summaryOf(all, { type: "section", id: "2" })?.model).toBe("二つ目");
    expect(summaryOf(all, { type: "whole" })?.model).toBe("全体");
    expect(summaryOf(all, { type: "head" })).toBeNull();
    expect(summaryOf(all, { type: "section", id: "3" })).toBeNull();
  });

  it("時刻を読める形にする。読めない時は隠さない", () => {
    expect(formatWhen("2026-12-05T09:03:00+09:00")).toBe("12月5日 09:03");
    expect(formatWhen("？")).toBe("？");
  });
});
