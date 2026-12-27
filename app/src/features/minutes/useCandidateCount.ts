import { useEffect, useMemo, useState } from "react";

import type { LoadedSession } from "../../domain/liveSession";
import { minutes } from "../../infra/tauriBridge";

/** 直した後、候補を数え直すまでの間（ミリ秒） */
const QUIET_MS = 600;

/** 辞書の候補の数。自分で直した行が変わった時だけ、数え直す */
export function useCandidateCount(session: LoadedSession): {
  readonly count: number;
  readonly refresh: () => void;
} {
  const { id } = session.summary;
  const { segments } = session.minutes;
  const [count, setCount] = useState(0);
  const [asked, setAsked] = useState(0);
  const byHand = useMemo(
    () =>
      segments
        .filter((line) => line.locked)
        .map((line) => `${line.id}${line.text}`)
        .join("\n"),
    [segments]
  );
  useEffect(() => {
    if (byHand === "") {
      setCount(0);
      return;
    }
    let isCurrent = true;
    const timer = setTimeout(() => {
      // 数えられない時は出さない。理由は、窓を開いた時に出る
      minutes.dictionaryCandidates(id).then(
        (found) => isCurrent && setCount(found.length),
        () => isCurrent && setCount(0)
      );
    }, QUIET_MS);
    return () => {
      isCurrent = false;
      clearTimeout(timer);
    };
  }, [id, byHand, asked]);
  return { count, refresh: () => setAsked((n) => n + 1) };
}
