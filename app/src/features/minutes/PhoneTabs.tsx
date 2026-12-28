import { FileText, ListTree, PenLine, type LucideIcon } from "lucide-react";

/** 狭い画面で、一度に1つずつ見せるもの */
export type PhonePane = "text" | "topics" | "memo";

const PANES: readonly { readonly pane: PhonePane; readonly label: string; readonly Icon: LucideIcon }[] = [
  { pane: "text", label: "本文", Icon: FileText },
  { pane: "topics", label: "話題", Icon: ListTree },
  { pane: "memo", label: "メモ", Icon: PenLine },
];

/** 本文・話題・メモの切り替え。広い画面では3つが並ぶので、出さない（phone.css） */
export function PhoneTabs({
  shown,
  onShow,
}: {
  readonly shown: PhonePane;
  readonly onShow: (pane: PhonePane) => void;
}) {
  return (
    <div className="phone-tabs" role="tablist" aria-label="見るもの">
      {PANES.map(({ pane, label, Icon }) => (
        <button
          key={pane}
          type="button"
          role="tab"
          aria-selected={shown === pane}
          onClick={() => onShow(pane)}
        >
          <Icon size={18} strokeWidth={1.9} aria-hidden />
          {label}
        </button>
      ))}
    </div>
  );
}
