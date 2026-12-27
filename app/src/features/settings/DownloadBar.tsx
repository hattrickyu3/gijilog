import { CircleAlert, CircleCheck, CircleDashed, Download, LoaderCircle, X } from "lucide-react";

import { DOWNLOAD_NOTE } from "../../domain/outgoing";
import type { ModelState } from "../../generated/ModelState";
import { InlineError } from "../shell/Notices";
import type { ModelDownload } from "./useModelDownload";

const STATES: Readonly<Record<ModelState, { label: string; Icon: typeof CircleCheck; tone: string }>> =
  {
    ready: { label: "取り込み済み", Icon: CircleCheck, tone: "text-ok" },
    absent: { label: "まだありません", Icon: CircleDashed, tone: "" },
    downloading: { label: "取得中", Icon: LoaderCircle, tone: "" },
    invalid: { label: "壊れています", Icon: CircleAlert, tone: "text-error" },
  };

/** モデルの様子の印 */
export function ModelStateTag({ state }: { readonly state: ModelState }) {
  const { label, Icon, tone } = STATES[state];
  return (
    <span className={`tag ${tone}`}>
      <Icon size={18} strokeWidth={2} aria-hidden />
      {label}
    </span>
  );
}

/** 声や文を読むモデルの、取得の欄。取り込み済みなら何も出さない */
export function ModelFetch({
  target,
  name,
  model,
  download,
}: {
  readonly target: "speaker" | "text";
  readonly name: string;
  readonly model: { readonly state: ModelState; readonly bytes: number };
  readonly download: ModelDownload;
}) {
  const failed = download.error?.target === target && (
    <InlineError message={download.error.message} />
  );
  if (download.running?.target === target) {
    return <DownloadBar label={`${name}の取得`} download={download} />;
  }
  if (model.state === "ready") {
    return failed;
  }
  return (
    <>
      {failed}
      <div className="step-actions">
        <button
          type="button"
          className="btn"
          disabled={download.running !== null}
          onClick={() => download.start(target)}
        >
          <Download size={18} strokeWidth={1.9} aria-hidden />
          {name}を取得する（{Math.round(model.bytes / 1024 / 1024)}MB）
        </button>
        <ModelStateTag state={model.state} />
        <p className="help">{DOWNLOAD_NOTE}</p>
      </div>
    </>
  );
}

/** 取得の進み具合と、取りやめるボタン */
export function DownloadBar({
  label,
  download,
}: {
  readonly label: string;
  readonly download: ModelDownload;
}) {
  const { running, cancel } = download;
  if (!running) {
    return null;
  }
  const { receivedBytes, totalBytes } = running.progress;
  const percent = totalBytes === 0 ? 0 : Math.floor((receivedBytes / totalBytes) * 100);
  const megabytes = (bytes: number) => Math.floor(bytes / 1024 / 1024);
  return (
    <div className="download">
      <progress aria-label={label} value={percent} max={100} />
      <span className="download-size">
        {receivedBytes === totalBytes && totalBytes > 0
          ? "中身を確かめています…"
          : `${megabytes(receivedBytes)} / ${megabytes(totalBytes)}MB（${percent}%）`}
      </span>
      <button
        type="button"
        className="btn btn-small"
        disabled={running.isCancelling}
        onClick={cancel}
      >
        <X size={18} strokeWidth={1.8} aria-hidden />
        <span>{running.isCancelling ? "取りやめています…" : "取りやめる"}</span>
      </button>
    </div>
  );
}
