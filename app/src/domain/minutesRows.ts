/** 議事録の本文の並べ方と、再生との対応（設計書 8.3）。値を返すだけ */

import type { SectionHintView } from "../generated/SectionHintView";
import type { SectionView } from "../generated/SectionView";
import type { SegmentView } from "../generated/SegmentView";
import { visibleSegments } from "./minutesDisplay";

export type Row =
  | { readonly type: "section"; readonly section: SectionView }
  | { readonly type: "hint"; readonly hint: SectionHintView }
  | { readonly type: "line"; readonly line: SegmentView };

/**
 * 区切りと、区切りの候補を、その時刻の行の前に挟んで並べる。
 *
 * 約束：区切りも候補も、話し声が無かった行と `isShown` が偽の行を除くすべての行も、ちょうど1回ずつ、
 * 時刻の順に出る
 */
export function rowsOf(
  segments: readonly SegmentView[],
  sections: readonly SectionView[],
  hints: readonly SectionHintView[] = [],
  isShown: (line: SegmentView) => boolean = () => true
): Row[] {
  const waiting: { readonly atMs: number; readonly row: Row }[] = [
    ...sections.map((section) => ({ atMs: section.atMs, row: { type: "section", section } as const })),
    ...hints.map((hint) => ({ atMs: hint.atMs, row: { type: "hint", hint } as const })),
  ].sort((a, b) => a.atMs - b.atMs);
  const rows: Row[] = [];
  for (const line of visibleSegments(segments).filter(isShown)) {
    while (waiting.length > 0 && waiting[0].atMs <= line.startMs) {
      rows.push(waiting.shift()!.row);
    }
    rows.push({ type: "line", line });
  }
  return [...rows, ...waiting.map((one) => one.row)];
}

/**
 * すぐ上の行から、同じ人が続けて話しているか。続く間は、話者の名前を省いて帯をつなぐ。
 *
 * 約束：見出しか候補をまたいだら、続きとはみなさない。話者の分からない行は、続きにならない
 */
export function continuesSpeaker(rows: readonly Row[], index: number): boolean {
  const [above, row] = [rows[index - 1], rows[index]];
  return (
    above?.type === "line" &&
    row?.type === "line" &&
    row.line.speaker !== null &&
    row.line.speaker.label === above.line.speaker?.label
  );
}

export interface SectionMoves {
  /** 1行上へ動かした時の時刻。動かせなければ null */
  readonly up: number | null;
  /** 1行下へ動かした時の時刻。動かせなければ null */
  readonly down: number | null;
}

/**
 * 区切りを1行ずつ動かせる先。
 *
 * 約束：動かす先は、いつも行の始まり。ほかの区切りがある行の前と、本文の外には動かさない
 */
export function sectionMoves(rows: readonly Row[], sectionId: string): SectionMoves {
  const index = rows.findIndex((row) => row.type === "section" && row.section.id === sectionId);
  if (index < 0) {
    return { up: null, down: null };
  }
  const isBlocked = (row: Row | undefined) => row === undefined || row.type === "section";
  // 1つ上の行。そのすぐ前にほかの区切りがあれば、そこへは置けない
  const above = rows.slice(0, index).filter((row) => row.type !== "hint");
  const [beforeAbove, up] = [above.at(-2), above.at(-1)];
  // すぐ下の行をまたいだ、その次の行
  const [crossed, down] = rows.slice(index + 1).filter((row) => row.type !== "hint");
  return {
    up: up?.type === "line" && beforeAbove?.type !== "section" ? up.line.startMs : null,
    down: !isBlocked(crossed) && down?.type === "line" ? down.line.startMs : null,
  };
}

/** 候補を出した理由の文 */
export function hintReason(hint: SectionHintView): string {
  switch (hint.reason) {
    case "topic":
      return "話の中身から";
    case "phrase":
      return "話題を変える言い回し";
    case "quiet":
      return `${Math.round(hint.quietMs / 1000)}秒の間`;
  }
}

/** 人が文字を消した行か */
export function isErased(line: SegmentView): boolean {
  return line.locked && line.text === "";
}

/** 次に編集する行。`isShown` が偽の行は飛ばす。最後の行なら null */
export function nextLineId(
  segments: readonly SegmentView[],
  lineId: string,
  isShown: (line: SegmentView) => boolean = () => true
): string | null {
  const lines = visibleSegments(segments).filter((line) => line.id === lineId || isShown(line));
  const index = lines.findIndex((line) => line.id === lineId);
  return index < 0 ? null : (lines[index + 1]?.id ?? null);
}

/** その時刻の所を見せる時の行。約束：その時刻か、その前に始まったうちの最後。無ければ最初の行 */
export function lineNear(segments: readonly SegmentView[], ms: number): SegmentView | null {
  const lines = visibleSegments(segments);
  return lines.findLast((line) => line.startMs <= ms) ?? lines[0] ?? null;
}

/** その時刻に話している行。行と行の間なら null */
export function lineIdAt(segments: readonly SegmentView[], ms: number): string | null {
  const line = visibleSegments(segments).find((s) => s.startMs <= ms && ms < s.endMs);
  return line?.id ?? null;
}

/** 再生の速さの選択肢（設計書 8.3：1〜2倍） */
export const PLAY_SPEEDS = [1, 1.25, 1.5, 2] as const;
/** 再生の音量の上限（%）。録った時のままの大きさ */
export const MAX_VOLUME = 100;
/** 音量（%）を、再生の部品に渡す0〜1の大きさにする。約束：範囲の外の値は、0か1に収める */
export function loudnessOf(volume: number): number {
  return Math.min(1, Math.max(0, volume / MAX_VOLUME));
}
/** 「戻る」で戻る長さ（秒） */
export const REWIND_SECONDS = 5;
