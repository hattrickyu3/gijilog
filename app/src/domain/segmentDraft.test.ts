import { describe, expect, it } from "vitest";

import type { SegmentView } from "../generated/SegmentView";
import {
  closeDraft,
  hasDraftChanged,
  openDraft,
  receiveSegment,
  replaceSegments,
  typeDraft,
  visibleText,
  type MinutesState,
} from "./segmentDraft";

function line(id: string, startMs: number, text: string | null): SegmentView {
  return {
    id,
    trackId: "t",
    startMs,
    endMs: startMs + 1000,
    status: text === null ? "running" : "done",
    cut: "pause",
    text,
    machineText: text,
    plainText: null,
    speaker: null,
    hasSpeakerNumber: false,
    locked: false,
  };
}

const start: MinutesState = {
  rev: 5,
  segments: [line("a", 0, "一行目"), line("b", 1000, null)],
  draft: null,
};

describe("T-06 編集中に認識結果が届いても、画面の下書きが変わらない", () => {
  it("編集中の行に認識結果が届いた場合", () => {
    const editing = typeDraft(openDraft(start, "b"), "人が打っている途中");
    const received = receiveSegment(editing, { rev: 6, segment: line("b", 1000, "認識の文字") });

    expect(received.type).toBe("applied");
    expect(received.state.draft).toBe(editing.draft);
    expect(visibleText(received.state, "b")).toBe("人が打っている途中");
    // 裏の一覧は新しくなっていて、閉じると出てくる
    expect(visibleText(closeDraft(received.state), "b")).toBe("認識の文字");
  });

  it("まだ1文字も打っていない場合と、別の行に届いた場合", () => {
    const opened = openDraft(start, "a");
    const same = receiveSegment(opened, { rev: 6, segment: line("a", 0, "変わった文字") });
    expect(visibleText(same.state, "a")).toBe("一行目");
    const other = receiveSegment(opened, { rev: 6, segment: line("c", 2000, "三行目") });
    expect(other.state.draft).toBe(opened.draft);
  });

  it("どんな順番で届いても下書きは変わらない", () => {
    let state = typeDraft(openDraft(start, "b"), "下書き");
    const draft = state.draft;
    for (const rev of [6, 6, 3, 7, 20, 8, 9]) {
      state = receiveSegment(state, { rev, segment: line("b", 1000, `認識${rev}`) }).state;
      expect(state.draft).toBe(draft);
    }
    expect(state.rev).toBe(9);
  });

  it("知らせの番号が飛び、全体を取り直した場合（点検 低-5）", () => {
    const editing = typeDraft(openDraft(start, "b"), "人が打っている途中");
    expect(receiveSegment(editing, { rev: 9, segment: line("c", 2000, null) }).type).toBe(
      "outOfSync"
    );

    const whole = { rev: 9, segments: [line("b", 1000, "認識の文字"), line("a", 0, "一行目")] };
    const replaced = replaceSegments(editing, whole);
    expect(replaced.draft).toBe(editing.draft);
    expect(visibleText(replaced, "b")).toBe("人が打っている途中");
    expect(replaced.rev).toBe(9);
    expect(replaced.segments.map((s) => s.id)).toEqual(["a", "b"]);

    // 取り直した一覧に編集中の行が無くても、打った文字は残る
    const gone = replaceSegments(editing, { rev: 9, segments: [] });
    expect(gone.draft).toBe(editing.draft);
  });
});

describe("イベントの受け取り", () => {
  it("古い rev は捨て、飛んだ rev は取り直しを求める", () => {
    const event = (rev: number) => ({ rev, segment: line("a", 0, "新しい") });
    expect(receiveSegment(start, event(5))).toEqual({ type: "ignored", state: start });
    expect(receiveSegment(start, event(7))).toEqual({ type: "outOfSync", state: start });
    expect(receiveSegment(start, event(6)).type).toBe("applied");
  });

  it("新しい行は時刻の順に入る", () => {
    const { state } = receiveSegment(start, { rev: 6, segment: line("c", 500, "間の行") });
    expect(state.segments.map((s) => s.id)).toEqual(["a", "c", "b"]);
  });
});

describe("下書き", () => {
  it("変えずに閉じたかどうかが分かる", () => {
    const opened = openDraft(start, "a");
    expect(hasDraftChanged(opened.draft!)).toBe(false);
    expect(hasDraftChanged(typeDraft(opened, "一行目。").draft!)).toBe(true);
  });

  it("無い行は編集できない", () => {
    expect(() => openDraft(start, "z")).toThrow();
    expect(() => typeDraft(start, "x")).toThrow();
  });
});
