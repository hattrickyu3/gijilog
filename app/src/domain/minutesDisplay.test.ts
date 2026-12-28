import { describe, expect, it } from "vitest";

import type { SegmentStatus } from "../generated/SegmentStatus";
import type { SegmentView } from "../generated/SegmentView";
import {
  addAlert,
  formatClock,
  formatRest,
  givenName,
  isAtBottom,
  lateness,
  LEVEL_HISTORY,
  originalHearing,
  pushLevel,
  recognizedPercent,
  relistenPlan,
  settleAudioAlerts,
  shouldFollow,
  staysAtBottom,
  toAppError,
  visibleSegments,
  type Alert,
} from "./minutesDisplay";

const line = (status: SegmentStatus, startMs: number, endMs: number): SegmentView => ({
  id: `${startMs}`,
  trackId: "t",
  startMs,
  endMs,
  status,
  cut: "pause",
  text: null,
  machineText: null,
  plainText: null,
  speaker: null,
  hasSpeakerNumber: false,
    locked: false,
});

const alert = (code: string, severity: Alert["severity"] = "warning"): Alert => ({
  code,
  message: code,
  severity,
  sessionId: "s",
});

describe("議事録の画面の決まり", () => {
  it("時刻は切り捨て、1時間を超えても続く", () => {
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(59_999)).toBe("0:59");
    expect(formatClock(60_000)).toBe("1:00");
    expect(formatClock(3_599_999)).toBe("59:59");
    expect(formatClock(5_400_000 + 7_000)).toBe("1:30:07");
    expect(formatClock(-1)).toBe("0:00");
  });

  it("名前の無い録音の欄は、録音中だけ空にする。人が同じ文字を付けても、止めた後はそのまま出す", () => {
    expect(givenName({ title: "無題の録音", state: "recording" })).toBe("");
    expect(givenName({ title: "無題の録音", state: "paused" })).toBe("");
    expect(givenName({ title: "無題の録音", state: "ready" })).toBe("無題の録音");
    expect(givenName({ title: "記憶の話", state: "recording" })).toBe("記憶の話");
  });

  it("話し声の無い行は出さず、失敗した行は出す", () => {
    const lines = [line("empty", 0, 1), line("failed", 1, 2), line("done", 2, 3)];
    expect(visibleSegments(lines).map((s) => s.status)).toEqual(["failed", "done"]);
  });

  it("もとの聞き取りは、辞書で変わった行だけに出し、自分で直した行には出さない", () => {
    const plain = line("done", 0, 1);
    expect(originalHearing(plain)).toBeNull();
    expect(originalHearing({ ...plain, plainText: "品質管理バス" })).toBe("品質管理バス");
    expect(originalHearing({ ...plain, plainText: "品質管理バス", locked: true })).toBeNull();
  });

  it("聞き直すのは、自分で直していない行だけ。話し声の無い行は数えない", () => {
    const lines = [line("done", 0, 1), { ...line("done", 1, 2), locked: true }, line("empty", 2, 3), line("failed", 3, 4)];
    expect(relistenPlan(lines)).toEqual({ lines: 2, kept: 1 });
    expect(relistenPlan([])).toEqual({ lines: 0, kept: 0 });
  });

  it("遅れは、認識待ちと認識中の行の長さの合計", () => {
    const lines = [line("done", 0, 5_000), line("running", 5_000, 9_000), line("queued", 9_000, 11_000)];
    expect(lateness(lines)).toEqual({ count: 2, ms: 6_000 });
    expect(lateness([])).toEqual({ count: 0, ms: 0 });
  });

  it("文字になった割合は、行の長さで数え、残っている間は100と言わない", () => {
    expect(recognizedPercent([])).toBeNull();
    expect(recognizedPercent([line("done", 0, 5_000), line("empty", 5_000, 6_000)])).toBeNull();
    expect(recognizedPercent([line("queued", 0, 5_000)])).toBe(0);
    expect(recognizedPercent([line("done", 0, 3_000), line("running", 3_000, 4_000)])).toBe(75);
    expect(recognizedPercent([line("done", 0, 9_999), line("queued", 9_999, 10_000)])).toBe(99);
  });

  it("残りの長さは、2分から分で書き、0とは書かない", () => {
    expect(formatRest(0)).toBe("約1秒分");
    expect(formatRest(119_400)).toBe("約119秒分");
    expect(formatRest(120_000)).toBe("約2分ぶん");
    expect(formatRest(1_790_000)).toBe("約30分ぶん");
  });

  it("音量の並びは長さが変わらず、新しいものが右端に入る", () => {
    const once = pushLevel([], 0.5);
    expect(once).toHaveLength(LEVEL_HISTORY);
    expect(once.at(-1)).toBe(0.5);
    expect(once.at(-2)).toBe(0);
    const twice = pushLevel(once, 2);
    expect(twice).toHaveLength(LEVEL_HISTORY);
    expect(twice.slice(-2)).toEqual([0.5, 1]);
    expect(pushLevel(twice, -1).at(-1)).toBe(0);
  });

  it("一番下を見ていて、編集中の行が無い時だけ下へ送る", () => {
    expect(isAtBottom({ scrollTop: 476, clientHeight: 500, scrollHeight: 1000 })).toBe(true);
    expect(isAtBottom({ scrollTop: 475, clientHeight: 500, scrollHeight: 1000 })).toBe(false);
    expect(shouldFollow(true, false)).toBe(true);
    expect(shouldFollow(true, true)).toBe(false);
    expect(shouldFollow(false, false)).toBe(false);
  });

  it("上へ動かした時だけ、下から離れたとみなす", () => {
    // 知らせの帯が出て、一覧が53px縮んだ
    const shrunk = { scrollTop: 500, clientHeight: 447, scrollHeight: 1000 };
    expect(staysAtBottom(true, 500, shrunk)).toBe(true);
    expect(staysAtBottom(true, 501, shrunk)).toBe(false);
    expect(staysAtBottom(false, 400, shrunk)).toBe(false);
    expect(staysAtBottom(false, 400, { ...shrunk, scrollTop: 553 })).toBe(true);
  });

  it("同じ知らせは重ねず、済んだ知らせは消える", () => {
    const lost = addAlert(addAlert([], alert("MIC_LOST")), alert("MIC_LOST"));
    expect(lost).toHaveLength(1);
    expect(addAlert(lost, alert("MIC_BACK", "info")).map((a) => a.code)).toEqual(["MIC_BACK"]);
    const both = addAlert(lost, alert("STORE_WRITE_FAILED", "error"));
    expect(addAlert(both, alert("STORE_SAVED", "info")).map((a) => a.code)).toEqual([
      "MIC_LOST",
      "STORE_SAVED",
    ]);
  });

  it("音が戻ると、マイクの不調と音声の書き込み失敗だけが消える", () => {
    const alerts = [
      alert("MIC_SILENT"),
      alert("AUDIO_WRITE_FAILED", "error"),
      alert("MIC_BACK", "info"),
      alert("DISK_LOW", "error"),
    ];
    expect(settleAudioAlerts(alerts).map((a) => a.code)).toEqual(["MIC_BACK", "DISK_LOW"]);
    const calm = [alert("DISK_LOW", "error")];
    expect(settleAudioAlerts(calm)).toBe(calm);
  });

  it("思いがけない失敗も、同じ形の日本語にする", () => {
    const known = { code: "DISK_LOW", message: "空きが足りません", retryable: true };
    expect(toAppError(known)).toBe(known);
    expect(toAppError(new Error("x")).code).toBe("INTERNAL");
    expect(toAppError("y").message).toContain("y");
  });
});
