import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, type Ref } from "react";
import { ArrowDown, AudioLines } from "lucide-react";

import type { LoadedSession } from "../../domain/liveSession";
import { isOpenForRecording, shouldFollow, staysAtBottom } from "../../domain/minutesDisplay";
import { continuesSpeaker, rowsOf, sectionMoves } from "../../domain/minutesRows";
import { lineMarks, summaryOf } from "../../domain/notes";
import { matchesSpeaker, speakerColors, type Speaker, type SpeakerFilter } from "../../domain/speakers";
import type { CorrectionSuggestion } from "../../generated/CorrectionSuggestion";
import { isPhone } from "../../infra/platform";
import { Line, SectionHeading, SectionHintRow, type LineActions } from "./Line";
import { NotesPanel } from "./NotesPanel";
import type { SeenPlace } from "./seenPlace";
import { SummaryBlock, type SummaryActions } from "./SummaryBlock";
import type { LineEditor } from "./useLineEditor";
import { useRecordingLevel } from "./useRecordingLevel";

/** 上の端からこの近さ（px）までに始まる行を、読んでいる所とみなす */
const READING_LINE = 90;

const IDLE = { type: "idle" } as const;
const NO_HINTS = [] as const;

/** 直した行と、そこから作った提案 */
export interface LineSuggestions {
  readonly lineId: string;
  readonly suggestions: readonly CorrectionSuggestion[];
}

/** 中身が同じなら、前と同じ配列を返す（行の描き直しを減らす） */
function useSameNames(names: readonly string[]): readonly string[] {
  const kept = useRef(names);
  if (kept.current.join("\n") !== names.join("\n")) {
    kept.current = names;
  }
  return kept.current;
}

