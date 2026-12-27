/** 話者の一覧と、ある人・ほかの人の分け方（設計書 Phase 2 の 5.3・5.6）。値を返すだけ */

import type { SegmentView } from "../generated/SegmentView";
import type { SpeakerProgress } from "../generated/SpeakerProgress";
import { visibleSegments } from "./minutesDisplay";

/** 誰の声か分からない行に付ける印 */
export const UNKNOWN_SPEAKER = "話者不明";

export interface Speaker {
  /** 番号か名前。同じ文字なら1人とみなす */
  readonly label: string;
  /** その人の行の長さの合計 */
  readonly ms: number;
  /** 名前がまだ無く、自動の番号だけか */
  readonly isAutomatic: boolean;
}

/** 話者の一覧。約束：出てきた順で、重なりは無い。分からない行の長さは、誰にも足さない */
export function speakersOf(segments: readonly SegmentView[]): {
  readonly speakers: readonly Speaker[];
  readonly unknownMs: number;
} {
  const found = new Map<string, Speaker>();
  let unknownMs = 0;
  for (const { speaker, startMs, endMs } of visibleSegments(segments)) {
    if (speaker === null) {
      unknownMs += endMs - startMs;
      continue;
    }
    const { label, source } = speaker;
    const ms = (found.get(label)?.ms ?? 0) + endMs - startMs;
    const isAutomatic = source === "auto" && (found.get(label)?.isAutomatic ?? true);
    found.set(label, { label, ms, isAutomatic });
  }
  return { speakers: [...found.values()], unknownMs };
}

/** 話者の帯の色の数。見た目（detail.css の data-s）と同じ */
export const SPEAKER_COLORS = 6;

/**
 * 話者ごとの帯の色の番号（1〜SPEAKER_COLORS）。
 *
 * 約束：出てきた順に付ける。同じ名前なら同じ色。色の数を超えたら、初めの色から繰り返す
 * （番号や名前の文字も必ず出すので、色だけで見分けることは無い）
 */
export function speakerColors(speakers: readonly Speaker[]): ReadonlyMap<string, number> {
  return new Map(speakers.map(({ label }, index) => [label, (index % SPEAKER_COLORS) + 1]));
}

/** 「この人だけ」か「この人以外」 */
export interface SpeakerFilter {
  readonly label: string;
  readonly side: "only" | "others";
}

/**
 * その行を出すか。
 *
 * 約束：話者の分かる行は「この人だけ」と「この人以外」のちょうど片方に出る。
 * 分からない行は、どちらでも出す（黙って消さない）
 */
export function matchesSpeaker(line: SegmentView, filter: SpeakerFilter | null): boolean {
  if (filter === null || line.speaker === null) {
    return true;
  }
  return (line.speaker.label === filter.label) === (filter.side === "only");
}

/** 選んだ話者が、名前や番号の変更でいなくなったら、絞り込みをやめる */
export function liveFilter(
  filter: SpeakerFilter | null,
  speakers: readonly Speaker[]
): SpeakerFilter | null {
  return filter && speakers.some((speaker) => speaker.label === filter.label) ? filter : null;
}

export interface NamingChoices {
  /** 同じ番号の行ぜんぶに付けられるか */
  readonly all: boolean;
  /** この行だけに付けられるか */
  readonly one: boolean;
}

/** 書いた名前の付け方。約束：空にできるのは、その付け方で人が付けた名前がある時だけ */
export function namingChoices(line: SegmentView, name: string): NamingChoices {
  const source = line.speaker?.source;
  const isEmpty = name.trim() === "";
  return {
    all: line.hasSpeakerNumber && (!isEmpty || source === "named"),
    one: !isEmpty || source === "line",
  };
}

/** 話者について、道具の列に出すもの。録音中は、停止すれば自然に進むので何も出さない */
export function speakerTools(session: {
  readonly progress: SpeakerProgress;
  readonly isReady: boolean;
  readonly canPlay: boolean;
  readonly readOnly: boolean;
}): "none" | "separate" | "working" {
  const { progress, isReady, canPlay, readOnly } = session;
  if (!isReady || readOnly || progress === "settled") {
    return "none";
  }
  if (progress === "working") {
    return "working";
  }
  return canPlay ? "separate" : "none";
}

/** 1分5秒 の形にする。端数は切り捨て */
export function formatLength(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  return seconds < 60 ? `${seconds}秒` : `${Math.floor(seconds / 60)}分${seconds % 60}秒`;
}
