import { describe, expect, it } from "vitest";

import type { AiReadView } from "../generated/AiReadView";
import { BEFORE_TURNING_ON, PEERS, readLine, summaryRequest } from "./aiLink";

describe("AI とつなぐ", () => {
  it("オンにする前に、読まれる範囲・行き先・渡さない物を伝える", () => {
    const text = BEFORE_TURNING_ON.join("");
    for (const part of ["題名と本文", "まだ名前の無い議事録の題名と話者の名前を書き込める", "その AI の会社へ渡り", "了解が要る", "音声と自分のメモは渡しません"]) {
      expect(text).toContain(part);
    }
  });

  it("相手は3種類で、製品の名前を出さない", () => {
    expect(PEERS.map(({ kind }) => kind)).toEqual(["desktop", "command", "other"]);
    expect(JSON.stringify(PEERS)).not.toMatch(/Claude|Gemini|ChatGPT|Anthropic|Google|Antigravity/i);
  });

  it("要約の頼み方に、題名と id を入れる", () => {
    expect(summaryRequest("第11回", "01ABC")).toBe(
      "ぎじログの議事録「第11回」（id：01ABC）を最後まで読んで、全体と区切りごとの要約を作り、ぎじログに保存してください。"
    );
  });

  it("読まれた記録を、道具と件数ごとに書き分ける", () => {
    const read = (change: Partial<AiReadView>) =>
      readLine({
        at: "2026-12-27T10:30:00+09:00",
        peer: "ほかの AI",
        tool: "read_minutes",
        count: 1,
        title: "第11回",
        chars: 11941,
        ...change,
      });
    expect(read({})).toBe("12月27日 10:30　ほかの AI：「第11回」の本文を読みました（11,941字）");
    expect(read({ tool: "read_summaries", count: 3, title: null })).toContain("3件の要約を読みました");
    expect(read({ tool: "find_minutes", count: 20, title: null })).toContain("20件の題名を読みました");
    expect(read({ tool: "find_minutes", count: 0, title: null })).toContain("ありませんでした");
    expect(read({ tool: "read_summaries", count: 0, title: null })).toContain("ありませんでした");
    expect(read({ title: null })).toContain("消した議事録の本文");
  });
});
