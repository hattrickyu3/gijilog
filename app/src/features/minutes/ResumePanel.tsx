import { useEffect, useState } from "react";
import { MicOff, Play } from "lucide-react";

import { toAppError } from "../../domain/minutesDisplay";
import type { MicInfo } from "../../generated/MicInfo";
import { minutes } from "../../infra/tauriBridge";

/** 止まっている録音を続けるための欄。別のマイクは、人がここで選んだ時だけ使う */
export function ResumePanel({
  isInterrupted,
  isBusy,
  onResume,
  onError,
}: {
  readonly isInterrupted: boolean;
  readonly isBusy: boolean;
  /** null は、それまでと同じマイク */
  readonly onResume: (deviceId: string | null) => void;
  readonly onError: (message: string) => void;
}) {
  const [mics, setMics] = useState<readonly MicInfo[]>([]);
  const [chosen, setChosen] = useState("");

  function refresh() {
    minutes.listMics().then(setMics, (reason) => onError(toAppError(reason).message));
  }
  useEffect(refresh, []);

  return (
    <div className="resume-panel">
      {isInterrupted && (
        <p className="resume-note">
          <MicOff size={18} strokeWidth={1.8} aria-hidden />
          同じマイクを探しています。挿し直すと、自動で録音が続きます。
        </p>
      )}
      <label className="field">
        <span className="field-label">続きに使うマイク</span>
        <select value={chosen} onFocus={refresh} onChange={(e) => setChosen(e.target.value)}>
          <option value="">今までと同じマイク</option>
          {mics.map((mic) => (
            <option key={mic.id} value={mic.id}>
              {mic.name}
            </option>
          ))}
        </select>
      </label>
      <button
        type="button"
        className="btn btn-main"
        disabled={isBusy}
        onClick={() => onResume(chosen || null)}
      >
        <Play size={18} strokeWidth={1.8} aria-hidden />
        <span>録音を再開</span>
      </button>
    </div>
  );
}
