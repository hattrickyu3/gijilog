/** 議事録の画面に出す文字と、送り方の決まり（設計書 8.3）。値を返すだけ */

import type { AppError } from "../generated/AppError";
import type { CoreEvent } from "../generated/CoreEvent";
import type { SegmentView } from "../generated/SegmentView";
import type { SessionSummary } from "../generated/SessionSummary";
import type { SessionState } from "../generated/SessionState";

export type Alert = Extract<CoreEvent, { severity: unknown }>;

/** 録音の位置を 42:18 の形にする。1時間からは 1:42:18。端数は切り捨て */
export function formatClock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds / 60) % 60;
  const two = (value: number) => String(value).padStart(2, "0");
  return `${hours > 0 ? `${hours}:${two(minutes)}` : minutes}:${two(seconds % 60)}`;
}

/** 画面に出す行。話し声が無かった行は出さない */
export function visibleSegments(segments: readonly SegmentView[]): SegmentView[] {
  return segments.filter((segment) => segment.status !== "empty");
}

export interface Lateness {
  readonly count: number;
  readonly ms: number;
}

/** まだ文字になっていない行の数と長さ */
export function lateness(segments: readonly SegmentView[]): Lateness {
  const waiting = segments.filter((s) => s.status === "queued" || s.status === "running");
  return {
    count: waiting.length,
    ms: waiting.reduce((sum, s) => sum + s.endMs - s.startMs, 0),
  };
}

/**
 * 全部の行のうち、文字になった割合（0〜99）。行の長さで数える。
 *
 * 約束：待っている行が無ければ null。残っている間は、100 とは言わない
 */
export function recognizedPercent(segments: readonly SegmentView[]): number | null {
  const waiting = lateness(segments).ms;
  if (waiting === 0) {
    return null;
  }
  const all = segments.reduce((sum, s) => sum + s.endMs - s.startMs, 0);
  return Math.floor(((all - waiting) / all) * 100);
}

/** 残りの長さを「約40秒分」「約12分ぶん」の形にする。2分からは分で書く。約束：0とは書かない */
export function formatRest(ms: number): string {
  const seconds = Math.max(1, Math.round(ms / 1000));
  return seconds < 120 ? `約${seconds}秒分` : `約${Math.round(seconds / 60)}分ぶん`;
}

/** 辞書の言葉で聞き取りが変わった行の、もとの聞き取り。自分で直した行には出さない */
export function originalHearing(line: SegmentView): string | null {
  return line.locked ? null : line.plainText;
}

export interface RelistenPlan {
  /** 聞き直す行の数。話し声の無かった行は数えない */
  readonly lines: number;
  /** そのまま残る、自分で直した行の数 */
  readonly kept: number;
}

export function relistenPlan(segments: readonly SegmentView[]): RelistenPlan {
  const shown = visibleSegments(segments);
  const kept = shown.filter((line) => line.locked).length;
  return { lines: shown.length - kept, kept };
}

export const STATE_LABELS: Readonly<Record<SessionState, string>> = {
  recording: "録音中",
  paused: "一時停止中",
  interrupted: "マイクを探しています",
  finalizing: "仕上げ中",
  ready: "保存済み",
};

/** 名前を付けないまま始めた録音の、仮の名前。Rust 側（UNTITLED）と同じ */
const UNTITLED = "無題の録音";

/** 見出しの欄に出す名前。約束：録音中で、まだ付けていなければ空（停止すると日時の名前が付く） */
export function givenName({ title, state }: Pick<SessionSummary, "title" | "state">): string {
  return isOpenForRecording(state) && title === UNTITLED ? "" : title;
}

/** 停止するまでの間か（一時停止とマイク切れを含む） */
export function isOpenForRecording(state: SessionState): boolean {
  return state === "recording" || state === "paused" || state === "interrupted";
}

/** 音量の並びに残す数。0.1秒ごとに届くので、約2.4秒分 */
export const LEVEL_HISTORY = 24;

/** 音量を右端に足す。約束：長さはいつも LEVEL_HISTORY で、値は0〜1 */
export function pushLevel(history: readonly number[], level: number): number[] {
  const padded = [...Array<number>(LEVEL_HISTORY).fill(0), ...history];
  return [...padded, Math.min(1, Math.max(0, level))].slice(-LEVEL_HISTORY);
}

/** 一番下とみなす、下端からの距離（px） */
const BOTTOM_SLACK = 24;

export interface ScrollView {
  readonly scrollTop: number;
  readonly clientHeight: number;
  readonly scrollHeight: number;
}

export function isAtBottom(view: ScrollView): boolean {
  return view.scrollHeight - view.scrollTop - view.clientHeight <= BOTTOM_SLACK;
}

/**
 * 位置が動いた後も、一番下を見ているとみなすか。
 *
 * 約束：下から離れたとみなすのは、上へ動いた時だけ。一覧の高さが変わって下端がずれただけ
 * なら、見ている場所は変わっていない
 */
export function staysAtBottom(
  wasAtBottom: boolean,
  previousTop: number,
  view: ScrollView
): boolean {
  return isAtBottom(view) || (wasAtBottom && view.scrollTop >= previousTop);
}

/** 自動で下へ送ってよいか。一番下を見ていて、編集中の行が無い時だけ */
export function shouldFollow(wasAtBottom: boolean, isEditing: boolean): boolean {
  return wasAtBottom && !isEditing;
}

/** 受け取ると、前の知らせが済んだことになる組 */
const SETTLES: Readonly<Record<string, readonly string[]>> = {
  MIC_BACK: ["MIC_LOST"],
  MIC_NOT_FOUND: ["MIC_LOST"],
  STORE_SAVED: ["STORE_WRITE_FAILED"],
};

/** 知らせを足す。同じ種類は新しいものに替え、済んだ知らせは消す */
export function addAlert(alerts: readonly Alert[], alert: Alert): Alert[] {
  const settled = [alert.code, ...(SETTLES[alert.code] ?? [])];
  return [...alerts.filter((a) => !settled.includes(a.code)), alert];
}

/** 音が届いて録れ始めたら、マイクの不調と音声の書き込み失敗の知らせを消す */
export function settleAudioAlerts(alerts: readonly Alert[]): readonly Alert[] {
  const isTrouble = (alert: Alert) =>
    alert.severity !== "info" &&
    (alert.code.startsWith("MIC_") || alert.code === "AUDIO_WRITE_FAILED");
  return alerts.some(isTrouble) ? alerts.filter((alert) => !isTrouble(alert)) : alerts;
}

/** 命令の失敗を、画面に出せる形にそろえる */
export function toAppError(reason: unknown): AppError {
  if (typeof reason === "object" && reason !== null && "code" in reason && "message" in reason) {
    return reason as AppError;
  }
  const detail = reason instanceof Error ? reason.message : String(reason);
  return {
    code: "INTERNAL",
    message: `うまくいきませんでした。もう一度試してください（${detail}）`,
    retryable: true,
  };
}
