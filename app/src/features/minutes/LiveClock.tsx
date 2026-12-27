import { formatClock, STATE_LABELS } from "../../domain/minutesDisplay";
import type { SessionSummary } from "../../generated/SessionSummary";
import { LevelBars } from "./LevelBars";
import { useRecordingLevel } from "./useRecordingLevel";

/** 録音の今の長さ（ミリ秒）。録音していなければ、記録の長さ */
export function useElapsed({ id, durationMs }: SessionSummary): number {
  return Math.max(useRecordingLevel(id)?.elapsedMs ?? 0, durationMs);
}

/** 録音の様子と時計。録音が進んでいる間だけ、四角い印がゆっくり明滅する */
export function LiveClock({
  summary,
  showsLevel = false,
}: {
  readonly summary: SessionSummary;
  /** 音量も添えるか。録音の画面では、マイクの横に別に出す */
  readonly showsLevel?: boolean;
}) {
  const elapsed = useElapsed(summary);
  const isRecording = summary.state === "recording";
  return (
    <div className="live">
      <span className={`live-on ${isRecording ? "live-beat" : ""}`}>
        <i aria-hidden />
        {STATE_LABELS[summary.state]}
      </span>
      {showsLevel && isRecording && <MicLevel sessionId={summary.id} />}
      <time>{formatClock(elapsed)}</time>
    </div>
  );
}

/** 録音中のマイクの音量 */
export function MicLevel({ sessionId }: { readonly sessionId: string }) {
  return <LevelBars level={useRecordingLevel(sessionId)} label="マイクの音量" />;
}
