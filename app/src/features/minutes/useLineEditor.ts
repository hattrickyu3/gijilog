import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { DraftSaver, type SaveStatus } from "../../domain/draftSaver";
import type { LoadedSession } from "../../domain/liveSession";
import { nextLineId } from "../../domain/minutesRows";
import { closeDraft, openDraft, typeDraft } from "../../domain/segmentDraft";
import type { SegmentReply } from "../../generated/SegmentReply";
import type { SegmentView } from "../../generated/SegmentView";
import { minutes } from "../../infra/tauriBridge";
import type { SessionFeedHandle } from "./useSessionFeed";

const IDLE: SaveStatus = { type: "idle" };

export interface LineEditor {
  readonly status: SaveStatus;
  /** 編集を始める。別の行を編集していたら、先にそれを保存する */
  readonly open: (lineId: string) => void;
  readonly type: (text: string) => void;
  readonly setComposing: (isComposing: boolean) => void;
  /** 今の文字をすぐ送る。欄は開いたまま */
  readonly saveNow: () => void;
  /** 保存して閉じる。toNext なら次の行を開く。保存できなければ閉じない */
  readonly finish: (toNext: boolean) => void;
  /** 編集を始める前に戻して閉じる */
  readonly cancel: () => void;
}

/** 議事録の1行を、その場で直す（設計書 8.4） */
export function useLineEditor(
  sessionId: string,
  session: LoadedSession,
  feed: Pick<SessionFeedHandle, "receive" | "changeDraft">,
  /** 画面を離れる時の保存に失敗した。打った文字を渡す */
  onLost: (text: string) => void,
  /** 文字を変えて、保存して閉じた */
  onChanged: (lineId: string) => void,
  /** 今、画面に出している行か。次の行へ進む時に、出していない行を飛ばす */
  isShown: (line: SegmentView) => boolean
): LineEditor {
  const [status, setStatus] = useState<SaveStatus>(IDLE);
  const saver = useRef<{
    readonly lineId: string;
    readonly openedText: string;
    readonly saver: DraftSaver;
  } | null>(null);
  const goal = useRef<string | null>(null);
  const latest = useRef(session);
  latest.current = session;
  const lost = useRef(onLost);
  lost.current = onLost;
  const changed = useRef(onChanged);
  changed.current = onChanged;
  const shown = useRef(isShown);
  shown.current = isShown;
  const { receive, changeDraft } = feed;

  const start = useCallback(
    (lineId: string) => {
      const line = latest.current.minutes.segments.find((s) => s.id === lineId);
      if (!line || latest.current.readOnly) {
        return;
      }
      const apply = (reply: SegmentReply) => receive({ sessionId, ...reply });
      const current = new DraftSaver(
        { openedText: line.text ?? "", wasLocked: line.locked },
        {
          edit: (text) => minutes.editSegment(sessionId, lineId, text).then(apply),
          revert: () => minutes.revertSegment(sessionId, lineId).then(apply),
        },
        // 閉じた後の行の様子で、今の行の表示を変えない
        (next) => (saver.current?.saver === current || !saver.current) && setStatus(next)
      );
      saver.current = { lineId, openedText: line.text ?? "", saver: current };
      setStatus(IDLE);
      changeDraft((state) => openDraft(state, lineId));
    },
    [sessionId, receive, changeDraft]
  );

  /**
   * 終えられたら欄を閉じ、次に開きたい行（goal）があれば開く。終えられなければ開いたまま。
   * 欄の外を押した時は「閉じる」と「別の行を開く」が続けて来るので、行き先は別に覚えておく
   */
  const leave = useCallback(
    async (end: (saver: DraftSaver) => Promise<boolean>, isCancel = false) => {
      const leaving = saver.current;
      if (!leaving) {
        return;
      }
      const isDone = await end(leaving.saver);
      if (saver.current !== leaving) {
        return;
      }
      const next = goal.current;
      goal.current = null;
      if (isDone) {
        // 取り消した時は、下書きの文字が何であっても元に戻っている
        const text = latest.current.minutes.draft?.text;
        saver.current = null;
        changeDraft(closeDraft);
        if (!isCancel && text !== leaving.openedText) {
          changed.current(leaving.lineId);
        }
        if (next) {
          start(next);
        }
      }
    },
    [changeDraft, start]
  );

  // 画面を離れる時は、残りを送ってから下書きを片づける
  useEffect(
    () => () => {
      const leaving = saver.current;
      saver.current = null;
      if (leaving) {
        const text = latest.current.minutes.draft?.text ?? "";
        void leaving.saver.flush().then((isSaved) => isSaved || lost.current(text));
        changeDraft(closeDraft);
      }
    },
    [changeDraft]
  );

  const actions = useMemo(
    () => ({
      open: (lineId: string) => {
        if (saver.current?.lineId === lineId) {
          return;
        }
        if (saver.current) {
          goal.current = lineId;
          void leave((s) => s.flush());
        } else {
          start(lineId);
        }
      },
      type: (text: string) => {
        saver.current?.saver.type(text);
        changeDraft((state) => (state.draft ? typeDraft(state, text) : state));
      },
      setComposing: (isComposing: boolean) => saver.current?.saver.setComposing(isComposing),
      saveNow: () => void saver.current?.saver.flush(),
      finish: (toNext: boolean) => {
        if (toNext && saver.current) {
          goal.current = nextLineId(
            latest.current.minutes.segments,
            saver.current.lineId,
            shown.current
          );
        }
        void leave((s) => s.flush());
      },
      cancel: () => void leave((s) => s.cancel(), true),
    }),
    [changeDraft, leave, start]
  );
  return { status, ...actions };
}
