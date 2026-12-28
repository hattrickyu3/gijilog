import { useState } from "react";

import { toAppError } from "../../domain/minutesDisplay";
import { THIS_DEVICE } from "../../infra/platform";
import type { Settings } from "../../generated/Settings";
import type { TextModelStatus } from "../../generated/TextModelStatus";
import { minutes } from "../../infra/tauriBridge";
import { InlineError } from "../shell/Notices";
import { Switch } from "../shell/Switch";
import { ModelFetch } from "./DownloadBar";
import { SettingRow } from "./SettingRow";
import type { ModelDownload } from "./useModelDownload";

/** 重要な発言を自動で選ぶか。モデルが無くても、録音と文字起こしは使える */
export function HighlightStep({
  isOn,
  model,
  download,
  onChange,
}: {
  readonly isOn: boolean;
  readonly model: TextModelStatus;
  readonly download: ModelDownload;
  readonly onChange: (settings: Settings) => void;
}) {
  const [error, setError] = useState<string | null>(null);

  function turn(pickHighlights: boolean) {
    setError(null);
    minutes
      .updateSettings({ pickHighlights })
      .then(onChange, (reason) => setError(toAppError(reason).message));
  }

  return (
    <SettingRow
      title="重要な発言に印を付ける"
      about={`録音を止めた後に、大事そうな発言を自動で選び、オレンジの印と太字で見せます。計算は${THIS_DEVICE}の中だけで行います。選び方は外れることがあるので、行ごとに付けたり外したりできます。`}
      below={
        <>
          {error && <InlineError message={error} />}
          <ModelFetch target="text" name="文を読むモデル" model={model} download={download} />
        </>
      }
    >
      <Switch label="重要な発言に印を付ける" isOn={isOn} onTurn={turn} />
    </SettingRow>
  );
}
