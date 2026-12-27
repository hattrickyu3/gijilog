import { useId, useRef, useState } from "react";

/**
 * その場で短い名前を書く欄（話者、区切りの題名）。
 *
 * 約束：Enter か欄の外を押すと1回だけ onSave、Esc なら onCancel。日本語の変換を確定する Enter では
 * 閉じない
 */
export function InlineInput({
  label,
  value,
  maxLength,
  suggestions = [],
  onSave,
  onCancel,
}: {
  readonly label: string;
  readonly value: string;
  readonly maxLength: number;
  readonly suggestions?: readonly string[];
  readonly onSave: (text: string) => void;
  readonly onCancel: () => void;
}) {
  const [text, setText] = useState(value);
  const isClosed = useRef(false);
  const listId = useId();

  function close(action: () => void) {
    if (!isClosed.current) {
      isClosed.current = true;
      action();
    }
  }

  return (
    <>
      <input
        className="inline-input"
        type="text"
        aria-label={label}
        placeholder={label}
        value={text}
        maxLength={maxLength}
        list={suggestions.length > 0 ? listId : undefined}
        autoFocus
        onFocus={(e) => e.target.select()}
        onChange={(e) => setText(e.target.value)}
        onBlur={() => close(() => onSave(text.trim()))}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) {
            return;
          }
          if (e.key === "Enter") {
            e.preventDefault();
            close(() => onSave(text.trim()));
          } else if (e.key === "Escape") {
            e.stopPropagation();
            close(onCancel);
          }
        }}
      />
      {suggestions.length > 0 && (
        <datalist id={listId}>
          {suggestions.map((name) => (
            <option key={name} value={name} />
          ))}
        </datalist>
      )}
    </>
  );
}
