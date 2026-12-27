import { memo, useState, type ReactNode } from "react";
import {
  ArrowDown,
  ArrowUp,
  BetweenHorizontalStart,
  BookOpenCheck,
  CircleAlert,
  Flag,
  FlagOff,
  FoldVertical,
  Hourglass,
  LoaderCircle,
  Lock,
  Play,
  Replace,
  Trash2,
  Undo2,
  UserRound,
  X,
} from "lucide-react";

import type { SaveStatus } from "../../domain/draftSaver";
import { formatClock, originalHearing } from "../../domain/minutesDisplay";
import { hintReason, isErased, type SectionMoves } from "../../domain/minutesRows";
import type { LineMark } from "../../domain/notes";
import { headingOf, quotesBelow } from "../../domain/outline";
import { UNKNOWN_SPEAKER } from "../../domain/speakers";
import type { CorrectionSuggestion } from "../../generated/CorrectionSuggestion";
import type { SectionHintView } from "../../generated/SectionHintView";
import type { SectionView } from "../../generated/SectionView";
import type { SegmentView } from "../../generated/SegmentView";
import { InlineInput } from "../shell/InlineInput";
import { SpeakerNaming } from "./SpeakerNaming";
import type { LineEditor } from "./useLineEditor";

/** 話者の名前の長さの上限。Rust 側（MAX_SPEAKER_CHARS）と同じ */
const MAX_SPEAKER = 50;
/** 区切りの題名の長さの上限。Rust 側（MAX_SECTION_TITLE_CHARS）と同じ */
const MAX_SECTION_TITLE = 100;

/** 行と区切りに対してできること。描き直しを減らすため、いつも同じものを渡す */
export interface LineActions {
  readonly playFrom: (ms: number) => void;
  readonly retry: (lineId: string) => void;
  readonly revert: (line: SegmentView) => void;
  /** 辞書の言葉で変わる前の文字にする。ふつうの編集と同じで、自分で直した行になる */
  readonly useOriginal: (line: SegmentView) => void;
  readonly setSpeaker: (lineId: string, name: string) => void;
  /** その行と同じ番号の行ぜんぶに名前を付ける。空なら番号に戻す */
  readonly nameSpeaker: (line: SegmentView, name: string) => void;
  readonly addSection: (atMs: number) => void;
  readonly renameSection: (sectionId: string, title: string) => void;
  /** 前の区切りの続きにする。見出しだけが消え、本文は残る */
  readonly joinSection: (section: SectionView) => void;
  readonly moveSection: (section: SectionView, atMs: number) => void;
  readonly acceptHint: (atMs: number) => void;
  readonly declineHint: (atMs: number) => void;
  /** 「ほかの行も直す」提案の中身を確かめる窓を開く */
  readonly reviewSuggestion: (suggestion: CorrectionSuggestion) => void;
  readonly closeSuggestions: () => void;
  /** 重要な発言に入れるか外す。本文は変わらない */
  readonly markLine: (lineId: string, keep: boolean) => void;
}

type Editing = Omit<LineEditor, "status">;

