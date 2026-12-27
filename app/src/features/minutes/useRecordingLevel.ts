import { useEffect, useState } from "react";

import { onAppEvents, type RecordingLevel } from "../../infra/tauriBridge";

/** 音量の知らせを受け取る。sessionId が null ならマイク試験の音量。まだ届いていなければ null */
export function useRecordingLevel(sessionId: string | null): RecordingLevel | null {
  const [level, setLevel] = useState<RecordingLevel | null>(null);
  useEffect(() => {
    setLevel(null);
    const events = onAppEvents({
      "recording:level": (next) => {
        if (next.sessionId === sessionId) {
          setLevel(next);
        }
      },
    });
    return events.stop;
  }, [sessionId]);
  return level;
}
