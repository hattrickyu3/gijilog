/**
 * 議事録の行の一覧と、編集中の下書き（設計書 7.5・8.4）。
 * 値を返すだけで、画面にも Tauri にも触らない。
 */

import type { SegmentView } from "../generated/SegmentView";

/** 編集中の1行。認識結果が届いても、ここは変わらない */
export interface Draft {
  readonly segmentId: string;
  /** 今、欄に入っている文字 */
  readonly text: string;
  /** 編集を始めた時に出ていた文字 */
  readonly openedText: string;
}

/**
 * 約束：
 *   - いつでも：下書きを変えられるのは openDraft・typeDraft・closeDraft だけ
 *   - いつでも：segments は startMs の順
 */
export interface MinutesState {
  readonly rev: number;
  readonly segments: readonly SegmentView[];
  readonly draft: Draft | null;
}

export type ReceiveResult =
  | { readonly type: "applied"; readonly state: MinutesState }
  /** もう当てた変更なので捨てた */
  | { readonly type: "ignored"; readonly state: MinutesState }
  /** 変更が抜けている。session_get で全体を取り直す */
  | { readonly type: "outOfSync"; readonly state: MinutesState };

/** 編集を始める。その時の文字を下書きに写す */
export function openDraft(state: MinutesState, segmentId: string): MinutesState {
  const segment = state.segments.find((s) => s.id === segmentId);
  if (!segment) {
    throw new Error("編集する行が見つかりません");
  }
  const text = segment.text ?? "";
  return { ...state, draft: { segmentId, text, openedText: text } };
}

/** 下書きの文字を変える */
export function typeDraft(state: MinutesState, text: string): MinutesState {
  if (!state.draft) {
    throw new Error("編集中の行がありません");
  }
  return { ...state, draft: { ...state.draft, text } };
}

/** 編集を終える。溜まっていた認識結果は、一覧の側に出る */
export function closeDraft(state: MinutesState): MinutesState {
  return { ...state, draft: null };
}

/** 保存を頼む必要があるか。変えずに閉じた時は何も送らない */
export function hasDraftChanged(draft: Draft): boolean {
  return draft.text !== draft.openedText;
}

/**
 * segment:upserted を受け取る。
 *
 * 約束：
 *   - 事後条件：返す状態の draft は、受け取る前と同じもの
 *   - rev が手元以下なら捨てる。ちょうど +1 なら当てる。2以上飛んだら当てずに outOfSync を返す
 */
export function receiveSegment(
  state: MinutesState,
  event: { readonly rev: number; readonly segment: SegmentView }
): ReceiveResult {
  if (event.rev <= state.rev) {
    return { type: "ignored", state };
  }
  if (event.rev > state.rev + 1) {
    return { type: "outOfSync", state };
  }
  const others = state.segments.filter((s) => s.id !== event.segment.id);
  const segments = [...others, event.segment].sort((a, b) => a.startMs - b.startMs);
  return { type: "applied", state: { ...state, rev: event.rev, segments } };
}

/**
 * 取り直した全体（session_get の返事）に、一覧を差し替える。
 *
 * 約束：返す状態の draft は、差し替える前と同じもの。編集中の行が一覧から消えていても残す
 * （人が打った文字を、断りなく捨てない）
 */
export function replaceSegments(
  state: MinutesState,
  whole: { readonly rev: number; readonly segments: readonly SegmentView[] }
): MinutesState {
  const segments = [...whole.segments].sort((a, b) => a.startMs - b.startMs);
  return { ...state, rev: whole.rev, segments };
}

/** その行の欄に出す文字。編集中の行は下書き、ほかは一覧の文字 */
export function visibleText(state: MinutesState, segmentId: string): string | null {
  if (state.draft?.segmentId === segmentId) {
    return state.draft.text;
  }
  return state.segments.find((s) => s.id === segmentId)?.text ?? null;
}
