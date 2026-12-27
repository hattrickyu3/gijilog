import { useEffect, useState } from "react";

import { toAppError } from "../../domain/minutesDisplay";
import type { MicInfo } from "../../generated/MicInfo";
import { minutes } from "../../infra/tauriBridge";

/** つながっているマイクの一覧。画面へ戻ってきた時にも調べ直す。調べ終わるまで mics は null */
export function useMics(): {
  readonly mics: readonly MicInfo[] | null;
  readonly error: string | null;
  readonly refresh: () => void;
} {
  const [mics, setMics] = useState<readonly MicInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  function refresh() {
    minutes.listMics().then(
      (found) => {
        setMics(found);
        setError(null);
      },
      (reason) => {
        setMics([]);
        setError(toAppError(reason).message);
      }
    );
  }
  useEffect(() => {
    refresh();
    // 挿した後に画面へ戻ってきた時、一覧を新しくする
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);
  return { mics, error, refresh };
}
