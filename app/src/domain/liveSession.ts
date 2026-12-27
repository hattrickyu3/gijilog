/**
 * 画面が持つ議事録1件と、届く知らせの突き合わせ（設計書 7.5「同期の決まり」）。
 * 値を返すだけで、画面にも Tauri にも触らない。
 */

import type { CoreEvent } from "../generated/CoreEvent";
import type { HighlightView } from "../generated/HighlightView";
import type { MemoView } from "../generated/MemoView";
import type { RuleView } from "../generated/RuleView";
import type { SectionHintView } from "../generated/SectionHintView";
import type { SectionView } from "../generated/SectionView";
import type { SentTextView } from "../generated/SentTextView";
import type { SegmentView } from "../generated/SegmentView";
import type { SessionSummary } from "../generated/SessionSummary";
import type { SessionView } from "../generated/SessionView";
import type { SpeakerProgress } from "../generated/SpeakerProgress";
import type { SummaryView } from "../generated/SummaryView";
import type { TextProgress } from "../generated/TextProgress";
import { receiveSegment, replaceSegments, type MinutesState } from "./segmentDraft";

export type SegmentUpserted = Extract<CoreEvent, { segment: unknown }>;
export type SessionUpdated = Extract<CoreEvent, { summary: unknown }>;
/** 番号（rev）つきの変更。番号の抜けで、取りこぼしに気づける */
export type Change = SegmentUpserted | SessionUpdated;

export interface LoadedSession {
  readonly summary: SessionSummary;
  readonly minutes: MinutesState;
  readonly sections: readonly SectionView[];
  /** 区切りの候補。人が認めるまで、区切りではない */
  readonly sectionHints: readonly SectionHintView[];
  /** 当てている一括修正。当てた順 */
  readonly rules: readonly RuleView[];
  /** 話者を分ける進み具合 */
  readonly speakerProgress: SpeakerProgress;
  /** 重要な発言を選ぶ進み具合 */
  readonly textProgress: TextProgress;
  readonly highlights: readonly HighlightView[];
  /** 人が重要な発言から外した行 */
  readonly droppedHighlightIds: readonly string[];
  readonly summaries: readonly SummaryView[];
  /** 外へ文字を送った記録 */
  readonly sentTexts: readonly SentTextView[];
  /** 自分のメモ。時刻の順 */
  readonly memos: readonly MemoView[];
  /** 書き出した音声が、再生できる形で今もあるか */
  readonly audioAvailable: boolean;
  /** 新しい版のアプリが作った議事録。見るだけで、変えられない */
  readonly readOnly: boolean;
}

/**
 * 約束：
 *   - needsLoad が真の間に届いた変更は、捨てずに waiting へ溜める
 *   - loaded の minutes.rev までの変更は、すべて当たっている
 */
export interface SessionFeed {
  readonly loaded: LoadedSession | null;
  /** 全体を取り直す必要がある。最初も真 */
  readonly needsLoad: boolean;
  readonly waiting: readonly Change[];
}

export const EMPTY_FEED: SessionFeed = { loaded: null, needsLoad: true, waiting: [] };

/**
 * 変更を1つ受け取る。
 *
 * 約束：手元以下の番号は捨てる。ちょうど +1 なら当てる。2以上飛んだら、「全体を取り直して」と
 * 言われたら、または要約や重要な発言のある議事録の本文が変わったら、needsLoad を真にする
 */
export function receiveChange(feed: SessionFeed, change: Change): SessionFeed {
  if (feed.needsLoad || !feed.loaded) {
    return { ...feed, waiting: [...feed.waiting, change] };
  }
  const { minutes } = feed.loaded;
  if ("segment" in change) {
    const received = receiveSegment(minutes, change);
    switch (received.type) {
      case "ignored":
        return feed;
      case "outOfSync":
        return { ...feed, needsLoad: true, waiting: [change] };
      case "applied":
        return {
          ...feed,
          loaded: { ...feed.loaded, minutes: received.state },
          needsLoad: hasNotesOnText(feed.loaded) && changesText(minutes, change.segment),
        };
    }
  }
  if (change.rev <= minutes.rev) {
    return feed;
  }
  if (change.rev > minutes.rev + 1 || change.reload) {
    return { ...feed, needsLoad: true, waiting: [change] };
  }
  return {
    ...feed,
    loaded: {
      ...feed.loaded,
      summary: change.summary,
      minutes: { ...minutes, rev: change.rev },
    },
  };
}

/** 本文から作った物があるか。本文が変わると「古い」の印や抜き出した文も変わるが、行の知らせには載らない */
function hasNotesOnText(session: LoadedSession): boolean {
  const { summaries, highlights, textProgress, sections, sectionHints } = session;
  return (
    summaries.length > 0 ||
    highlights.length > 0 ||
    textProgress !== "notStarted" ||
    [...sections, ...sectionHints].some((place) => place.quotes.length > 0)
  );
}

function changesText({ segments }: MinutesState, changed: SegmentView): boolean {
  return segments.find((line) => line.id === changed.id)?.text !== changed.text;
}

/** 届いた番号に抜けが無くても、全体を取り直させる（音声ファイルの有無は、知らせに載らない） */
export function askReload(feed: SessionFeed): SessionFeed {
  return { ...feed, needsLoad: true };
}

/** 下書きだけを変える。読み込む前なら何もしない */
export function changeDraft(
  feed: SessionFeed,
  change: (minutes: MinutesState) => MinutesState
): SessionFeed {
  return feed.loaded
    ? { ...feed, loaded: { ...feed.loaded, minutes: change(feed.loaded.minutes) } }
    : feed;
}

/**
 * 取り直した全体を入れ、待たせていた変更を番号の順に当てる。編集中の下書きは残す。
 *
 * 約束：手元より古い全体は使わない
 */
export function loadSession(feed: SessionFeed, view: SessionView): SessionFeed {
  const {
    segments,
    sections,
    sectionHints,
    rules,
    speakerProgress,
    textProgress,
    highlights,
    droppedHighlightIds,
    summaries,
    sentTexts,
    memos,
    audioAvailable,
    readOnly,
    ...summary
  } = view;
  const current = feed.loaded?.minutes ?? { rev: -1, segments: [], draft: null };
  const loaded =
    feed.loaded && view.rev < current.rev
      ? feed.loaded
      : {
          summary,
          minutes: replaceSegments(current, { rev: view.rev, segments }),
          sections,
          sectionHints,
          rules,
          speakerProgress,
          textProgress,
          highlights,
          droppedHighlightIds,
          summaries,
          sentTexts,
          memos,
          audioAvailable,
          readOnly,
        };
  const start: SessionFeed = { loaded, needsLoad: false, waiting: [] };
  return [...feed.waiting].sort((a, b) => a.rev - b.rev).reduce(receiveChange, start);
}
