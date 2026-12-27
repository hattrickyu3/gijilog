import { useEffect, useReducer, useState } from "react";

import {
  askReload,
  changeDraft,
  EMPTY_FEED,
  loadSession,
  receiveChange,
  type Change,
  type LoadedSession,
  type SessionFeed,
} from "../../domain/liveSession";
import type { MinutesState } from "../../domain/segmentDraft";
import { toAppError } from "../../domain/minutesDisplay";
import type { AppError } from "../../generated/AppError";
import type { SessionView } from "../../generated/SessionView";
import { minutes, onAppEvents } from "../../infra/tauriBridge";

type Action =
  | { readonly type: "reset" }
  | { readonly type: "reload" }
  | { readonly type: "draft"; readonly change: (minutes: MinutesState) => MinutesState }
  | { readonly type: "change"; readonly change: Change }
  | { readonly type: "load"; readonly view: SessionView };

function reduce(feed: SessionFeed, action: Action): SessionFeed {
  switch (action.type) {
    case "reset":
      return EMPTY_FEED;
    case "reload":
      return askReload(feed);
    case "draft":
      return changeDraft(feed, action.change);
    case "change":
      return receiveChange(feed, action.change);
    case "load":
      return loadSession(feed, action.view);
  }
}

export interface SessionFeedHandle {
  readonly session: LoadedSession | null;
  readonly error: AppError | null;
  /** 読み込みに失敗した時に、もう一度読む */
  readonly retry: () => void;
  /** 全体を取り直す。下書きは残る */
  readonly reload: () => void;
  /** 命令の返事を当てる。同じ変更が知らせでも届くが、番号が同じなので二重には当たらない */
  readonly receive: (change: Change) => void;
  /** 下書きだけを変える */
  readonly changeDraft: (change: (minutes: MinutesState) => MinutesState) => void;
}

/** 取り直しても追いつかない時に、続けて頼みすぎないための間（ミリ秒） */
const RELOAD_GAP_MS = 200;

/**
 * 議事録1件を、届く知らせに合わせて新しく保つ。
 *
 * 約束：知らせの受け取りを始めてから、全体を読む（設計書 7.5）
 */
export function useSessionFeed(sessionId: string | null): SessionFeedHandle {
  const [feed, dispatch] = useReducer(reduce, EMPTY_FEED);
  const [listeningTo, setListeningTo] = useState<string | null>(null);
  const [loads, setLoads] = useState(0);
  const [error, setError] = useState<AppError | null>(null);

  useEffect(() => {
    dispatch({ type: "reset" });
    setError(null);
    setLoads(0);
    if (!sessionId) {
      return;
    }
    const receive = (change: Change) => {
      if (change.sessionId === sessionId) {
        dispatch({ type: "change", change });
      }
    };
    const events = onAppEvents({ "segment:upserted": receive, "session:updated": receive });
    let isCurrent = true;
    events.ready
      .then(() => isCurrent && setListeningTo(sessionId))
      .catch((reason) => isCurrent && setError(toAppError(reason)));
    return () => {
      isCurrent = false;
      events.stop();
      setListeningTo(null);
    };
  }, [sessionId]);

  useEffect(() => {
    if (!sessionId || listeningTo !== sessionId || !feed.needsLoad) {
      return;
    }
    let isCurrent = true;
    const timer = setTimeout(
      () => {
        minutes
          .session(sessionId)
          .then((view) => {
            if (isCurrent) {
              dispatch({ type: "load", view });
              setError(null);
              setLoads((count) => count + 1);
            }
          })
          .catch((reason) => isCurrent && setError(toAppError(reason)));
      },
      loads === 0 ? 0 : RELOAD_GAP_MS
    );
    return () => {
      isCurrent = false;
      clearTimeout(timer);
    };
  }, [sessionId, listeningTo, feed.needsLoad, loads]);

  // 行の部品を描き直させないよう、いつも同じ関数を渡す
  const [actions] = useState(() => ({
    retry: () => setLoads((count) => count + 1),
    reload: () => dispatch({ type: "reload" }),
    receive: (change: Change) => dispatch({ type: "change", change }),
    changeDraft: (change: (minutes: MinutesState) => MinutesState) =>
      dispatch({ type: "draft", change }),
  }));
  return { session: feed.loaded, error, ...actions };
}
