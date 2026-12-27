import { describe, expect, it } from "vitest";

import type { SegmentView } from "../generated/SegmentView";
import type { SessionState } from "../generated/SessionState";
import type { SessionView } from "../generated/SessionView";
import { EMPTY_FEED, loadSession, receiveChange, type Change } from "./liveSession";
import { openDraft, typeDraft } from "./segmentDraft";

function line(id: string, startMs: number, text: string | null): SegmentView {
  return {
    id,
    trackId: "t",
    startMs,
    endMs: startMs + 1000,
    status: text === null ? "queued" : "done",
    cut: "pause",
    text,
    machineText: text,
    plainText: null,
    speaker: null,
    hasSpeakerNumber: false,
    locked: false,
  };
}

function view(rev: number, segments: SegmentView[], state: SessionState = "recording"): SessionView {
  return {
    id: "s",
    title: "試験",
    courseName: null,
    createdAt: "2026-12-24T10:30:00+09:00",
    durationMs: 0,
    rev,
    state,
    exportStatus: { type: "notYet" },
    segments,
    sections: [],
    sectionHints: [],
    rules: [],
    speakerProgress: "notStarted",
    textProgress: "notStarted",
    highlights: [],
    droppedHighlightIds: [],
    summaries: [],
    sentTexts: [],
    memos: [],
    audioAvailable: true,
    readOnly: false,
  };
}

const upsert = (rev: number, segment: SegmentView): Change => ({ sessionId: "s", rev, segment });

function update(rev: number, state: SessionState, reload = false): Change {
  const { summary } = loadSession(EMPTY_FEED, view(rev, [], state)).loaded!;
  return { sessionId: "s", rev, summary, reload };
}

describe("届く知らせと手元の議事録を合わせる", () => {
  it("読み終える前に届いた変更を捨てず、二重にも当てない", () => {
    let feed = receiveChange(EMPTY_FEED, upsert(4, line("a", 0, null)));
    feed = receiveChange(feed, upsert(6, line("a", 0, "後の文字")));
    feed = receiveChange(feed, upsert(5, line("b", 1000, null)));
    feed = loadSession(feed, view(4, [line("a", 0, null)]));

    expect(feed.needsLoad).toBe(false);
    expect(feed.waiting).toEqual([]);
    expect(feed.loaded?.minutes.rev).toBe(6);
    expect(feed.loaded?.minutes.segments.map((s) => s.text)).toEqual(["後の文字", null]);
  });

  it("状態の変更は、行を変えずに番号だけ進める", () => {
    const loaded = loadSession(EMPTY_FEED, view(1, [line("a", 0, "一行目")]));
    const paused = receiveChange(loaded, update(2, "paused"));
    expect(paused.loaded?.summary.state).toBe("paused");
    expect(paused.loaded?.minutes.rev).toBe(2);
    expect(paused.loaded?.minutes.segments).toHaveLength(1);
    expect(receiveChange(paused, update(2, "recording"))).toBe(paused);
  });

  it("番号が飛んだら取り直しを求め、取り直した後に追いつく", () => {
    const loaded = loadSession(EMPTY_FEED, view(1, []));
    const jumped = receiveChange(loaded, update(4, "finalizing"));
    expect(jumped.needsLoad).toBe(true);
    expect(jumped.loaded?.summary.state).toBe("recording");

    const waited = receiveChange(jumped, update(5, "ready"));
    const caughtUp = loadSession(waited, view(3, [line("a", 0, "一行目")]));
    expect(caughtUp.needsLoad).toBe(false);
    expect(caughtUp.loaded?.summary.state).toBe("ready");
    expect(caughtUp.loaded?.minutes.rev).toBe(5);
  });

  it("取り直した全体にもまだ抜けがあれば、もう一度求める", () => {
    const waiting = receiveChange(EMPTY_FEED, upsert(9, line("z", 9000, null)));
    const feed = loadSession(waiting, view(3, []));
    expect(feed.needsLoad).toBe(true);
    expect(feed.waiting).toHaveLength(1);
    expect(loadSession(feed, view(9, [line("z", 9000, null)])).needsLoad).toBe(false);
  });

  it("「全体を取り直して」と言われたら従う", () => {
    const loaded = loadSession(EMPTY_FEED, view(1, []));
    const asked = receiveChange(loaded, update(2, "recording", true));
    expect(asked.needsLoad).toBe(true);
    expect(loadSession(asked, view(2, [])).needsLoad).toBe(false);
  });

  it("取り直しても、編集中の下書きは変わらない", () => {
    const loaded = loadSession(EMPTY_FEED, view(1, [line("a", 0, "一行目")]));
    const session = loaded.loaded!;
    const minutes = typeDraft(openDraft(session.minutes, "a"), "直している途中");
    const editing = { ...loaded, loaded: { ...session, minutes }, needsLoad: true };
    const feed = loadSession(editing, view(8, [line("a", 0, "別の文字")]));
    expect(feed.loaded?.minutes.draft).toBe(minutes.draft);
  });

  it("手元より古い全体では巻き戻さない", () => {
    const loaded = loadSession(EMPTY_FEED, view(7, [line("a", 0, "新しい")]));
    const feed = loadSession(loaded, view(5, []));
    expect(feed.loaded?.minutes.rev).toBe(7);
    expect(feed.loaded?.minutes.segments).toHaveLength(1);
  });

  it("要約や重要な発言がある時は、本文が変わったら全体を取り直す", () => {
    const lines = [line("a", 0, "前")];
    const plain = loadSession(EMPTY_FEED, view(1, lines, "ready"));
    expect(receiveChange(plain, upsert(2, line("a", 0, "後"))).needsLoad).toBe(false);

    const picked = { segmentId: "a", atMs: 0, text: "前", isKept: false };
    const noted = loadSession(EMPTY_FEED, {
      ...view(1, lines, "ready"),
      textProgress: "done",
      highlights: [picked],
    });
    const changed = receiveChange(noted, upsert(2, line("a", 0, "後")));
    expect(changed.needsLoad).toBe(true);
    expect(changed.loaded?.minutes.segments[0].text).toBe("後");
    // 区切りの代表文だけがある時も、合わなくなった文を残さないように取り直す
    const quoted = loadSession(EMPTY_FEED, {
      ...view(1, lines, "ready"),
      sections: [{ id: "s", atMs: 0, title: "", quotes: ["前"] }],
    });
    expect(receiveChange(quoted, upsert(2, line("a", 0, "後"))).needsLoad).toBe(true);
    // 話者だけが変わった時は、取り直さない
    const renamed = { ...line("a", 0, "前"), hasSpeakerNumber: true };
    expect(receiveChange(noted, upsert(2, renamed)).needsLoad).toBe(false);
  });
});