export const Line = memo(function Line({
  line,
  draft,
  status,
  isPlaying,
  canPlay,
  canChange,
  canAddSection,
  mark,
  canMark,
  suggestions,
  speakers,
  color,
  isContinued,
  marksUnknown,
  editor,
  actions,
}: {
  readonly line: SegmentView;
  /** 編集中の文字。この行を編集していなければ null */
  readonly draft: string | null;
  readonly status: SaveStatus;
  readonly isPlaying: boolean;
  readonly canPlay: boolean;
  readonly canChange: boolean;
  /** この行の始まりに、まだ区切りが無いか */
  readonly canAddSection: boolean;
  /** 重要な発言に入っているか */
  readonly mark: LineMark;
  readonly canMark: boolean;
  /** この行を直したことから作った、ほかの行も直す提案 */
  readonly suggestions: readonly CorrectionSuggestion[] | null;
  readonly speakers: readonly string[];
  /** 話者の帯の色の番号。話者が分からなければ null */
  readonly color: number | null;
  /** 上の行から同じ人が続けて話しているか。名前を省き、帯をつなぐ */
  readonly isContinued: boolean;
  /** 話者の分からない行に、その印を付けるか */
  readonly marksUnknown: boolean;
  readonly editor: Editing;
  readonly actions: LineActions;
}) {
  const [isNaming, setIsNaming] = useState(false);
  const [showsOriginal, setShowsOriginal] = useState(false);
  const original = originalHearing(line);
  const time = formatClock(line.startMs);
  const kind = [
    "line",
    mark !== null && "line-key",
    isContinued && "line-continued",
    draft !== null && "line-editing",
  ];
  return (
    <div
      className={kind.filter(Boolean).join(" ")}
      data-line={line.id}
      data-ms={line.startMs}
      data-s={color ?? undefined}
      aria-current={isPlaying || undefined}
    >
      <div className="line-side">
        {!isContinued && !isNaming && (
          <SpeakerLabel
            line={line}
            canChange={canChange}
            marksUnknown={marksUnknown}
            onName={() => setIsNaming(true)}
          />
        )}
        {canPlay ? (
          <button
            type="button"
            className="line-time line-play"
            aria-label={`${time} から再生`}
            title="ここから再生"
            onClick={() => actions.playFrom(line.startMs)}
          >
            <Play size={12} strokeWidth={2} fill="currentColor" aria-hidden />
            {time}
          </button>
        ) : (
          <span className="line-time">{time}</span>
        )}
        {line.locked && (
          <span
            className="line-lock"
            role="img"
            aria-label="自分で直した行です。自動では変わりません"
            title="自分で直した行です。自動では変わりません"
          >
            <Lock size={13} strokeWidth={2} aria-hidden />
          </span>
        )}
        {original !== null && (
          <button
            type="button"
            className="line-heard"
            aria-expanded={showsOriginal}
            aria-label="辞書の言葉で聞き取った行です。もとの聞き取りを見る"
            title="辞書の言葉で聞き取った行です。押すと、もとの聞き取りを見せます"
            onClick={() => setShowsOriginal((shown) => !shown)}
          >
            <BookOpenCheck size={15} strokeWidth={2} aria-hidden />
          </button>
        )}
      </div>

      <div className="line-body">
        {isNaming && line.hasSpeakerNumber ? (
          <SpeakerNaming
            line={line}
            speakers={speakers}
            onNameAll={(name) => {
              setIsNaming(false);
              actions.nameSpeaker(line, name);
            }}
            onNameOne={(name) => {
              setIsNaming(false);
              actions.setSpeaker(line.id, name);
            }}
            onClose={() => setIsNaming(false)}
          />
        ) : (
          isNaming && (
            <InlineInput
              label="話者の名前"
              value={line.speaker?.label ?? ""}
              maxLength={MAX_SPEAKER}
              suggestions={speakers}
              onCancel={() => setIsNaming(false)}
              onSave={(name) => {
                setIsNaming(false);
                if (name !== (line.speaker?.label ?? "")) {
                  actions.setSpeaker(line.id, name);
                }
              }}
            />
          )
        )}
        <div className="line-words">
          {mark !== null && (
            <span
              className="key-mark"
              role="img"
              aria-label="重要"
              title={
                mark === "kept"
                  ? "自分で重要な発言に入れた行です"
                  : "自動で重要な発言に選ばれた行です。外れることもあります"
              }
            />
          )}
          {draft !== null ? (
            <LineInput text={draft} status={status} editor={editor} />
          ) : (
            <LineText line={line} canChange={canChange} onOpen={editor.open} actions={actions} />
          )}
        </div>
        {showsOriginal && original !== null && (
          <div className="suggestions" role="status">
            <span>もとの聞き取り：「{original}」</span>
            {canChange && (
              <button
                type="button"
                className="btn btn-small"
                onClick={() => actions.useOriginal(line)}
              >
                もとの文字にする
              </button>
            )}
          </div>
        )}
        {suggestions && <Suggestions suggestions={suggestions} actions={actions} />}
      </div>

      {canChange && (
        <span className="line-tools">
          {line.locked && line.text !== "" && (
            <Tool label="認識結果に戻す" onClick={() => actions.revert(line)}>
              <Undo2 size={17} strokeWidth={1.8} aria-hidden />
            </Tool>
          )}
          <Tool label={line.speaker ? "話者を変える" : "話者を付ける"} onClick={() => setIsNaming(true)}>
            <UserRound size={17} strokeWidth={1.8} aria-hidden />
          </Tool>
          {canMark && (
            <Tool
              label={mark === null ? "重要な発言に入れる" : "重要な発言から外す"}
              onClick={() => actions.markLine(line.id, mark === null)}
            >
              {mark === null ? (
                <Flag size={17} strokeWidth={1.8} aria-hidden />
              ) : (
                <FlagOff size={17} strokeWidth={1.8} aria-hidden />
              )}
            </Tool>
          )}
          {canAddSection && (
            <Tool label="この行の前に区切りを入れる" onClick={() => actions.addSection(line.startMs)}>
              <BetweenHorizontalStart size={17} strokeWidth={1.8} aria-hidden />
            </Tool>
          )}
        </span>
      )}
    </div>
  );
});

