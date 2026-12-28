import { useState } from "react";

import { toAppError } from "../../domain/minutesDisplay";
import type { SessionView } from "../../generated/SessionView";
import { minutes } from "../../infra/tauriBridge";

export interface AudioImport {
  /** 取り込んでいなければ null。ファイルを選んでいる間は、percent が null */
  readonly running: { readonly percent: number | null; readonly isCancelling: boolean } | null;
  readonly start: () => void;
  readonly cancel: () => void;
}

/** 音声ファイルの取り込み。画面を切り替えても続くよう、アプリ全体で1つだけ持つ。同時に取り込むのは1つ */
export function useAudioImport({
  onStarted,
  onImported,
  onFailed,
}: {
  readonly onStarted: () => void;
  readonly onImported: (view: SessionView) => void;
  readonly onFailed: (message: string) => void;
}): AudioImport {
  const [running, setRunning] = useState<AudioImport["running"]>(null);
  const fail = (reason: unknown) => onFailed(toAppError(reason).message);

  async function start() {
    onStarted();
    setRunning({ percent: null, isCancelling: false });
    try {
      const view = await minutes.importAudio((percent) =>
        setRunning((shown) => shown && { ...shown, percent })
      );
      if (view) {
        onImported(view);
      }
    } catch (reason) {
      fail(reason);
    } finally {
      setRunning(null);
    }
  }

  function cancel() {
    setRunning((shown) => shown && { ...shown, isCancelling: true });
    minutes.cancelAudioImport().catch(fail);
  }

  return { running, start: () => void start(), cancel };
}
