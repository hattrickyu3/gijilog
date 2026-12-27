/** 一括修正の確認画面に出すもの（設計書 5.6）。値を返すだけ */

import type { CorrectionHit } from "../generated/CorrectionHit";
import type { SectionView } from "../generated/SectionView";
import type { SegmentView } from "../generated/SegmentView";
import { formatClock } from "./minutesDisplay";
import { rowsOf } from "./minutesRows";

/** 直す言葉の長さの上限。Rust 側（MAX_RULE_CHARS）と同じ */
export const MAX_RULE_CHARS = 100;

export type TextPart =
  | { readonly type: "same"; readonly text: string }
  | { readonly type: "changed" };

/**
 * 直す前の文を、変わる所と変わらない所に分ける。
 *
 * 約束：Rust 側（replace_places）と同じ所を選ぶ。もう直した後の言葉になっている所は変えない
 */
export function changedParts(before: string, from: string, to: string): TextPart[] {
  if (from === "") {
    return [{ type: "same", text: before }];
  }
  const guardsResult = to.includes(from);
  const parts: TextPart[] = [];
  let same = "";
  let rest = before;
  const keep = (length: number) => {
    same += rest.slice(0, length);
    rest = rest.slice(length);
  };
  while (rest !== "") {
    if (guardsResult && rest.startsWith(to)) {
      keep(to.length);
    } else if (rest.startsWith(from)) {
      if (same !== "") {
        parts.push({ type: "same", text: same });
        same = "";
      }
      parts.push({ type: "changed" });
      rest = rest.slice(from.length);
    } else {
      keep(1);
    }
  }
  return same === "" ? parts : [...parts, { type: "same", text: same }];
}

export interface HitCount {
  readonly places: number;
  readonly lines: number;
}

/** 外した行を除いて、実際に変わる所と行の数 */
export function countHits(
  hits: readonly CorrectionHit[],
  excluded: ReadonlySet<string>
): HitCount {
  const kept = hits.filter((hit) => !excluded.has(hit.segmentId));
  return { places: kept.reduce((sum, hit) => sum + hit.places, 0), lines: kept.length };
}

/** 範囲を選ぶ欄の1まとまり。最初の区切りより前は、題名の無いまとまりになる */
export interface LineGroup {
  readonly title: string | null;
  readonly lines: readonly { readonly id: string; readonly label: string }[];
}

/** 選ぶ欄に出す、行の文字の長さ */
const LABEL_CHARS = 24;

/** 行を区切りごとにまとめる。行の無い区切りは出さない */
export function lineGroups(
  segments: readonly SegmentView[],
  sections: readonly SectionView[]
): LineGroup[] {
  const groups: { title: string | null; lines: { id: string; label: string }[] }[] = [
    { title: null, lines: [] },
  ];
  for (const row of rowsOf(segments, sections)) {
    if (row.type === "section") {
      groups.push({ title: row.section.title || formatClock(row.section.atMs), lines: [] });
    } else if (row.type === "line") {
      const text = [...(row.line.text ?? "")].slice(0, LABEL_CHARS).join("");
      const label = `${formatClock(row.line.startMs)}　${text}`;
      groups[groups.length - 1].lines.push({ id: row.line.id, label });
    }
  }
  return groups.filter((group) => group.lines.length > 0);
}