/** 行の話者。番号か名前を灰色の枠で出す。色は、左の帯だけに付ける */
function SpeakerLabel({
  line: { speaker },
  canChange,
  marksUnknown,
  onName,
}: {
  readonly line: SegmentView;
  readonly canChange: boolean;
  readonly marksUnknown: boolean;
  readonly onName: () => void;
}) {
  if (speaker === null) {
    return marksUnknown ? <span className="speaker speaker-unknown">{UNKNOWN_SPEAKER}</span> : null;
  }
  const { label } = speaker;
  const about =
    speaker.source === "auto" ? "声の似かたで自動で付けた番号です" : "押すと、話者を変えられます";
  return canChange ? (
    <button
      type="button"
      className="speaker"
      aria-label={`${label}。話者の名前を変える`}
      title={speaker.source === "auto" ? `${about}。押すと名前を付けられます` : about}
      onClick={onName}
    >
      {label}
    </button>
  ) : (
    <span className="speaker">{label}</span>
  );
}

/** 直した行の下に出す「ほかの行も直しませんか」。押すまで、何も変えない */
function Suggestions({
  suggestions,
  actions,
}: {
  readonly suggestions: readonly CorrectionSuggestion[];
  readonly actions: LineActions;
}) {
  return (
    <div className="suggestions" role="status">
      {suggestions.map((one) => (
        <span key={`${one.from}\n${one.to}`} className="suggestion">
          <Replace size={18} strokeWidth={1.8} aria-hidden />
          <span>
            「{one.from}」を「{one.to}」に直す：ほか{one.openHits}か所
          </span>
          <button
            type="button"
            className="btn btn-small"
            onClick={() => actions.reviewSuggestion(one)}
          >
            確認する
          </button>
        </span>
      ))}
      <Tool label="この提案を閉じる" onClick={actions.closeSuggestions}>
        <X size={18} strokeWidth={1.8} aria-hidden />
      </Tool>
    </div>
  );
}

const QUOTE_NOTE = "本文から自動で抜き出した文です。外れることもあります";

/** 見出しに使わなかった代表文。無ければ、何も出さない */
function Quotes({ quotes }: { readonly quotes: readonly string[] }) {
  return quotes.map((quote) => (
    <blockquote key={quote} className="quote" title={QUOTE_NOTE}>
      {quote}
    </blockquote>
  ));
}

