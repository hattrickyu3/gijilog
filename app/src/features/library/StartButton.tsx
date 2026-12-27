import { useState } from "react";
import { LoaderCircle, Mic, Settings2 } from "lucide-react";

import { missingForRecording } from "../../domain/library";
import { toAppError } from "../../domain/minutesDisplay";
import type { Bootstrap } from "../../generated/Bootstrap";
import type { SessionView } from "../../generated/SessionView";
import { minutes } from "../../infra/tauriBridge";
import { useMics } from "../settings/useMics";

/**
 * 録音を始めるボタン。名前もマイクも、始めた後の画面で決める。
 *
 * 約束：足りないものがあって始められない時は、何が足りないかと、設定への行き方をすぐ横に出す
 */
export function StartButton({
  bootstrap,
  onStarted,
  onError,
  onSettings,
}: {
  readonly bootstrap: Bootstrap;
  readonly onStarted: (view: SessionView) => void;
  readonly onError: (message: string | null) => void;
  readonly onSettings: () => void;
}) {
  const [isStarting, setIsStarting] = useState(false);
  const { mics } = useMics();
  const missing = missingForRecording(bootstrap, mics);

  async function start() {
    onError(null);
    setIsStarting(true);
    try {
      onStarted(await minutes.startRecording({ title: "", courseName: null, deviceId: null }));
    } catch (reason) {
      onError(toAppError(reason).message);
      setIsStarting(false);
    }
  }

  return (
    <>
      <button
        type="button"
        className="rec"
        disabled={missing.length > 0 || mics === null || isStarting}
        onClick={() => void start()}
      >
        {isStarting ? (
          <LoaderCircle className="spin" size={22} strokeWidth={2.2} aria-hidden />
        ) : (
          <Mic size={22} strokeWidth={2.2} aria-hidden />
        )}
        {isStarting ? "準備しています…" : "録音を始める"}
      </button>
      {missing.length > 0 && (
        <span className="rec-missing" role="status">
          あと{missing.join("・")}を準備すると、始められます。
          <button type="button" className="btn" onClick={onSettings}>
            <Settings2 size={18} strokeWidth={1.9} aria-hidden />
            設定を開く
          </button>
        </span>
      )}
    </>
  );
}
