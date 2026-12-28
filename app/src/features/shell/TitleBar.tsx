import { useEffect, useState, type ReactNode } from "react";
import { ArrowLeft, Copy, Minus, Square, X } from "lucide-react";

import icon from "../../assets/app-icon.png";
import { isPhone } from "../../infra/platform";
import {
  closeWindow,
  isTauriRuntime,
  minimizeWindow,
  toggleMaximizeWindow,
  watchMaximized,
} from "../../infra/tauriBridge";

/**
 * 窓の一番上の帯。左にメニューか「戻る」とアイコン、右に最小化・最大化・閉じる。アプリの名前の文字は出さない。
 *
 * 約束：押すものの無い所をつかむと窓を動かせ、2回続けて押すと最大になる
 */
export function TitleBar({
  lead,
  children,
}: {
  readonly lead: ReactNode;
  /** 帯の中央に置くもの（一覧の検索） */
  readonly children?: ReactNode;
}) {
  return (
    <header className="tbar">
      {lead}
      <div className="tbar-icon" data-tauri-drag-region>
        <img src={icon} width={22} height={22} alt="" data-tauri-drag-region />
      </div>
      {children}
      <div className="tbar-drag" data-tauri-drag-region />
      <WindowButtons />
    </header>
  );
}

/** 一覧ではない画面の左上 */
export function BackButton({ onBack }: { readonly onBack: () => void }) {
  return (
    <button
      type="button"
      className="tbtn"
      aria-label="一覧へ戻る"
      title="一覧へ戻る"
      onClick={onBack}
    >
      <ArrowLeft size={18} strokeWidth={1.9} aria-hidden />
    </button>
  );
}

/** 最小化・最大化・閉じる。スマホには窓が無いので、何も出さない。Windows の窓と同じく、Tab では止まらない（Alt+F4 などで動かせる） */
export const WindowButtons = isPhone ? () => null : CaptionButtons;

function CaptionButtons() {
  const [isMaximized, setIsMaximized] = useState(false);
  useEffect(() => (isTauriRuntime() ? watchMaximized(setIsMaximized) : undefined), []);
  const sizeLabel = isMaximized ? "元の大きさに戻す" : "最大化";
  return (
    <div className="cap">
      <button
        type="button"
        className="tbtn"
        tabIndex={-1}
        aria-label="最小化"
        title="最小化"
        onClick={() => void minimizeWindow()}
      >
        <Minus size={15} strokeWidth={1.5} aria-hidden />
      </button>
      <button
        type="button"
        className="tbtn"
        tabIndex={-1}
        aria-label={sizeLabel}
        title={sizeLabel}
        onClick={() => void toggleMaximizeWindow()}
      >
        {isMaximized ? (
          <Copy className="restore" size={14} strokeWidth={1.5} aria-hidden />
        ) : (
          <Square size={13} strokeWidth={1.5} aria-hidden />
        )}
      </button>
      <button
        type="button"
        className="tbtn tbtn-close"
        tabIndex={-1}
        aria-label="閉じる"
        title="閉じる"
        onClick={() => void closeWindow()}
      >
        <X size={16} strokeWidth={1.5} aria-hidden />
      </button>
    </div>
  );
}