/** 区切りの候補。見出しと同じ形で、点線と「候補」の文字で見分ける。認めるまで、議事録.md には出ない */
export const SectionHintRow = memo(function SectionHintRow({
  hint,
  actions,
}: {
  readonly hint: SectionHintView;
  readonly actions: LineActions;
}) {
  const place = { title: "", quotes: hint.quotes };
  return (
    <div className="section-row section-hint" data-ms={hint.atMs}>
      <time>{formatClock(hint.atMs)}</time>
      <div>
        <h2 title={QUOTE_NOTE}>{headingOf(place)}</h2>
        <Quotes quotes={quotesBelow(place)} />
        <p className="hint-ask">
          <small className="maybe">候補</small>
          <span>ここで話題が変わったかもしれません（{hintReason(hint)}）</span>
          <button
            type="button"
            className="btn btn-small"
            onClick={() => actions.acceptHint(hint.atMs)}
          >
            区切る
          </button>
          <button
            type="button"
            className="btn btn-small"
            onClick={() => actions.declineHint(hint.atMs)}
          >
            いらない
          </button>
        </p>
      </div>
    </div>
  );
});

function Tool({
  label,
  isDisabled = false,
  onClick,
  children,
}: {
  readonly label: string;
  readonly isDisabled?: boolean;
  readonly onClick: () => void;
  readonly children: ReactNode;
}) {
  return (
    <button
      type="button"
      className="btn-icon"
      aria-label={label}
      title={label}
      disabled={isDisabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function LineText({
  line,
  canChange,
  onOpen,
  actions,
}: {
  readonly line: SegmentView;
  readonly canChange: boolean;
  readonly onOpen: (lineId: string) => void;
  readonly actions: LineActions;
}) {
  const isWaiting = line.status === "queued" || line.status === "running";
  if (isErased(line)) {
    return (
      <span className="line-state">
        <Trash2 size={18} strokeWidth={1.8} aria-hidden />
        消した行
        {canChange && (
          <button
            type="button"
            className="btn btn-small"
            onClick={() => actions.revert(line)}
          >
            戻す
          </button>
        )}
      </span>
    );
  }
  if (line.text !== null) {
    if (!canChange) {
      return <p className="line-text">{line.text}</p>;
    }
    return (
      <p
        className="line-text line-editable"
        role="button"
        tabIndex={0}
        title="押すと直せます"
        // 写すために文字を選んだ時は、編集を始めない
        onClick={() => window.getSelection()?.isCollapsed !== false && onOpen(line.id)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            onOpen(line.id);
          }
        }}
      >
        {line.text}
      </p>
    );
  }
  return isWaiting ? (
    <span className="line-state">
      <Hourglass size={18} strokeWidth={1.8} aria-hidden />
      文字にしています…
    </span>
  ) : (
    <span className="line-state line-failed">
      <CircleAlert size={18} strokeWidth={2} aria-hidden />
      聞き取れませんでした
      {canChange && (
        <>
          <button
            type="button"
            className="btn btn-small"
            onClick={() => actions.retry(line.id)}
          >
            もう一度聞き取る
          </button>
          <button
            type="button"
            className="btn btn-small"
            onClick={() => onOpen(line.id)}
          >
            自分で書く
          </button>
        </>
      )}
    </span>
  );
}

/** 本文の編集欄。Enter で保存して次の行へ、Shift+Enter で改行、Esc で編集前に戻す */
function LineInput({
  text,
  status,
  editor,
}: {
  readonly text: string;
  readonly status: SaveStatus;
  readonly editor: Editing;
}) {
  const isFailed = status.type === "failed";
  return (
    <>
      <textarea
        className={`line-text line-input ${isFailed ? "line-input-failed" : ""}`}
        aria-label="行の文字"
        aria-invalid={isFailed}
        rows={1}
        value={text}
        autoFocus
        onFocus={(e) => e.target.setSelectionRange(e.target.value.length, e.target.value.length)}
        onChange={(e) => editor.type(e.target.value)}
        onCompositionStart={() => editor.setComposing(true)}
        onCompositionEnd={() => editor.setComposing(false)}
        onBlur={() => editor.finish(false)}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) {
            return;
          }
          if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            editor.finish(true);
          } else if (e.key === "Escape") {
            e.preventDefault();
            editor.cancel();
          }
        }}
      />
      {status.type === "failed" ? (
        <span className="line-state text-error" role="alert">
          <CircleAlert size={18} strokeWidth={2} aria-hidden />
          まだ保存できていません：{status.error.message}
          <button
            type="button"
            className="btn btn-small"
            // 押した時に欄から離れて、保存が二重に始まらないようにする
            onMouseDown={(e) => e.preventDefault()}
            onClick={editor.saveNow}
          >
            もう一度保存
          </button>
        </span>
      ) : (
        <span className="line-hint">
          {status.type === "saving" && (
            <LoaderCircle className="spin" size={14} strokeWidth={2} aria-hidden />
          )}
          Enter で次の行へ・Shift+Enter で改行・Esc で元に戻す
        </span>
      )}
    </>
  );
}

