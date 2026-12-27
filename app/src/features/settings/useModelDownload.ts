import { useState } from "react";

import { toAppError } from "../../domain/minutesDisplay";
import type { DownloadProgress } from "../../generated/DownloadProgress";
import type { ModelStatus } from "../../generated/ModelStatus";
import type { ModelVariant } from "../../generated/ModelVariant";
import type { SpeakerModelStatus } from "../../generated/SpeakerModelStatus";
import type { TextModelStatus } from "../../generated/TextModelStatus";
import { minutes } from "../../infra/tauriBridge";

/** 取得するもの。聞き取りモデルのどちらかか、声を聞き分けるモデルか、文を読むモデル */
export type DownloadTarget = ModelVariant | "speaker" | "text";

export interface ModelDownload {
  /** 取得していなければ null */
  readonly running: {
    readonly target: DownloadTarget;
    readonly progress: DownloadProgress;
    readonly isCancelling: boolean;
  } | null;
  readonly error: { readonly target: DownloadTarget; readonly message: string } | null;
  readonly start: (target: DownloadTarget) => void;
  readonly cancel: () => void;
}

/** モデルの取得。画面を切り替えても続くよう、アプリ全体で1つだけ持つ。同時に取得するのは1つ */
export function useModelDownload(onFinished: {
  readonly model: (model: ModelStatus) => void;
  readonly speaker: (model: SpeakerModelStatus) => void;
  readonly text: (model: TextModelStatus) => void;
}): ModelDownload {
  const [running, setRunning] = useState<ModelDownload["running"]>(null);
  const [error, setError] = useState<ModelDownload["error"]>(null);
  const fail = (target: DownloadTarget) => (reason: unknown) =>
    setError({ target, message: toAppError(reason).message });

  async function start(target: DownloadTarget) {
    setError(null);
    const progress = { receivedBytes: 0, totalBytes: 0 };
    setRunning({ target, progress, isCancelling: false });
    const show = (next: DownloadProgress) =>
      setRunning((shown) => shown && { ...shown, progress: next });
    try {
      if (target === "speaker") {
        onFinished.speaker(await minutes.downloadSpeakerModel(show));
      } else if (target === "text") {
        onFinished.text(await minutes.downloadTextModel(show));
      } else {
        onFinished.model(await minutes.downloadModel(target, show));
      }
    } catch (reason) {
      fail(target)(reason);
    } finally {
      setRunning(null);
    }
  }

  function cancel() {
    if (running) {
      const { target } = running;
      setRunning({ ...running, isCancelling: true });
      const cancelling =
        target === "speaker"
          ? minutes.cancelSpeakerModelDownload()
          : target === "text"
            ? minutes.cancelTextModelDownload()
            : minutes.cancelModelDownload(target);
      cancelling.catch(fail(target));
    }
  }

  return { running, error, start: (target) => void start(target), cancel };
}
