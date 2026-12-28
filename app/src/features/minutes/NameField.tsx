import { useEffect, useRef, useState } from "react";
import { Pencil } from "lucide-react";

import { isPhone } from "../../infra/platform";

/** 名前の長さの上限。Rust 側（MAX_TITLE_CHARS）と同じ */
const MAX_NAME = 100;

/**
 * 見出しが、そのまま名前の入力欄になっている。
 *
 * 約束：
 *   - Enter か欄の外を押すと1回だけ保存し、Esc なら元に戻す。変わっていなければ保存しない
 *   - 保存できなければ、打った文字を欄に残す
 *   - 日本語の変換を確定する Enter では、保存しない
 *   - 録音を始めた時に欄を選んでおくのは PC だけ。スマホでは、キーボードが開いて本文を隠すので選ばない
 *   - 欄を選んでいる間に AI が題名を付けても、打っていなければ、前の名前で上書きしない
 */
export function NameField({
  name,
  isNew,
  canChange,
  onSave,
}: {
  /** 今の名前。まだ付けていなければ空 */
  readonly name: string;
  /** 録音を始めたばかりか。PC では、すぐ打てるように、欄を選んでおく */
  readonly isNew: boolean;
  readonly canChange: boolean;
  /** 保存できなければ、例外を投げる */
  readonly onSave: (name: string) => Promise<void>;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const isCancelled = useRef(false);
  /** 欄を選んだ時の名前 */
  const nameAtFocus = useRef(name);

  useEffect(() => {
    if (isNew && !isPhone) {
      input.current?.focus();
    }
  }, []);

  async function finish() {
    const next = (draft ?? name).trim();
    if (isCancelled.current || next === name || next === nameAtFocus.current) {
      isCancelled.current = false;
      setDraft(null);
      return;
    }
    try {
      await onSave(next);
      setDraft(null);
    } catch {
      // 理由は、呼んだ側が画面に出す。打った文字は残す
    }
  }

  if (!canChange) {
    return <h1 className="name name-fixed">{name}</h1>;
  }
  return (
    <h1 className="name">
      <input
        ref={input}
        id="recording-name"
        type="text"
        aria-label="録音の名前"
        placeholder="録音の名前を入れる（あとからでも）"
        autoComplete="off"
        spellCheck={false}
        maxLength={MAX_NAME}
        value={draft ?? name}
        title={draft === null ? name : undefined}
        onFocus={() => {
          if (draft === null) {
            nameAtFocus.current = name;
            setDraft(name);
          }
        }}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={(event) => {
          event.target.scrollLeft = 0;
          void finish();
        }}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) {
            return;
          }
          if (event.key === "Enter") {
            event.currentTarget.blur();
          } else if (event.key === "Escape") {
            isCancelled.current = true;
            event.currentTarget.blur();
          }
        }}
      />
      <label htmlFor="recording-name" title="名前を変える">
        <Pencil size={17} strokeWidth={1.9} aria-hidden />
      </label>
    </h1>
  );
}