/** 区切りの見出し。押すと題名を直せる。1行ずつ動かすことも、前とつなげることもできる */
export const SectionHeading = memo(function SectionHeading({
  section,
  isNew,
  moveUpTo,
  moveDownTo,
  canChange,
  onNamed,
  actions,
}: {
  readonly section: SectionView;
  /** 今足したばかりで、題名の入力を待っているか */
  readonly isNew: boolean;
  /** 動かす先の時刻。動かせなければ null */
  readonly moveUpTo: SectionMoves["up"];
  readonly moveDownTo: SectionMoves["down"];
  readonly canChange: boolean;
  readonly onNamed: () => void;
  readonly actions: LineActions;
}) {
  const [isNaming, setIsNaming] = useState(false);
  const heading = headingOf(section);
  const isWriting = isNaming || isNew;
  const close = () => {
    setIsNaming(false);
    onNamed();
  };
  return (
    <div className="section-row" data-ms={section.atMs}>
      <time>{formatClock(section.atMs)}</time>
      <div>
        {isWriting ? (
          <InlineInput
            label="区切りの題名"
            value={section.title}
            maxLength={MAX_SECTION_TITLE}
            onCancel={close}
            onSave={(title) => {
              close();
              if (title !== section.title) {
                actions.renameSection(section.id, title);
              }
            }}
          />
        ) : (
          <h2 title={section.title ? undefined : heading && QUOTE_NOTE}>
            {canChange ? (
              <button
                type="button"
                className={heading ? "" : "no-heading"}
                title={section.title ? "題名を直す" : `${heading && `${QUOTE_NOTE}。`}押すと題名を付けられます`}
                onClick={() => setIsNaming(true)}
              >
                {heading || "題名を付ける"}
              </button>
            ) : (
              heading
            )}
          </h2>
        )}
        <Quotes quotes={isWriting && !section.title ? section.quotes : quotesBelow(section)} />
      </div>
      {canChange && !isWriting && (
        <span className="line-tools">
          <Tool
            label="区切りを1行上へ"
            isDisabled={moveUpTo === null}
            onClick={() => moveUpTo !== null && actions.moveSection(section, moveUpTo)}
          >
            <ArrowUp size={17} strokeWidth={1.8} aria-hidden />
          </Tool>
          <Tool
            label="区切りを1行下へ"
            isDisabled={moveDownTo === null}
            onClick={() => moveDownTo !== null && actions.moveSection(section, moveDownTo)}
          >
            <ArrowDown size={17} strokeWidth={1.8} aria-hidden />
          </Tool>
          <Tool
            label="前とつなげる（見出しだけ消え、本文は残ります）"
            onClick={() => actions.joinSection(section)}
          >
            <FoldVertical size={17} strokeWidth={1.8} aria-hidden />
          </Tool>
        </span>
      )}
    </div>
  );
});
