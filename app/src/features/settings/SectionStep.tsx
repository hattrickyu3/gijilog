import { useState } from "react";

import { toAppError } from "../../domain/minutesDisplay";
import { sectionMethodNote, SECTION_METHODS } from "../../domain/sectionMethods";
import type { SectionMethod } from "../../generated/SectionMethod";
import type { Settings } from "../../generated/Settings";
import type { TextModelStatus } from "../../generated/TextModelStatus";
import { minutes } from "../../infra/tauriBridge";
import { InlineError } from "../shell/Notices";
import { ChoiceBar } from "./ChoiceBar";
import { SettingRow } from "./SettingRow";

/** 区切りの候補の選び方。モデルの取得は、「重要の印」の欄と共通 */
export function SectionStep({
  method,
  model,
  onChange,
}: {
  readonly method: SectionMethod;
  readonly model: TextModelStatus;
  readonly onChange: (settings: Settings) => void;
}) {
  const [error, setError] = useState<string | null>(null);

  function choose(sectionMethod: SectionMethod) {
    setError(null);
    minutes
      .updateSettings({ sectionMethod })
      .then(onChange, (reason) => setError(toAppError(reason).message));
  }

  return (
    <SettingRow
      title="話題の区切り方"
      about={
        <>
          {SECTION_METHODS.map(({ name, about }) => (
            <span key={name} className="setting-line">
              {name}：{about}
            </span>
          ))}
          <span className="setting-line">{sectionMethodNote(method, model.state)}</span>
        </>
      }
      below={error && <InlineError message={error} />}
    >
      <ChoiceBar
        label="話題の区切り方"
        choices={SECTION_METHODS.map(({ method: value, name }) => ({ value, name }))}
        chosen={method}
        onChoose={choose}
      />
    </SettingRow>
  );
}
