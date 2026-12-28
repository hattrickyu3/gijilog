import { useEffect, useState } from "react";
import { AudioLines, RefreshCw, Square } from "lucide-react";

import { toAppError } from "../../domain/minutesDisplay";
import type { MicInfo } from "../../generated/MicInfo";
import type { Settings } from "../../generated/Settings";
import { isPhone } from "../../infra/platform";
import { minutes, onAppEvents } from "../../infra/tauriBridge";
import { LevelBars } from "../minutes/LevelBars";
import { useRecordingLevel } from "../minutes/useRecordingLevel";
import { InlineError } from "../shell/Notices";
import { SettingRow } from "./SettingRow";

export function MicStep({
  mics,
  chosenId,
  isLocked,
  onRefresh,
  onChange,
}: {
  /** null は読み込み中 */
  readonly mics: readonly MicInfo[] | null;
  /** null は機械の既定 */
  readonly chosenId: string | null;
  readonly isLocked: boolean;
  readonly onRefresh: () => void;
  readonly onChange: (settings: Settings) => void;
}) {
  const [isTesting, setIsTesting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const level = useRecordingLevel(null);
  const standard = mics?.find((m) => m.isDefault);
  const isMissing = chosenId !== null && mics !== null && !mics.some((m) => m.id === chosenId);

  // 画面を離れたら、マイクを閉じる
  useEffect(() => () => void minutes.stopMicTest().catch(() => undefined), []);
  // 試している途中でマイクが消えた時は、Rust 側が閉じて知らせてくる
  useEffect(
    () =>
      onAppEvents({
        "app:alert": (alert) => {
          if (alert.sessionId === null && alert.code.startsWith("MIC_")) {
            setIsTesting(false);
          }
        },
      }).stop,
    []
  );

  async function attempt(action: () => Promise<unknown>) {
    setError(null);
    try {
      await action();
    } catch (reason) {
      setIsTesting(false);
      setError(toAppError(reason).message);
    }
  }

  const choose = (id: string) =>
    attempt(async () => {
      const deviceId = id || null;
      onChange(await minutes.updateSettings({ micDeviceId: deviceId }));
      if (isTesting) {
        await minutes.startMicTest(deviceId);
      }
    });

  const toggleTest = () =>
    attempt(async () => {
      if (isTesting) {
        await minutes.stopMicTest();
      } else {
        await minutes.startMicTest(chosenId);
      }
      setIsTesting(!isTesting);
    });

  return (
    <>
      {/* スマホのマイクは1つで、選ぶ物が無い */}
      {!isPhone && (
        <SettingRow
          title="使うマイク"
          about={
            mics?.length === 0
              ? "マイクが見つかりません。つないでから、右のボタンで探し直してください。"
              : "録音を始めた時に使うマイクです。録音中は、録音の画面でその場で替えられます。"
          }
        >
          <select
            className="select"
            aria-label="使うマイク"
            value={chosenId ?? ""}
            disabled={isLocked || mics === null}
            onChange={(e) => void choose(e.target.value)}
          >
            <option value="">
              {mics === null
                ? "調べています…"
                : standard
                  ? `Windows の既定（${standard.name}）`
                  : "Windows の既定（マイクがありません）"}
            </option>
            {isMissing && <option value={chosenId}>前に選んだマイク（つながっていません）</option>}
            {mics?.map((mic) => (
              <option key={mic.id} value={mic.id}>
                {mic.name}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn btn-square"
            aria-label="マイクを探し直す"
            title="マイクを探し直す"
            onClick={onRefresh}
          >
            <RefreshCw size={18} strokeWidth={1.9} aria-hidden />
          </button>
        </SettingRow>
      )}
      <SettingRow
        title="入力の大きさ"
        about="「試す」を押して話し、棒が動けば声が届いています。録音はしません。"
        below={error && <InlineError message={error} />}
      >
        {isTesting && <LevelBars level={level} label="マイク試験の音量" />}
        <button
          type="button"
          className="btn"
          disabled={isLocked || !mics?.length}
          onClick={() => void toggleTest()}
        >
          {isTesting ? (
            <Square size={18} strokeWidth={1.9} aria-hidden />
          ) : (
            <AudioLines size={18} strokeWidth={1.9} aria-hidden />
          )}
          {isTesting ? "やめる" : "試す"}
        </button>
      </SettingRow>
    </>
  );
}
