/** 重要な発言と要約の見せ方（設計書 Phase 2 の 7.4・7.5）。値を返すだけ */

import type { HighlightView } from "../generated/HighlightView";
import type { SummaryScope } from "../generated/SummaryScope";
import type { SummaryView } from "../generated/SummaryView";
import type { TextProgress } from "../generated/TextProgress";

/** 道具の列に出すもの。`again` は、選んだ後で本文が変わった時 */
export type HighlightTool = "none" | "pick" | "again" | "working";

/** 約束：録音中と、見るだけの議事録と、文字の無い議事録には出さない */
export function highlightTool(session: {
  readonly progress: TextProgress;
  readonly isReady: boolean;
  readonly readOnly: boolean;
  readonly hasText: boolean;
}): HighlightTool {
  const { progress, isReady, readOnly, hasText } = session;
  if (!isReady || readOnly || !hasText) {
    return "none";
  }
  switch (progress) {
    case "notStarted":
      return "pick";
    case "old":
      return "again";
    case "working":
      return "working";
    case "done":
      return "none";
  }
}

/** 行の印。`auto` は自動で選ばれた行、`kept` は人が入れた行 */
export type LineMark = "auto" | "kept" | null;

/** 約束：一覧に出ている行にだけ印が付く */
export function lineMarks(highlights: readonly HighlightView[]): ReadonlyMap<string, LineMark> {
  return new Map(highlights.map((one) => [one.segmentId, one.isKept ? "kept" : "auto"]));
}

/** 「元に戻す」で送る値。約束：人が決めていなかった行は、自動に任せる（null）に戻す */
export function choiceBefore(
  lineId: string,
  highlights: readonly HighlightView[],
  droppedIds: readonly string[]
): boolean | null {
  if (droppedIds.includes(lineId)) {
    return false;
  }
  return highlights.some((one) => one.segmentId === lineId && one.isKept) ? true : null;
}

const scopeKey = (scope: SummaryScope) =>
  scope.type === "section" ? `section:${scope.id}` : scope.type;

/** その場所の要約。無ければ null */
export function summaryOf(
  summaries: readonly SummaryView[],
  scope: SummaryScope
): SummaryView | null {
  return summaries.find((one) => scopeKey(one.scope) === scopeKey(scope)) ?? null;
}

/** 記録の時刻を 12月25日 10:30 の形にする。読めない時刻は、そのまま出す */
export function formatWhen(at: string): string {
  const found = /^\d{4}-(\d{2})-(\d{2})T(\d{2}:\d{2})/.exec(at);
  return found ? `${Number(found[1])}月${Number(found[2])}日 ${found[3]}` : at;
}
