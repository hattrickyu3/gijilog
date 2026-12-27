import { useId, useState } from "react";
import { UserRound, UsersRound, X } from "lucide-react";

import { namingChoices } from "../../domain/speakers";
import type { SegmentView } from "../../generated/SegmentView";

/** 話者の名前の長さの上限。Rust 側（MAX_SPEAKER_CHARS）と同じ */
const MAX_SPEAKER = 50;

/**
 * 番号の付いた行の話者に、名前を付ける欄。同じ番号の行ぜんぶか、この行だけかを選ぶ。
 *
 * 約束：どちらに付けるかを選ぶまで、何も変えない。Esc か「やめる」で閉じる
 */
export function SpeakerNaming({
  line,
  speakers,
  onNameAll,
  onNameOne,
  onClose,
}: {
  readonly line: SegmentView;
  /** この議事録に出てくる名前。同じ人が2つの番号に割れた時に選べるように */
  readonly speakers: readonly string[];
  readonly onNameAll: (name: string) => void;
  readonly onNameOne: (name: string) => void;
  readonly onClose: () => void;
}) {
  const { speaker } = line;
  const isNamed = speaker !== null && speaker.source !== "auto";
  const [text, setText] = useState(isNamed ? speaker.label : "");
  const listId = useId();
  const can = namingChoices(line, text);
  const name = text.trim();
  // Enter で選ばれる方。この行だけに付けた名前を直す時は、この行だけ
  const prefersOne = speaker?.source === "line";

  const all = (
    <button
      key="all"
      type={prefersOne ? "button" : "submit"}
      className="btn btn-small"
      disabled={!can.all}
      onClick={prefersOne ? () => onNameAll(name) : undefined}
    >
      <UsersRound size={18} strokeWidth={1.8} aria-hidden />
      <span>同じ番号の行ぜんぶ</span>
    </button>
  );
  const one = (
    <button
      key="one"
      type={prefersOne ? "submit" : "button"}
      className="btn btn-small"
      disabled={!can.one}
      onClick={prefersOne ? undefined : () => onNameOne(name)}
    >
      <UserRound size={18} strokeWidth={1.8} aria-hidden />
      <span>この行だけ</span>
    </button>
  );

  return (
    <form
      className="speaker-naming"
      onSubmit={(e) => {
        e.preventDefault();
        (prefersOne ? onNameOne : onNameAll)(name);
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.nativeEvent.isComposing) {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <input
        className="inline-input"
        type="text"
        aria-label="話者の名前"
        placeholder="話者の名前"
        value={text}
        maxLength={MAX_SPEAKER}
        list={listId}
        autoFocus
        onFocus={(e) => e.target.select()}
        onChange={(e) => setText(e.target.value)}
      />
      <datalist id={listId}>
        {speakers.map((label) => (
          <option key={label} value={label} />
        ))}
      </datalist>
      {prefersOne ? [one, all] : [all, one]}
      <button
        type="button"
        className="btn-icon"
        aria-label="名前を付けるのをやめる"
        title="やめる"
        onClick={onClose}
      >
        <X size={18} strokeWidth={1.8} aria-hidden />
      </button>
      {isNamed && <span className="speaker-note">空にすると、付けた名前を外します。</span>}
    </form>
  );
}
