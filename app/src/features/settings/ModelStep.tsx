import { useState } from "react";
import { Download, FileDown, LoaderCircle } from "lucide-react";

import { toAppError } from "../../domain/minutesDisplay";
import { DOWNLOAD_NOTE } from "../../domain/outgoing";
import type { ModelStatus } from "../../generated/ModelStatus";
import type { ModelVariant } from "../../generated/ModelVariant";
import { isPhone } from "../../infra/platform";
import { minutes } from "../../infra/tauriBridge";
import { InlineError } from "../shell/Notices";
import { ChoiceBar } from "./ChoiceBar";
import { DownloadBar, ModelStateTag } from "./DownloadBar";
import { SettingRow } from "./SettingRow";
import type { DownloadTarget, ModelDownload } from "./useModelDownload";

const NAMES: Readonly<Record<ModelVariant, string>> = { ternary: "標準", q4: "高精度" };

const megabytes = (bytes: number) => Math.round(bytes / 1024 / 1024);

const isListeningModel = (target: DownloadTarget): target is ModelVariant => target in NAMES;

export function ModelStep({
  models,
  isLocked,
  download,
  onChange,
}: {
  readonly models: readonly ModelStatus[];
  readonly isLocked: boolean;
  readonly download: ModelDownload;
  readonly onChange: (models: ModelStatus[]) => void;
}) {
  const [isImporting, setIsImporting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const selected = models.find((m) => m.selected);

  async function select(variant: ModelVariant) {
    setError(null);
    try {
      onChange(await minutes.selectModel(variant));
    } catch (reason) {
      setError(toAppError(reason).message);
    }
  }

  async function importFile(variant: ModelVariant) {
    setError(null);
    setIsImporting(true);
    try {
      const imported = await minutes.importModel(variant);
      if (imported) {
        onChange(models.map((m) => (m.variant === variant ? imported : m)));
      }
    } catch (reason) {
      setError(toAppError(reason).message);
    } finally {
      setIsImporting(false);
    }
  }

  const fetching = download.running && isListeningModel(download.running.target);
  return (
    <SettingRow
      title="速さと正確さ"
      about="「高精度」は、文字が出るまで少し待つことがあります。録音中は替えられません。"
      tag={
        selected && (
          <ModelStateTag
            state={
              download.running?.target === selected.variant ? "downloading" : selected.state
            }
          />
        )
      }
      below={
        <>
          {error && <InlineError message={error} />}
          {download.error && isListeningModel(download.error.target) && (
            <InlineError message={download.error.message} />
          )}
          {download.running && isListeningModel(download.running.target) && (
            <DownloadBar
              label={`${NAMES[download.running.target]}モデルの取得`}
              download={download}
            />
          )}
          {!fetching && selected && selected.state !== "ready" && (
            <div className="step-actions">
              <button
                type="button"
                className="btn btn-main"
                disabled={isLocked || isImporting || download.running !== null}
                onClick={() => download.start(selected.variant)}
              >
                <Download size={18} strokeWidth={1.9} aria-hidden />
                {NAMES[selected.variant]}モデルを取得する（{megabytes(selected.bytes)}MB）
              </button>
              {!isPhone && (
                <button
                  type="button"
                  className="btn"
                  disabled={isLocked || isImporting}
                  onClick={() => void importFile(selected.variant)}
                >
                  {isImporting ? (
                    <LoaderCircle className="spin" size={18} strokeWidth={1.9} aria-hidden />
                  ) : (
                    <FileDown size={18} strokeWidth={1.9} aria-hidden />
                  )}
                  {isImporting ? "取り込んでいます…" : "手元のファイルを使う"}
                </button>
              )}
              <p className="help">{DOWNLOAD_NOTE}</p>
            </div>
          )}
        </>
      }
    >
      <ChoiceBar
        label="速さと正確さ"
        choices={models.map(({ variant }) => ({ value: variant, name: NAMES[variant] }))}
        chosen={selected?.variant}
        isDisabled={isLocked || isImporting}
        onChoose={(variant) => void select(variant)}
      />
    </SettingRow>
  );
}
