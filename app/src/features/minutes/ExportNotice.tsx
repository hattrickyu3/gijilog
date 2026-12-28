import { CircleAlert } from "lucide-react";

import { isPhone } from "../../infra/platform";
import type { ExportStatus } from "../../generated/ExportStatus";
import type { OnConflict } from "../../generated/OnConflict";

/** 書き出しが、人の判断を待っている時の選択肢（設計書 6.6・9.4） */
export function ExportNotice({
  status,
  isBusy,
  onExport,
  onOpenFolder,
  onPickSaveRoot,
}: {
  readonly status: ExportStatus;
  readonly isBusy: boolean;
  readonly onExport: (onConflict: OnConflict) => void;
  readonly onOpenFolder: () => void;
  readonly onPickSaveRoot: () => void;
}) {
  if (status.type !== "conflict" && status.type !== "failed") {
    return null;
  }
  const isConflict = status.type === "conflict";
  return (
    <div className={`notice ${isConflict ? "notice-warning" : "notice-error"} export-notice`} role="alert">
      <CircleAlert size={18} strokeWidth={2} aria-hidden />
      <span>
        {isConflict
          ? "議事録.md がアプリの外で変更されています。どちらを残すか選んでください。"
          : `書き出せませんでした。記録はアプリの中に残っています。${status.error.message}`}
      </span>
      <div className="header-actions">
        {isConflict ? (
          <>
            {!isPhone && (
              <button
                type="button"
                className="btn btn-small"
                disabled={isBusy}
                onClick={onOpenFolder}
              >
                フォルダを開いて見る
              </button>
            )}
            <button
              type="button"
              className="btn btn-small"
              disabled={isBusy}
              onClick={() => onExport("overwrite")}
            >
              アプリの内容で上書きする
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="btn btn-small"
              disabled={isBusy}
              onClick={() => onExport("ask")}
            >
              もう一度書き出す
            </button>
            {!isPhone && (
              <button
                type="button"
                className="btn btn-small"
                disabled={isBusy}
                onClick={onPickSaveRoot}
              >
                保存先を選び直す
              </button>
            )}
          </>
        )}
        <button
          type="button"
          className="btn btn-small"
          disabled={isBusy}
          onClick={() => onExport("saveAsNew")}
        >
          別のフォルダに書き出す
        </button>
      </div>
    </div>
  );
}
