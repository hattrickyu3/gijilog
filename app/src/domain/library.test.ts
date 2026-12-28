import { describe, expect, it } from "vitest";

import type { ExportStatus } from "../generated/ExportStatus";
import type { ModelStatus } from "../generated/ModelStatus";
import type { SessionSummary } from "../generated/SessionSummary";
import {
  formatBytes,
  listState,
  missingForRecording,
  canImport,
  searchSessions,
  updateList,
  wouldLoseEverything,
} from "./library";

const saved: ExportStatus = { type: "saved", folder: "C:\\議事録\\a", at: "2026-12-24T10:30:00+09:00" };
const failed: ExportStatus = {
  type: "failed",
  error: { code: "EXPORT_FAILED", message: "書けない", retryable: true },
};

function summary(id: string, change: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id,
    title: id,
    courseName: null,
    createdAt: "2026-12-24T10:30:00+09:00",
    durationMs: 0,
    rev: 1,
    state: "ready",
    exportStatus: saved,
    ...change,
  };
}

describe("一覧の表示", () => {
  it("録音・仕上げの途中が先で、終わった後は書き出しの様子を出す", () => {
    const label = (change: Partial<SessionSummary>) => listState(summary("a", change)).label;
    expect(label({ state: "recording", exportStatus: { type: "notYet" } })).toBe("録音中");
    expect(label({ state: "finalizing", exportStatus: { type: "notYet" } })).toBe("仕上げ中");
    expect(label({})).toBe("保存済み");
    expect(label({ exportStatus: failed })).toBe("書き出し失敗");
    expect(label({ exportStatus: { type: "conflict", folder: "x" } })).toBe("外で編集あり");
    expect(label({ exportStatus: { type: "pending" } })).toBe("書き出し中");
  });

  it("書き出せたと分かっている時だけ、消しても残ると伝える", () => {
    expect(wouldLoseEverything(summary("a"))).toBe(false);
    expect(wouldLoseEverything(summary("a", { exportStatus: failed }))).toBe(true);
    expect(wouldLoseEverything(summary("a", { exportStatus: { type: "pending" } }))).toBe(true);
    expect(wouldLoseEverything(summary("a", { exportStatus: { type: "notYet" } }))).toBe(true);
  });

  it("知らせで届いた様子を入れても新しい順のまま。古い番号は使わない", () => {
    const list = [summary("3", { rev: 5 }), summary("1")];
    const added = updateList(list, summary("2"));
    expect(added.map((s) => s.id)).toEqual(["3", "2", "1"]);
    expect(updateList(added, summary("3", { rev: 4, title: "古い" }))[0].title).toBe("3");
    expect(updateList(added, summary("3", { rev: 6, title: "新しい" }))[0].title).toBe("新しい");
  });
});

describe("録音に足りないもの", () => {
  const model = (state: ModelStatus["state"], selected: boolean): ModelStatus => ({
    variant: "ternary",
    bytes: 1,
    state,
    selected,
  });
  const settings = (saveRoot: string | null, micDeviceId: string | null = null) => ({
    saveRoot,
    modelVariant: "ternary" as const,
    micDeviceId,
    recordingThreads: "auto" as const,
    dictionaryInRecognition: false,
    separateSpeakers: true,
    pickHighlights: true,
    sectionMethod: "topic" as const,
    aiLink: false,
  });
  const mics = [
    { id: "a", name: "A", isDefault: true },
    { id: "b", name: "B", isDefault: false },
  ];

  it("揃っていれば空。選んでいないモデルや、つながっていないマイクは数えない", () => {
    const ready = { settings: settings("C:\\議事録"), models: [model("ready", true)] };
    expect(missingForRecording(ready, mics)).toEqual([]);
    expect(missingForRecording(ready, [])).toEqual(["マイク"]);
    expect(missingForRecording(ready, null)).toEqual([]);
    const gone = { ...ready, settings: settings("C:\\議事録", "抜いたマイク") };
    expect(missingForRecording(gone, mics)).toEqual(["マイク"]);
    const none = { settings: settings(null), models: [model("ready", false), model("absent", true)] };
    expect(missingForRecording(none, mics)).toEqual(["モデル", "保存先"]);
  });

  it("音声ファイルの取り込みは、モデルと保存先があればよい", () => {
    const ready = { settings: settings("C:\\議事録"), models: [model("ready", true)] };
    expect(canImport(ready)).toBe(true);
    expect(canImport({ ...ready, settings: settings("C:\\議事録", "抜いたマイク") })).toBe(true);
    expect(canImport({ ...ready, settings: settings(null) })).toBe(false);
    expect(canImport({ ...ready, models: [model("absent", true)] })).toBe(false);
  });
});

describe("一覧から探す", () => {
  const list = [
    summary("a", { title: "認知心理学 第11回", courseName: "心理学A" }),
    summary("b", { title: "ＡＩの授業" }),
    summary("c", { title: "ゼミ", courseName: "卒業研究" }),
  ];
  const found = (query: string) => searchSessions(list, query).map((one) => one.id);

  it("名前と授業名から、言葉を全部含むものだけを、順番を変えずに返す", () => {
    expect(found("心理学　第11回")).toEqual(["a"]);
    expect(found("ai")).toEqual(["b"]);
    expect(found("卒業")).toEqual(["c"]);
    expect(found("第")).toEqual(["a"]);
    expect(found("無い言葉")).toEqual([]);
  });

  it("言葉が無ければ、全部返す", () => {
    expect(found("")).toEqual(["a", "b", "c"]);
    expect(found(" 　")).toEqual(["a", "b", "c"]);
  });
});

it("使っている量の文字。少しでもあれば0とは書かない", () => {
  expect(formatBytes(0)).toBe("0 MB");
  expect(formatBytes(1)).toBe("1 MB 未満");
  expect(formatBytes(1024 ** 2)).toBe("1 MB");
  expect(formatBytes(1024 ** 3)).toBe("1.0 GB");
  expect(formatBytes(3.1 * 1024 ** 3)).toBe("3.1 GB");
});
