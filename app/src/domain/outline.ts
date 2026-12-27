/** 録音の流れ：話題の並び、時間の目盛り、全文の写し。値を返すだけ */

import type { SectionHintView } from "../generated/SectionHintView";
import type { SectionView } from "../generated/SectionView";
import type { SegmentView } from "../generated/SegmentView";
import { formatClock, visibleSegments } from "./minutesDisplay";
import { rowsOf } from "./minutesRows";

export interface Topic {
  /** start は、最初の区切りより前。hint は、人がまだ認めていない候補 */
  readonly kind: "start" | "section" | "hint";
  readonly atMs: number;
  readonly endMs: number;
  /** 見出しの文字。付けられるものが無ければ空 */
  readonly heading: string;
}

/** 見出しに出す文字。人が付けた題名が先、無ければ本文から抜き出した代表文。どちらも無ければ空 */
export function headingOf(place: Pick<SectionView, "title" | "quotes">): string {
  return place.title || (place.quotes[0] ?? "");
}

/** 見出しに使わなかった代表文。約束：代表文は、見出しかここの、どちらか1か所に必ず出る */
export function quotesBelow(place: Pick<SectionView, "title" | "quotes">): readonly string[] {
  return place.title ? place.quotes : place.quotes.slice(1);
}

/** 初めの1文。句点が無ければ全部 */
function firstSentence(text: string): string {
  return /^[^。？！]*[。？！]?/.exec(text.trim())?.[0] ?? "";
}

/**
 * 話題の並び。
 *
 * 約束：文字のある録音では、先頭は必ず0から始まり、すき間も重なりも無く、終わりまで続く。
 * 文字が無ければ空
 */
export function topicsOf(
  { segments, sections, sectionHints }: {
    readonly segments: readonly SegmentView[];
    readonly sections: readonly SectionView[];
    readonly sectionHints: readonly SectionHintView[];
  },
  durationMs: number
): Topic[] {
  const first = visibleSegments(segments).find((line) => (line.text ?? "").trim() !== "");
  if (!first) {
    return [];
  }
  const places: { kind: Topic["kind"]; atMs: number; heading: string }[] = [
    ...sections.map((one) => ({ kind: "section" as const, atMs: one.atMs, heading: headingOf(one) })),
    ...sectionHints.map((one) => ({
      kind: "hint" as const,
      atMs: one.atMs,
      heading: headingOf({ title: "", quotes: one.quotes }),
    })),
  ].sort((a, b) => a.atMs - b.atMs);
  if (!places[0] || places[0].atMs > first.startMs) {
    places.unshift({ kind: "start", atMs: 0, heading: firstSentence(first.text ?? "") });
  }
  return places.map((place, index) => {
    const atMs = index === 0 ? 0 : place.atMs;
    const next = places[index + 1]?.atMs ?? durationMs;
    return { ...place, atMs, endMs: Math.max(atMs, next) };
  });
}

/** その時刻を含む話題の番号。無ければ -1 */
export function topicAt(topics: readonly Topic[], ms: number): number {
  return topics.findLastIndex((topic) => topic.atMs <= ms);
}

/** 目盛りの間隔の候補（分） */
const TICK_MINUTES = [1, 2, 5, 10, 15, 30, 60, 120, 240] as const;
/** 目盛りは、いちばん多くてこの数 */
const MAX_TICKS = 4;

/** 録音中の時間の目盛り。約束：0から始まり、4つまで。終わりのすぐ近くには置かない */
export function ticksOf(durationMs: number): number[] {
  const step =
    (TICK_MINUTES.find((minutes) => durationMs / (minutes * 60_000) <= MAX_TICKS) ??
      durationMs / 60_000 / MAX_TICKS) * 60_000;
  const ticks: number[] = [];
  for (let at = 0; at <= durationMs * 0.92 && ticks.length < MAX_TICKS; at += step) {
    ticks.push(at);
  }
  return ticks;
}

/**
 * 「全文をコピー」で写す文字。
 *
 * 約束：文字のある行は、時刻の順に全部入る。まだ認めていない候補と、自分のメモは入らない
 */
export function copyText(
  title: string,
  segments: readonly SegmentView[],
  sections: readonly SectionView[]
): string {
  const lines = rowsOf(segments, sections).flatMap((row) => {
    if (row.type === "section") {
      const heading = headingOf(row.section);
      return [`\n■ ${formatClock(row.section.atMs)}${heading && ` ${heading}`}`];
    }
    if (row.type !== "line" || !row.line.text?.trim()) {
      return [];
    }
    const speaker = row.line.speaker ? `${row.line.speaker.label}：` : "";
    return [`${formatClock(row.line.startMs)} ${speaker}${row.line.text}`];
  });
  return [title, "", ...lines].join("\n").replace(/\n{3,}/g, "\n\n");
}
