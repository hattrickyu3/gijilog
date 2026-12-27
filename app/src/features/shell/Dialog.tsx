import { useEffect, useRef, type ReactNode } from "react";

import { WindowButtons } from "./TitleBar";

/**
 * 確認や入力のための窓。Esc でも閉じる。
 *
 * 約束：開いている間も、アプリの窓は動かせて、最小化も終了もできる（後ろの帯は押せなくなるので、
 * 同じものをこの中に持つ）
 */
export function Dialog({
  title,
  isWide = false,
  onClose,
  children,
}: {
  readonly title: string;
  /** 一覧を見せる窓は、横に広くする */
  readonly isWide?: boolean;
  readonly onClose: () => void;
  readonly children: ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => dialog.current?.showModal(), []);
  return (
    <dialog
      ref={dialog}
      className={`dialog ${isWide ? "dialog-wide" : ""}`}
      aria-labelledby="dialog-title"
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      <h2 id="dialog-title">{title}</h2>
      {children}
      <div className="dialog-tbar">
        <div className="tbar-drag" data-tauri-drag-region />
        <WindowButtons />
      </div>
    </dialog>
  );
}
