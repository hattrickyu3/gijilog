import { CircleAlert, Info, TriangleAlert, X } from "lucide-react";

import type { Alert } from "../../domain/minutesDisplay";

const ICONS = { info: Info, warning: TriangleAlert, error: CircleAlert } as const;

/** 録音中の異常などの知らせの帯。どの画面でも上に出す */
export function Notices({
  alerts,
  onDismiss,
}: {
  readonly alerts: readonly Alert[];
  readonly onDismiss: (code: string) => void;
}) {
  return (
    <div className="notices">
      {alerts.map((alert) => {
        const Icon = ICONS[alert.severity];
        return (
          <div
            key={alert.code}
            className={`notice notice-${alert.severity}`}
            role={alert.severity === "info" ? "status" : "alert"}
          >
            <Icon size={18} strokeWidth={2} aria-hidden />
            <span>{alert.message}</span>
            <button
              type="button"
              className="btn-icon"
              aria-label="この知らせを閉じる"
              title="閉じる"
              onClick={() => onDismiss(alert.code)}
            >
              <X size={18} strokeWidth={1.8} aria-hidden />
            </button>
          </div>
        );
      })}
    </div>
  );
}

/** その場に出す失敗の文 */
export function InlineError({ message }: { readonly message: string }) {
  return (
    <div className="notice notice-error" role="alert">
      <CircleAlert size={18} strokeWidth={2} aria-hidden />
      <span>{message}</span>
    </div>
  );
}