/** 本文の一覧。録音中に一番下を見ている間だけ、新しい行に合わせて下へ送る */
export function LineList({
  session,
  playingId,
  canPlay,
  newSectionId,
  suggested,
  speakers,
  filter,
  onlyHighlights,
  place,
  ref,
  onSectionNamed,
  editor,
  actions,
}: {
  readonly session: LoadedSession;
  /** 再生している行 */
  readonly playingId: string | null;
  readonly canPlay: boolean;
  /** 今足したばかりで、題名の入力を待っている区切り */
  readonly newSectionId: string | null;
  readonly suggested: LineSuggestions | null;
  readonly speakers: readonly Speaker[];
  /** 話者での絞り込み。していなければ null */
  readonly filter: SpeakerFilter | null;
  /** 重要な発言の行だけを出すか。見出しは残す */
  readonly onlyHighlights: boolean;
  /** 今読んでいる所を伝える先 */
  readonly place: SeenPlace;
  readonly ref: Ref<HTMLDivElement>;
  readonly onSectionNamed: () => void;
  readonly editor: LineEditor;
  readonly actions: LineActions & SummaryActions;
}) {
  const { summary, minutes: state, sections, readOnly } = session;
  // 候補は、全部の行がそろってから出す。録音中は、行が届くたびに場所が変わるため
  const hints = summary.state === "ready" && !readOnly ? session.sectionHints : NO_HINTS;
  const isRecording = summary.state === "recording";
  const isLive = isOpenForRecording(summary.state);
  const box = useRef<HTMLDivElement>(null);
  const lastTop = useRef(0);
  const draftId = state.draft?.segmentId ?? null;
  const marks = useMemo(() => lineMarks(session.highlights), [session.highlights]);
  // 直している行は、絞り込みに合わなくなっても消さない
  const rows = useMemo(
    () =>
      rowsOf(
        state.segments,
        sections,
        hints,
        (line) =>
          line.id === draftId ||
          (matchesSpeaker(line, filter) && (!onlyHighlights || marks.has(line.id)))
      ),
    [state.segments, sections, hints, filter, onlyHighlights, marks, draftId]
  );
  // 自動の番号は、付ける名前の候補にしない
  const names = useSameNames(speakers.filter((s) => !s.isAutomatic).map((s) => s.label));
  const colors = useMemo(() => speakerColors(speakers), [speakers]);
  const sectionStarts = useMemo(() => new Set(sections.map((s) => s.atMs)), [sections]);
  const lineCount = useMemo(() => rows.filter((row) => row.type === "line").length, [rows]);
  const { status, ...editing } = editor;
  const stableEditing = useRef(editing).current;
  const isSpeaking = useRecordingLevel(summary.id)?.inSpeech === true && isRecording;
  // 上を見に行った時の行数。一番下を見ている間は null。録り終えた議事録は、頭から読む
  const [countWhenLeft, setCountWhenLeft] = useState<number | null>(isLive ? null : 0);
  const isFollowing = isLive && shouldFollow(countWhenLeft === null, state.draft !== null);
  const unseen = countWhenLeft === null ? 0 : Math.max(0, lineCount - countWhenLeft);

  function toLatest() {
    const element = box.current;
    if (element) {
      element.scrollTop = element.scrollHeight;
    }
  }

  useLayoutEffect(() => {
    if (isFollowing) {
      toLatest();
    }
  }, [rows, isSpeaking, isFollowing]);

  // 行が増えたり、絞り込みを変えたりした時も、読んでいる所を伝え直す
  useEffect(tellPlace, [rows]);

  function tellPlace() {
    const element = box.current;
    if (!element) {
      return;
    }
    const all = element.querySelectorAll<HTMLElement>("[data-ms]");
    const { scrollTop, clientHeight, scrollHeight } = element;
    const isEnd = scrollTop > 4 && scrollTop + clientHeight >= scrollHeight - 4;
    // 時刻の順に並んでいるので、半分ずつに絞って探す
    let [from, to] = [0, all.length - 1];
    while (from < to) {
      const middle = Math.ceil((from + to) / 2);
      if (all[middle].offsetTop <= scrollTop + READING_LINE) {
        from = middle;
      } else {
        to = middle - 1;
      }
    }
    const at = scrollTop < 4 ? all[0] : all[isEnd ? all.length - 1 : from];
    place.tell(Number(at?.dataset.ms ?? 0));
  }

  // 編集を終えて行き場の無くなった入力位置を、直していた行に戻す（キーボードだけで続けられる）
  const lastDraftId = useRef(draftId);
  useEffect(() => {
    const closed = lastDraftId.current;
    lastDraftId.current = draftId;
    if (closed && !draftId && document.activeElement === document.body) {
      box.current
        ?.querySelector<HTMLElement>(`[data-line="${closed}"] .line-editable`)
        ?.focus({ preventScroll: true });
    }
  }, [draftId]);

  // 再生に合わせて、読んでいる行を見える所に置く。編集中は動かさない
  useEffect(() => {
    if (playingId && !state.draft) {
      box.current
        ?.querySelector(`[data-line="${playingId}"]`)
        ?.scrollIntoView({ block: "nearest" });
    }
  }, [playingId, draftId]);

  // 知らせの帯などで一覧の高さが変わっても、最新の行を隠さない
  useEffect(() => {
    const element = box.current;
    if (!element || !isFollowing) {
      return;
    }
    const watcher = new ResizeObserver(toLatest);
    watcher.observe(element);
    return () => watcher.disconnect();
  }, [isFollowing]);

  function noticeScroll() {
    const element = box.current;
    if (element) {
      const { scrollTop, clientHeight, scrollHeight } = element;
      const isAtEnd = staysAtBottom(countWhenLeft === null, lastTop.current, {
        scrollTop,
        clientHeight,
        scrollHeight,
      });
      lastTop.current = scrollTop;
      setCountWhenLeft(isAtEnd ? null : (countWhenLeft ?? lineCount));
      tellPlace();
    }
  }

  return (
    <div className="lines-frame" ref={ref}>
      <div
        ref={box}
        className="lines"
        role={isLive ? "log" : "region"}
        aria-label="議事録の本文"
        tabIndex={0}
        onScroll={noticeScroll}
      >
        <NotesPanel session={session} actions={actions} />
        {rows.map((row, index) => {
          if (row.type === "hint") {
            return <SectionHintRow key={`hint-${row.hint.atMs}`} hint={row.hint} actions={actions} />;
          }
          if (row.type === "section") {
            const { id, title } = row.section;
            const moves = sectionMoves(rows, id);
            const summary = summaryOf(session.summaries, { type: "section", id });
            return (
              <Fragment key={id}>
                <SectionHeading
                  section={row.section}
                  isNew={id === newSectionId}
                  moveUpTo={moves.up}
                  moveDownTo={moves.down}
                  canChange={!readOnly}
                  onNamed={onSectionNamed}
                  actions={actions}
                />
                {summary && (
                  <SummaryBlock
                    title="この区切りの要約"
                    summary={summary}
                    canChange={!readOnly}
                    actions={actions}
                    // 人が付けた題名があれば、案は出さない
                    onUseTitle={
                      title === "" && !readOnly
                        ? (idea) => actions.renameSection(id, idea)
                        : undefined
                    }
                  />
                )}
              </Fragment>
            );
          }
          const isEditing = state.draft?.segmentId === row.line.id;
          return (
            <Line
              key={row.line.id}
              line={row.line}
              draft={isEditing ? state.draft!.text : null}
              status={isEditing ? status : IDLE}
              isPlaying={row.line.id === playingId}
              canPlay={canPlay}
              canChange={!readOnly}
              canAddSection={!sectionStarts.has(row.line.startMs)}
              mark={marks.get(row.line.id) ?? null}
              canMark={!isLive && row.line.text !== null && row.line.text !== ""}
              suggestions={suggested?.lineId === row.line.id ? suggested.suggestions : null}
              speakers={names}
              color={row.line.speaker && (colors.get(row.line.speaker.label) ?? null)}
              isContinued={!onlyHighlights && continuesSpeaker(rows, index)}
              marksUnknown={filter !== null}
              editor={stableEditing}
              actions={actions}
            />
          );
        })}
        {isSpeaking && (
          <div className="line line-pending">
            <span />
            <p>
              <span>聞き取り中</span>
              <i aria-hidden />
            </p>
          </div>
        )}
        {lineCount === 0 && !isSpeaking && <NoLines isRecording={isRecording} />}
      </div>
      {isLive && countWhenLeft !== null && lineCount > 0 && (
        <button type="button" className="btn to-latest" onClick={toLatest}>
          <ArrowDown size={18} strokeWidth={1.8} aria-hidden />
          <span>いま話している所へ{unseen > 0 && `（${unseen}）`}</span>
        </button>
      )}
    </div>
  );
}

/** 本文が無い時に出すもの。始めた直後は、待っていればよいことと、出ない時の直し方を言う */
function NoLines({ isRecording }: { readonly isRecording: boolean }) {
  return (
    <div className="wait">
      <AudioLines size={30} strokeWidth={1.8} aria-hidden />
      <h2>{isRecording ? "声を待っています" : "文字になった行はありません"}</h2>
      {isRecording && (
        <p>
          話し声が入ると、ここに文字が出ます。
          <br />
          {isPhone
            ? "上の音量の棒が動かないときは、通話中でないかを確かめてください。"
            : "上の音量の棒が動かないときは、マイクを選び直してください。"}
        </p>
      )}
    </div>
  );
}
