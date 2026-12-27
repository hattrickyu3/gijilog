import { useEffect, useState } from "react";
import { CircleCheck, Link, Trash2 } from "lucide-react";

import { BEFORE_TURNING_ON, PEERS, readLine } from "../../domain/aiLink";
import { toAppError } from "../../domain/minutesDisplay";
import { formatWhen } from "../../domain/notes";
import type { AiLinkView } from "../../generated/AiLinkView";
import type { AiPeerKind } from "../../generated/AiPeerKind";
import type { AiPeerView } from "../../generated/AiPeerView";
import { minutes } from "../../infra/tauriBridge";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";
import { Switch } from "../shell/Switch";
import { SettingRow } from "./SettingRow";

/**
 * 利用者が使っている AI に、議事録を読ませて要約を書かせる設定。
 *
 * 約束：説明の窓で「オンにする」を押すまで、オンにしない
 */
export function AiLinkStep({ onTurned }: { readonly onTurned: (isOn: boolean) => void }) {
  const [link, setLink] = useState<AiLinkView | null>(null);
  const [isAsking, setIsAsking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const fail = (reason: unknown) => setError(toAppError(reason).message);
  const refresh = () => minutes.aiLink().then(setLink, fail);
  useEffect(() => {
    void refresh();
    // AI の画面から戻ってきた時に、最後に読んだ日時と記録を新しくする
    const again = () => void refresh();
    window.addEventListener("focus", again);
    return () => window.removeEventListener("focus", again);
  }, []);

  async function turn(isOn: boolean) {
    setIsAsking(false);
    setError(null);
    try {
      await minutes.turnAiLink(isOn);
      onTurned(isOn);
    } catch (reason) {
      fail(reason);
    }
    await refresh();
  }

  if (!link) {
    return error && <InlineError message={error} />;
  }
  return (
    <>
      <SettingRow
        title="つないだ AI に議事録を読ませる"
        about="ふだん使っている AI に「昨日の会議を要約して、ぎじログに保存して」のように頼めます。使う間は、ぎじログを開いておいてください。"
        below={error && <InlineError message={error} />}
      >
        <Switch
          label="つないだ AI に議事録を読ませる"
          isOn={link.isOn}
          onTurn={(isOn) => (isOn ? setIsAsking(true) : void turn(false))}
        />
      </SettingRow>
      {PEERS.map((peer) => (
        <PeerRow
          key={peer.kind}
          {...peer}
          canConnect={link.isOn}
          peer={link.peers.find(({ kind }) => kind === peer.kind) ?? null}
          onChanged={refresh}
        />
      ))}
      <SettingRow
        title="AI が読んだ記録"
        about="新しい順に10件です。議事録ごとの記録は、その議事録の画面で見られます。"
        below={
          link.recentReads.length > 0 && (
            <ul className="ai-reads">
              {link.recentReads.map((read, at) => (
                <li key={at}>{readLine(read)}</li>
              ))}
            </ul>
          )
        }
      >
        {link.recentReads.length === 0 && <span>まだありません</span>}
      </SettingRow>
      {isAsking && (
        <Dialog title="AI とつなぐ" onClose={() => setIsAsking(false)}>
          {BEFORE_TURNING_ON.map((text) => (
            <p key={text}>{text}</p>
          ))}
          <div className="dialog-actions">
            <button type="button" className="btn" autoFocus onClick={() => setIsAsking(false)}>
              やめる
            </button>
            <button type="button" className="btn btn-main" onClick={() => void turn(true)}>
              <Link size={18} strokeWidth={1.8} aria-hidden />
              <span>オンにする</span>
            </button>
          </div>
        </Dialog>
      )}
    </>
  );
}

/** 相手の種類1つ。同じ種類は1つだけつなげる */
function PeerRow({
  kind,
  name,
  how,
  next,
  canConnect,
  peer,
  onChanged,
}: {
  readonly kind: AiPeerKind;
  readonly name: string;
  readonly how: string;
  readonly next: string;
  readonly canConnect: boolean;
  /** つないであれば、その様子 */
  readonly peer: AiPeerView | null;
  readonly onChanged: () => Promise<unknown>;
}) {
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  /** 今つないだところか。貼る文字があれば、コピーに失敗しても写せるように出す */
  const [made, setMade] = useState<{
    readonly paste: string | null;
    readonly isCopied: boolean;
  } | null>(null);

  async function change(action: () => Promise<void>) {
    setIsBusy(true);
    setError(null);
    setMade(null);
    try {
      await action();
    } catch (reason) {
      setError(toAppError(reason).message);
    }
    await onChanged();
    setIsBusy(false);
  }

  const connect = () =>
    change(async () => {
      const paste = await minutes.connectAi(kind);
      const isCopied =
        paste !== null &&
        (await navigator.clipboard.writeText(paste).then(
          () => true,
          () => false
        ));
      setMade({ paste, isCopied });
    });

  return (
    <SettingRow
      title={name}
      tag={
        peer && (
          <span className="tag text-ok">
            <CircleCheck size={18} strokeWidth={2} aria-hidden />
            つないであります
          </span>
        )
      }
      about={
        peer
          ? `${formatWhen(peer.connectedAt)}につなぎました。${
              peer.lastReadAt ? `最後に読んだのは${formatWhen(peer.lastReadAt)}です。` : "まだ読んでいません。"
            }`
          : how
      }
      below={
        <>
          {error && <InlineError message={error} />}
          {made && (
            <p className="help" role="status">
              {made.isCopied && "コピーしました。"}
              {next}
            </p>
          )}
          {made?.paste && <pre>{made.paste}</pre>}
        </>
      }
    >
      {peer && (
        <button
          type="button"
          className="btn btn-danger"
          title="この相手は、もう読めなくなります。AI の側に入れた物は、AI の画面で消します"
          disabled={isBusy}
          onClick={() => void change(() => minutes.disconnectAi(kind).then(() => undefined))}
        >
          <Trash2 size={18} strokeWidth={1.8} aria-hidden />
          <span>消す</span>
        </button>
      )}
      <button
        type="button"
        className="btn"
        title={canConnect ? undefined : "先に、いちばん上のスイッチをオンにします"}
        disabled={isBusy || !canConnect}
        onClick={() => void connect()}
      >
        <Link size={18} strokeWidth={1.8} aria-hidden />
        <span>{peer ? "つなぎ直す" : "つなぐ"}</span>
      </button>
    </SettingRow>
  );
}
