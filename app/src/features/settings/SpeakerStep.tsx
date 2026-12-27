import { useState } from "react";

import { toAppError } from "../../domain/minutesDisplay";
import type { Settings } from "../../generated/Settings";
import type { SpeakerModelStatus } from "../../generated/SpeakerModelStatus";
import { minutes } from "../../infra/tauriBridge";
import { InlineError } from "../shell/Notices";
import { Switch } from "../shell/Switch";
import { ModelFetch } from "./DownloadBar";
import { SettingRow } from "./SettingRow";
import type { ModelDownload } from "./useModelDownload";

/** 声の似かたで、話者を分けるか。モデルが無くても、録音と文字起こしは使える */
export function SpeakerStep({
  isOn,
  model,
  download,
  onChange,
}: {
  readonly isOn: boolean;
  readonly model: SpeakerModelStatus;
  readonly download: ModelDownload;
  readonly onChange: (settings: Settings) => void;
}) {
  const [error, setError] = useState<string | null>(null);

  function turn(separateSpeakers: boolean) {
    setError(null);
    minutes
      .updateSettings({ separateSpeakers })
      .then(onChange, (reason) => setError(toAppError(reason).message));
  }

  return (
    <SettingRow
      title="話者を分ける"
      about="録音しながら、声の似かたで話者1、話者2のように分けます。誰なのかは分からないので、名前は自分で付けます。短い発言や声が重なった所には、番号が付かないことがあります。声の特徴は録音ごとにメモリの中だけで使い、整理が済んだら捨てます。"
      below={
        <>
          {error && <InlineError message={error} />}
          <ModelFetch target="speaker" name="声を聞き分けるモデル" model={model} download={download} />
        </>
      }
    >
      <Switch label="話者を分ける" isOn={isOn} onTurn={turn} />
    </SettingRow>
  );
}
