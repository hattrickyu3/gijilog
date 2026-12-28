/** 議事録の一覧に出す文字と、録音できるかの判断（設計書 8.2）。値を返すだけ */

import type { Bootstrap } from "../generated/Bootstrap";
import type { MicInfo } from "../generated/MicInfo";
import type { SessionSummary } from "../generated/SessionSummary";
import { isOpenForRecording, STATE_LABELS } from "./minutesDisplay";

export type Tone = "plain" | "ok" | "warn" | "error" | "live";

/** 一覧の「状態」の欄 */
export function listState(summary: SessionSummary): { readonly label: string; readonly tone: Tone } {
  if (isOpenForRecording(summary.state)) {
    return { label: STATE_LABELS[summary.state], tone: "live" };
  }
  if (summary.state === "finalizing") {
    return { label: STATE_LABELS.finalizing, tone: "plain" };
  }
  switch (summary.exportStatus.type) {
    case "saved":
      return { label: "保存済み", tone: "ok" };
    case "conflict":
      return { label: "外で編集あり", tone: "warn" };
    case "failed":
      return { label: "書き出し失敗", tone: "error" };
    case "pending":
    case "notYet":
      return { label: "書き出し中", tone: "plain" };
  }
}

/**
 * 一覧から探す。名前と授業名を見る。
 *
 * 約束：空白で区切った言葉を全部含むものだけを、渡した順のまま返す。大文字と小文字、全角と半角は
 * 区別しない。言葉が無ければ全部返す
 */
export function searchSessions(
  list: readonly SessionSummary[],
  query: string
): readonly SessionSummary[] {
  const plain = (text: string) => text.normalize("NFKC").toLowerCase();
  const words = plain(query).split(/\s+/).filter((word) => word !== "");
  return list.filter((one) => {
    const text = plain(`${one.title} ${one.courseName ?? ""}`);
    return words.every((word) => text.includes(word));
  });
}

/** 使っている量を 3.1 GB の形にする。約束：1つでもあれば「0」とは書かない */
export function formatBytes(bytes: number): string {
  const megabytes = bytes / 1024 ** 2;
  if (megabytes >= 1024) {
    return `${(megabytes / 1024).toFixed(1)} GB`;
  }
  return megabytes < 1 && bytes > 0 ? "1 MB 未満" : `${Math.round(megabytes)} MB`;
}

/** アプリの記録を消すと、音声と文字がどこにも残らなくなるか。分からない時は真にする */
export function wouldLoseEverything(summary: SessionSummary): boolean {
  const { type } = summary.exportStatus;
  return type !== "saved" && type !== "conflict";
}

/** 新しい様子を、一覧に入れる。約束：無ければ足し、新しい順（ID の大きい順）を保つ */
export function updateList(
  list: readonly SessionSummary[],
  summary: SessionSummary
): SessionSummary[] {
  const known = list.find((one) => one.id === summary.id);
  if (known && known.rev > summary.rev) {
    return [...list];
  }
  const others = list.filter((one) => one.id !== summary.id);
  return [...others, summary].sort((a, b) => (a.id < b.id ? 1 : -1));
}

/** 録音に使うマイク。選んだもの、無指定なら Windows の既定。つながっていなければ undefined */
export function chosenMic(
  mics: readonly MicInfo[] | null,
  deviceId: string | null
): MicInfo | undefined {
  return mics?.find((mic) => (deviceId ? mic.id === deviceId : mic.isDefault));
}

/** 音声ファイルを取り込めるか。マイクは要らない */
export function canImport(bootstrap: Pick<Bootstrap, "settings" | "models">): boolean {
  return missingForRecording(bootstrap, null).length === 0;
}

/** 録音を始めるのに、まだ足りないもの。マイクを調べている間は、マイクを数えない */
export function missingForRecording(
  { settings, models }: Pick<Bootstrap, "settings" | "models">,
  mics: readonly MicInfo[] | null
): string[] {
  const isModelReady = models.some((m) => m.selected && m.state === "ready");
  return [
    !isModelReady && "モデル",
    mics !== null && !chosenMic(mics, settings.micDeviceId) && "マイク",
    !settings.saveRoot && "保存先",
  ].filter((name) => name !== false);
}
