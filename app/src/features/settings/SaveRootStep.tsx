import { useEffect, useState } from "react";
import { FolderOpen, FolderPlus } from "lucide-react";

import { formatBytes } from "../../domain/library";
import { toAppError } from "../../domain/minutesDisplay";
import type { SaveRootCheck } from "../../generated/SaveRootCheck";
import { isPhone } from "../../infra/platform";
import { minutes } from "../../infra/tauriBridge";
import { InlineError } from "../shell/Notices";
import { SettingRow } from "./SettingRow";

/** 断られた理由。使えるなら null */
export function refusal(check: SaveRootCheck): string | null {
  if (check.syncService) {
    return `${check.path} は ${check.syncService} と同期しています。音声が外へ出ないよう、別のフォルダを選んでください。`;
  }
  return check.writable ? null : `${check.path} には書き込めません。別のフォルダを選んでください。`;
}

export function SaveRootStep({
  saveRoot,
  onChange,
}: {
  readonly saveRoot: string | null;
  readonly onChange: (saveRoot: string) => void;
}) {
  const [isChoosing, setIsChoosing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [usedBytes, setUsedBytes] = useState<number | null>(null);
  useEffect(() => void minutes.storageUsed().then(setUsedBytes, () => undefined), []);

  async function choose(ask: () => Promise<SaveRootCheck | null>) {
    setError(null);
    setIsChoosing(true);
    try {
      const check = await ask();
      if (check) {
        setError(refusal(check));
        if (check.accepted) {
          onChange(check.path);
        }
      }
    } catch (reason) {
      setError(toAppError(reason).message);
    } finally {
      setIsChoosing(false);
    }
  }

  const used = usedBytes !== null && (
    <SettingRow title="使用量" about="アプリの中の記録と、書き出した音声と議事録の合計です。">
      <b>{formatBytes(usedBytes)}</b>
    </SettingRow>
  );
  if (isPhone && saveRoot) {
    return (
      <>
        <SettingRow
          title="保存先"
          about="録音は、このアプリの中だけに保存します。ほかのアプリからは見えません。外へ取り出す時は、録音を開いて「共有」か「端末に保存」を選びます。アプリを消すと、中の録音も全部消えます。"
        >
          <b>アプリの中</b>
        </SettingRow>
        {used}
      </>
    );
  }

  return (
    <>
      <SettingRow
        title="保存先"
        tag={!saveRoot && <span className="tag text-warn">まだ決めていません</span>}
        about={
          saveRoot
            ? "録音が終わると、ここに「議事録.md」と「音声.wav」ができます。あとから変えても、前の録音は元の場所に残ります。"
            : "録音が終わると、ここに「議事録.md」と「音声.wav」ができます。OneDrive などと同期するフォルダは使えません。"
        }
        below={
          <>
            {saveRoot && (
              <p className="folder" title={saveRoot}>
                {saveRoot}
              </p>
            )}
            {error && <InlineError message={error} />}
          </>
        }
      >
        {!saveRoot && (
          <button
            type="button"
            className="btn btn-main"
            disabled={isChoosing}
            onClick={() => void choose(minutes.useDefaultSaveRoot)}
          >
            <FolderPlus size={18} strokeWidth={1.9} aria-hidden />
            おすすめの場所を使う
          </button>
        )}
        {!isPhone && (
          <button
            type="button"
            className="btn"
            disabled={isChoosing}
            onClick={() => void choose(minutes.pickSaveRoot)}
          >
            <FolderOpen size={18} strokeWidth={1.9} aria-hidden />
            {saveRoot ? "変更" : "フォルダを選ぶ"}
          </button>
        )}
      </SettingRow>
      {used}
    </>
  );
}
