import { useEffect, useState } from "react";
import { ChevronDown, Mic } from "lucide-react";

import { toAppError } from "../../domain/minutesDisplay";
import { isPhone } from "../../infra/platform";
import { minutes, onAppEvents } from "../../infra/tauriBridge";
import { useMics } from "../settings/useMics";
import { MicLevel } from "./LiveClock";

/** 「切り替えました」を出しておく長さ（ミリ秒） */
const SAID_MS = 3000;

/**
 * 録音中のマイク選び。すぐ右の音量の棒で、選んだマイクに声が届いているか確かめられる。
 *
 * 約束：この録音だけのマイクを替える。設定の「使うマイク」は変えない。開けないマイクを選んだ時は、
 * 今のマイクのまま録音が続き、欄の表示も今のマイクに戻る
 */
export function MicPicker({
  sessionId,
  onError,
}: {
  readonly sessionId: string;
  readonly onError: (message: string | null) => void;
}) {
  const { mics, refresh } = useMics();
  const [current, setCurrent] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  const [saidAt, setSaidAt] = useState<number | null>(null);

  const ask = () =>
    minutes.recordingMic(sessionId).then(setCurrent, () => undefined /* 止めた直後など */);
  useEffect(() => {
    void ask();
    // マイクが抜けて戻った時など、録音の側で替わることもある
    return onAppEvents({
      "app:alert": ({ code }) => {
        if (code.startsWith("MIC_")) {
          void ask();
          refresh();
        }
      },
    }).stop;
  }, [sessionId]);

  useEffect(() => {
    if (saidAt !== null) {
      const timer = setTimeout(() => setSaidAt(null), SAID_MS);
      return () => clearTimeout(timer);
    }
  }, [saidAt]);

  async function choose(deviceId: string) {
    onError(null);
    setIsBusy(true);
    try {
      await minutes.switchMic(sessionId, deviceId);
      setSaidAt(Date.now());
    } catch (reason) {
      onError(toAppError(reason).message);
    } finally {
      await ask();
      setIsBusy(false);
    }
  }

  // スマホのマイクは1つで、選ぶ物が無い
  if (isPhone) {
    return <MicLevel sessionId={sessionId} />;
  }
  const isKnown = mics?.some((mic) => mic.id === current) ?? false;
  return (
    <>
      <label className="mic" title="この録音に使うマイクを選ぶ">
        <Mic size={16} strokeWidth={1.9} aria-hidden />
        <select
          aria-label="使うマイク"
          value={current ?? ""}
          disabled={isBusy || mics === null || current === null}
          onChange={(event) => void choose(event.target.value)}
        >
          {!isKnown && <option value={current ?? ""}>マイクを調べています…</option>}
          {mics?.map((mic) => (
            <option key={mic.id} value={mic.id}>
              {mic.name}
            </option>
          ))}
        </select>
        <ChevronDown size={16} strokeWidth={1.9} aria-hidden />
      </label>
      <MicLevel sessionId={sessionId} />
      <span className="mic-said" role="status">
        {saidAt !== null && "切り替えました"}
      </span>
    </>
  );
}
