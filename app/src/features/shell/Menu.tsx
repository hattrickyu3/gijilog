import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Ellipsis, type LucideIcon } from "lucide-react";

export interface MenuItem {
  readonly key: string;
  readonly label: string;
  readonly Icon?: LucideIcon;
  /** 押すと何が起きるか。押せない時は、その理由 */
  readonly about?: string;
  /** 今いる画面か */
  readonly isCurrent?: boolean;
  /** 上に線を引いて、前のまとまりと分けるか */
  readonly startsGroup?: boolean;
  readonly isDisabled?: boolean;
  readonly onChoose: () => void;
}

/**
 * 操作か行き先をまとめておくボタン。押すと一覧が開く。
 *
 * 約束：
 *   - 選ぶか、外を押すか、Esc で閉じる。選んだ操作は1回だけ動く
 *   - キーボードだけで使える（上下・Home・End で移り、Esc でボタンに戻る）
 *   - 押せない項目も隠さず、理由を添えて出す
 *   - 項目が無ければ、ボタンも出さない
 */
export function Menu({
  label,
  hasNews = false,
  items,
  Icon: ButtonIcon = Ellipsis,
  look = "btn btn-square",
  opens = "down",
}: {
  readonly label: string;
  /** 中に見てほしいものがあるか。ボタンに小さな印を付ける */
  readonly hasNews?: boolean;
  readonly items: readonly MenuItem[];
  readonly Icon?: LucideIcon;
  /** ボタンの見た目のクラス */
  readonly look?: string;
  /** 開く向き。right は、ボタンの左端にそろえて下へ開く */
  readonly opens?: "down" | "up" | "right";
}) {
  const [isOpen, setIsOpen] = useState(false);
  const frame = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const choices = () => [
    ...(frame.current?.querySelectorAll<HTMLButtonElement>("[role=menuitem]") ?? []),
  ];

  useEffect(() => {
    if (!isOpen) {
      return;
    }
    choices()[0]?.focus();
    const closeOutside = (event: PointerEvent) => {
      if (!frame.current?.contains(event.target as Node)) {
        setIsOpen(false);
      }
    };
    document.addEventListener("pointerdown", closeOutside);
    return () => document.removeEventListener("pointerdown", closeOutside);
  }, [isOpen]);

  if (items.length === 0) {
    return null;
  }

  function move(event: KeyboardEvent) {
    const all = choices();
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    const next = {
      ArrowDown: (at + 1) % all.length,
      ArrowUp: (at - 1 + all.length) % all.length,
      Home: 0,
      End: all.length - 1,
    }[event.key];
    if (next !== undefined) {
      event.preventDefault();
      all[next]?.focus();
    } else if (event.key === "Escape") {
      event.preventDefault();
      setIsOpen(false);
      button.current?.focus();
    } else if (event.key === "Tab") {
      setIsOpen(false);
    }
  }

  return (
    <div ref={frame} className="menu">
      <button
        ref={button}
        type="button"
        className={`${look} ${hasNews ? "has-news" : ""}`}
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={isOpen}
        onClick={() => setIsOpen((shown) => !shown)}
      >
        <ButtonIcon size={18} strokeWidth={1.9} aria-hidden />
      </button>
      {isOpen && (
        <div className={`menu-items menu-${opens}`} role="menu" aria-label={label} onKeyDown={move}>
          {items.map(({ key, label: name, Icon, about, isCurrent, startsGroup, isDisabled = false, onChoose }) => (
            <button
              key={key}
              type="button"
              role="menuitem"
              tabIndex={-1}
              className={startsGroup ? "menu-group" : undefined}
              title={about}
              aria-current={isCurrent ? "page" : undefined}
              // disabled にすると、理由を読めず、キーボードでも通れなくなる
              aria-disabled={isDisabled}
              onClick={() => {
                if (!isDisabled) {
                  setIsOpen(false);
                  button.current?.focus();
                  onChoose();
                }
              }}
            >
              {Icon && <Icon size={18} strokeWidth={1.9} aria-hidden />}
              {name}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
