import { useEffect, useMemo, useRef, useState } from "react";
import {
  AudioWaveform,
  Bot,
  CircleAlert,
  CircleCheck,
  Copy,
  Download,
  FileText,
  Flag,
  FolderOpen,
  History,
  HardDriveDownload,
  Hourglass,
  LoaderCircle,
  Pause,
  Pencil,
  Replace,
  Save,
  Share2,
  Split,
  Square,
  Trash2,
  WholeWord,
  X,
  type LucideIcon,
} from "lucide-react";

import { summaryRequest } from "../../domain/aiLink";
import { startedAt } from "../../domain/calendar";
import { MAX_WORD_CHARS } from "../../domain/dictionary";
import type { LoadedSession } from "../../domain/liveSession";
import {
  formatClock,
  formatRest,
  givenName,
  isOpenForRecording,
  lateness,
  recognizedPercent,
  relistenPlan,
  toAppError,
} from "../../domain/minutesDisplay";
import { lineNear } from "../../domain/minutesRows";
import { placeTools, type MinutesTool } from "../../domain/minutesTools";
import { choiceBefore, highlightTool, lineMarks } from "../../domain/notes";
import { copyText, topicsOf, type Topic } from "../../domain/outline";
import {
  liveFilter,
  matchesSpeaker,
  speakersOf,
  speakerTools,
  type SpeakerFilter,
} from "../../domain/speakers";
import type { ExportStatus } from "../../generated/ExportStatus";
import type { OnConflict } from "../../generated/OnConflict";
import type { SaveRootCheck } from "../../generated/SaveRootCheck";
import { isPhone, THIS_DEVICE } from "../../infra/platform";
import { minutes } from "../../infra/tauriBridge";
import { DeleteDialog } from "../library/DeleteDialog";
import { RenameDialog } from "../library/RenameDialog";
import { refusal } from "../settings/SaveRootStep";
import { Menu } from "../shell/Menu";
import { InlineError } from "../shell/Notices";
import { CandidatesDialog } from "./CandidatesDialog";
import { CorrectionDialog, type Words } from "./CorrectionDialog";
import { ExportNotice } from "./ExportNotice";
import type { LineActions } from "./Line";
import { LineList, type LineSuggestions } from "./LineList";
import { LiveClock } from "./LiveClock";
import { MemoPanel } from "./MemoPanel";
import { MicPicker } from "./MicPicker";
import { NameField } from "./NameField";
import { PhoneTabs, type PhonePane } from "./PhoneTabs";
import { NoAudio, PlayerBar, type PlayerHandle } from "./PlayerBar";
import { RelistenDialog } from "./RelistenDialog";
import { ResumePanel } from "./ResumePanel";
import { useSeenPlace } from "./seenPlace";
import { SpeakerBar } from "./SpeakerBar";
import { LiveSpine, Spine } from "./Spine";
import type { SummaryActions } from "./SummaryBlock";
import { useCandidateCount } from "./useCandidateCount";
import { useLineEditor } from "./useLineEditor";
import type { SessionFeedHandle } from "./useSessionFeed";

/** S3 議事録。録音中も、録り終えた後も、同じ画面で読んで直す */
export function MinutesPage({
  feed,
  ...rest
}: {
  readonly feed: SessionFeedHandle;
} & PageProps) {
  if (feed.session) {
    // 別の議事録に替えた時は、編集や再生の途中を持ち越さない
    return <OpenMinutes key={feed.session.summary.id} feed={feed} session={feed.session} {...rest} />;
  }
  return (
    <div className="page">
      {feed.error ? (
        <>
          <InlineError message={feed.error.message} />
          <div className="header-actions">
            <button type="button" className="btn" onClick={feed.retry}>
              もう一度読み込む
            </button>
          </div>
        </>
      ) : (
        <div className="empty" role="status">
          <LoaderCircle className="spin" size={24} strokeWidth={1.8} aria-hidden />
          <p>議事録を読み込んでいます…</p>
        </div>
      )}
    </div>
  );
}

interface PageProps {
  /** 今この画面から録音を始めたばかりか。名前の欄を、すぐ打てるようにしておく */
  readonly isNew: boolean;
  /** 辞書の言葉を聞き取りにも使う設定か */
  readonly usesDictionaryInRecognition: boolean;
  /** 声を聞き分けるモデルが使えるか。無ければ、設定の画面で取得してもらう */
  readonly hasSpeakerModel: boolean;
  /** そのモデルが壊れているか、無くなっていた */
  readonly onSpeakerModelTrouble: () => void;
  /** 文を読むモデルが使えるか。約束は、声を聞き分けるモデルと同じ */
  readonly hasTextModel: boolean;
  readonly onTextModelTrouble: () => void;
  /** 進んでいるか、終わったばかりの要約づくり。ほかの議事録のこともある */
  readonly onSettings: () => void;
  /** 「AI とつなぐ」がオンか。オフなら、頼む前に設定へ案内する */
  readonly isAiLinkOn: boolean;
  readonly onAiSettings: () => void;
  /** 文字の保存に失敗したままか */
  readonly hasUnsaved: boolean;
  /** この録音を消した */
  readonly onDeleted: () => void;
  readonly onSaveRoot: (check: SaveRootCheck) => void;
  /** 画面を離れる時に、打った文字を保存できなかった */
  readonly onLostDraft: (text: string) => void;
}

/** 済んだことの知らせ。取り消せるものと、辞書に入れられるものには、ボタンを付ける */
interface Done {
  readonly message: string;
  readonly takeBack?: () => Promise<unknown>;
  readonly learn?: Words;
}

/** 窓。同時に開くのは1つ */
type OpenDialog =
  | { readonly type: "rename" }
  | { readonly type: "delete" }
  | { readonly type: "candidates" }
  | { readonly type: "relisten" }
  | { readonly type: "correction"; readonly words: Words };

const NO_WORDS: Words = { from: "", to: "" };

/** 操作1つの出し方。表に出しても、メニューに入れても、同じ言葉と同じ動きにする */
interface ToolButton {
  readonly label: string;
  readonly Icon: LucideIcon;
  /** 入・切のある操作だけ。今、入っているか */
  readonly isOn?: boolean;
  /** 押すと何が起きるか。押せない時は、その理由 */
  readonly about: string;
  readonly isDisabled?: boolean;
  readonly onChoose: () => void;
}

/** 「コピーしました」を出しておく長さ（ミリ秒） */
const COPIED_MS = 1600;

function OpenMinutes({
  feed,
  session,
  usesDictionaryInRecognition,
  hasSpeakerModel,
  onSpeakerModelTrouble,
  hasTextModel,
  onTextModelTrouble,
  onSettings,
  isAiLinkOn,
  onAiSettings,
  hasUnsaved,
  isNew,
  onDeleted,
  onSaveRoot,
  onLostDraft,
}: PageProps & { readonly feed: SessionFeedHandle; readonly session: LoadedSession }) {
  const { summary, readOnly } = session;
  const { id } = summary;
  const [isBusy, setIsBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [dialog, setDialog] = useState<OpenDialog | null>(null);
  const [playingId, setPlayingId] = useState<string | null>(null);
  const [newSectionId, setNewSectionId] = useState<string | null>(null);
  const [done, setDone] = useState<Done | null>(null);
  const [suggested, setSuggested] = useState<LineSuggestions | null>(null);
  const [wantedFilter, setWantedFilter] = useState<SpeakerFilter | null>(null);
  const [wantsHighlights, setWantsHighlights] = useState(false);
  const [showsSpeakers, setShowsSpeakers] = useState(false);
  const [copied, setCopied] = useState<"done" | "failed" | null>(null);
  const place = useSeenPlace();
  /** 狭い画面で見せているもの */
  const [pane, setPane] = useState<PhonePane>("text");
  const { segments } = session.minutes;
  const { speakers, unknownMs } = useMemo(() => speakersOf(segments), [segments]);
  const filter = liveFilter(wantedFilter, speakers);
  const marks = useMemo(() => lineMarks(session.highlights), [session.highlights]);
  // 印を全部外したら、空の本文を見せずに、全部の行へ戻す
  const onlyHighlights = wantsHighlights && marks.size > 0;
  const text = useRef<HTMLDivElement>(null);
  const player = useRef<PlayerHandle>(null);
  // 直した後の提案は、おまけ。作れなくても、直した文字は保存できているので黙っておく
  const suggestFor = (lineId: string) => {
    setSuggested(null);
    minutes.suggestCorrections(id, lineId).then(
      (suggestions) => setSuggested(suggestions.length > 0 ? { lineId, suggestions } : null),
      () => undefined
    );
  };
  const editor = useLineEditor(
    id,
    session,
    feed,
    onLostDraft,
    suggestFor,
    (line) => matchesSpeaker(line, filter) && (!onlyHighlights || marks.has(line.id))
  );
  const candidates = useCandidateCount(session);
  const isLive = isOpenForRecording(summary.state);
  const isStopped = summary.state === "paused" || summary.state === "interrupted";
  const isReady = summary.state === "ready";
  const canPlay = isReady && session.audioAvailable;
  const speakerTool = speakerTools({
    progress: session.speakerProgress,
    isReady,
    canPlay,
    readOnly,
  });
  const hasText = segments.some((line) => (line.text ?? "").trim() !== "");
  const highlighting = highlightTool({
    progress: session.textProgress,
    isReady,
    readOnly,
    hasText,
  });
  const relistening = relistenPlan(session.minutes.segments);
  const topics = useMemo(
    () => (isReady ? topicsOf({ segments, sections: session.sections, sectionHints: readOnly ? [] : session.sectionHints }, summary.durationMs) : []),
    [isReady, segments, session.sections, session.sectionHints, readOnly, summary.durationMs]
  );
  const isListening = lateness(session.minutes.segments).count > 0;
  const heard = recognizedPercent(session.minutes.segments);

  async function run(action: () => Promise<unknown>) {
    setError(null);
    setIsBusy(true);
    try {
      await action();
    } catch (reason) {
      setError(toAppError(reason).message);
    } finally {
      setIsBusy(false);
    }
  }

  const { receive, reload } = feed;
  // 行の部品を描き直させないよう、押した時に今の中身を見る
  const latest = useRef(session);
  latest.current = session;
  const actions = useMemo<LineActions & SummaryActions>(() => {
    const attempt = async (action: () => Promise<unknown>) => {
      setError(null);
      try {
        await action();
      } catch (reason) {
        setError(toAppError(reason).message);
      }
    };
    return {
      playFrom: (ms) => player.current?.playFrom(ms),
      retry: (lineId) =>
        void attempt(async () =>
          receive({ sessionId: id, ...(await minutes.retrySegment(id, lineId)) })
        ),
      revert: (line) =>
        void attempt(async () => {
          receive({ sessionId: id, ...(await minutes.revertSegment(id, line.id)) });
          setDone({
            message: "認識結果に戻しました",
            takeBack: async () =>
              receive({
                sessionId: id,
                ...(await minutes.editSegment(id, line.id, line.text ?? "")),
              }),
          });
        }),
      useOriginal: (line) =>
        void attempt(async () => {
          receive({ sessionId: id, ...(await minutes.editSegment(id, line.id, line.plainText ?? "")) });
          setDone({
            message: "もとの聞き取りの文字にしました",
            takeBack: async () =>
              receive({ sessionId: id, ...(await minutes.revertSegment(id, line.id)) }),
          });
        }),
      setSpeaker: (lineId, name) =>
        void attempt(async () =>
          receive({ sessionId: id, ...(await minutes.setSpeaker(id, lineId, name)) })
        ),
      nameSpeaker: (line, name) =>
        void attempt(async () => {
          await minutes.nameSpeaker(id, line.id, name);
          setDone({
            message:
              name === ""
                ? "付けた名前を外しました"
                : `同じ番号の行ぜんぶを「${name}」にしました`,
            // この行だけの名前に隠れて、前の「ぜんぶ」の名前が見えない時は、間違った戻し方をしない
            takeBack:
              line.speaker?.source === "line"
                ? undefined
                : () =>
                    minutes.nameSpeaker(
                      id,
                      line.id,
                      line.speaker?.source === "named" ? line.speaker.label : ""
                    ),
          });
        }),
      addSection: (atMs) =>
        void attempt(async () => setNewSectionId((await minutes.addSection(id, atMs, "")).id)),
      renameSection: (sectionId, title) =>
        void attempt(() => minutes.renameSection(id, sectionId, title)),
      joinSection: (section) =>
        void attempt(async () => {
          await minutes.removeSection(id, section.id);
          setDone({
            message: "前とつなげました",
            takeBack: () => minutes.addSection(id, section.atMs, section.title),
          });
        }),
      moveSection: (section, atMs) =>
        void attempt(async () => {
          await minutes.moveSection(id, section.id, atMs);
          setDone({
            message: "区切りを動かしました",
            takeBack: () => minutes.moveSection(id, section.id, section.atMs),
          });
        }),
      acceptHint: (atMs) =>
        void attempt(async () =>
          setNewSectionId((await minutes.acceptSectionHint(id, atMs)).id)
        ),
      declineHint: (atMs) => void attempt(() => minutes.declineSectionHint(id, atMs)),
      reviewSuggestion: ({ from, to }) => setDialog({ type: "correction", words: { from, to } }),
      closeSuggestions: () => setSuggested(null),
      markLine: (lineId, keep) =>
        void attempt(async () => {
          const { highlights, droppedHighlightIds } = latest.current;
          const before = choiceBefore(lineId, highlights, droppedHighlightIds);
          await minutes.chooseHighlight(id, lineId, keep);
          setDone({
            message: keep ? "重要な発言に入れました" : "重要な発言から外しました",
            takeBack: () => minutes.chooseHighlight(id, lineId, before),
          });
        }),
      editSummary: (scope, text) => minutes.editSummary(id, scope, text),
      revertSummary: (scope) => minutes.revertSummary(id, scope),
      showLine: (ms) => {
        const line = lineNear(latest.current.minutes.segments, ms);
        // 絞り込んでいて見えない行のこともある
        setWantedFilter(null);
        setWantsHighlights(false);
        setPane("text");
        requestAnimationFrame(() => {
          const element =
            line && text.current?.querySelector<HTMLElement>(`[data-line="${line.id}"]`);
          if (element) {
            element.scrollIntoView({ block: "center" });
            element.querySelector<HTMLElement>(".line-editable, button")?.focus({
              preventScroll: true,
            });
            element.animate([{ backgroundColor: "#ffd9d5" }, { backgroundColor: "transparent" }], {
              duration: 1400,
              easing: "ease",
            });
          }
        });
      },
    };
  }, [id, receive]);

  // 編集を始めたら、前にしたことの「元に戻す」は出しておかない
  const isEditing = session.minutes.draft !== null;
  useEffect(() => {
    if (isEditing) {
      setDone(null);
    }
  }, [isEditing]);

  const takeBack = (action: () => Promise<unknown>) =>
    run(async () => {
      await action();
      setDone(null);
    });

  const learn = ({ from, to }: Words) =>
    run(async () => {
      const entry = await minutes.acceptCandidate(from, to);
      candidates.refresh();
      setDone({ message: `「${from}」→「${entry.surface}」を辞書に入れました。次の録音からも直ります` });
    });

  const reapply = () =>
    run(async () => {
      const { changedCount } = await minutes.reapplyDictionary(id);
      setDone({
        message:
          changedCount > 0
            ? `今の辞書を当て直しました（${changedCount}行が変わりました）`
            : "今の辞書を当て直しました。変わる行はありませんでした",
      });
    });

  /** 柱の話題を押したら、その見出しを一番上に出す */
  function toTopic({ kind, atMs }: Topic) {
    setPane("text");
    const box = text.current?.querySelector(".lines");
    const heading = box?.querySelector<HTMLElement>(`.section-row[data-ms="${atMs}"]`);
    const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
    // 最初の話題は、見出しの前に要約もあるので、いちばん上へ戻す
    const isTop = kind === "start" || topics[0]?.atMs === atMs;
    box?.scrollTo({
      top: isTop || !heading ? 0 : heading.offsetTop,
      behavior: calm ? "auto" : "smooth",
    });
  }

  async function copyAll() {
    try {
      await navigator.clipboard.writeText(copyText(summary.title, segments, session.sections));
      setCopied("done");
    } catch {
      setCopied("failed");
    }
  }
  /** 要約の頼み方を写す。AI へは、利用者が自分で貼る */
  async function copyRequest() {
    setError(null);
    try {
      await navigator.clipboard.writeText(summaryRequest(summary.title, id));
      setDone({ message: "AI への頼み方をコピーしました。つないだ AI に貼り付けて送ってください" });
    } catch {
      setError("コピーできませんでした。もう一度押してください");
    }
  }
  useEffect(() => {
    if (copied) {
      const timer = setTimeout(() => setCopied(null), COPIED_MS);
      return () => clearTimeout(timer);
    }
  }, [copied]);

  async function rename(name: string) {
    setError(null);
    try {
      await minutes.renameSession(id, name, summary.courseName);
    } catch (reason) {
      setError(toAppError(reason).message);
      throw reason;
    }
  }

  async function addMemo(atMs: number | null, text: string) {
    setError(null);
    try {
      return (await minutes.addMemo(id, atMs, text)).id;
    } catch (reason) {
      setError(toAppError(reason).message);
      throw reason;
    }
  }

  const separate = () =>
    run(async () => {
      try {
        await minutes.separateSpeakers(id);
      } catch (reason) {
        const { code } = toAppError(reason);
        if (code === "MODEL_INVALID" || code === "MODEL_MISSING") {
          onSpeakerModelTrouble();
        }
        throw reason;
      }
      // 途中からの続きなら、記録は変わらず知らせも来ないので、様子を取り直す
      reload();
    });

  const pickHighlights = () =>
    run(async () => {
      try {
        await minutes.pickHighlights(id);
      } catch (reason) {
        const { code } = toAppError(reason);
        if (code === "MODEL_INVALID" || code === "MODEL_MISSING") {
          onTextModelTrouble();
        }
        throw reason;
      }
      reload();
    });

  const exportAs = (onConflict: OnConflict) =>
    run(async () => {
      const status = await minutes.exportSession(id, onConflict);
      if (status.type === "failed") {
        setError(status.error.message);
      }
      reload();
    });

  const pickSaveRoot = () =>
    run(async () => {
      const check = await minutes.pickSaveRoot();
      if (!check) {
        return;
      }
      if (!check.accepted) {
        setError(refusal(check));
        return;
      }
      onSaveRoot(check);
      await minutes.exportSession(id, "saveAsNew");
      reload();
    });

  const places = placeTools({
    readOnly,
    isLive,
    isRecording: summary.state === "recording",
    isReady,
    hasText,
    canRelisten: canPlay && relistening.lines > 0,
    speakerTool,
    highlighting,
    isPhone,
  });
  const tools: Readonly<Record<MinutesTool, ToolButton>> = {
    stop: {
      label: "停止する",
      Icon: Square,
      about: "録音を止めて、議事録に仕上げます",
      isDisabled: isBusy,
      onChoose: () => void run(() => minutes.stopRecording(id)),
    },
    onlyHighlights: {
      label: "重要だけ見る",
      Icon: Flag,
      about:
        marks.size > 0
          ? "重要な発言と見出しだけを出します。もう一度押すと、全部の行に戻ります"
          : highlighting === "working"
            ? "重要な発言を選んでいます。終わると押せます"
            : "重要な発言は、まだありません。行の右に出る旗を押すと、自分で入れられます",
      isOn: onlyHighlights,
      isDisabled: marks.size === 0,
      onChoose: () => setWantsHighlights(!onlyHighlights),
    },
    copy: {
      label:
        copied === "done"
          ? "コピーしました"
          : copied === "failed"
            ? "コピーできません"
            : "全文をコピー",
      Icon: Copy,
      about: "名前・見出し・時刻・話者・本文を、文字で写します。候補と自分のメモは入りません",
      isDisabled: !hasText,
      onChoose: () => void copyAll(),
    },
    section: {
      label: "ここで区切る",
      Icon: Split,
      about: "話題が変わったところで押すと、今の位置に区切りが入ります",
      isDisabled: isBusy,
      onChoose: () =>
        void run(async () => setNewSectionId((await minutes.addSection(id, null, "")).id)),
    },
    pause: {
      label: "一時停止",
      Icon: Pause,
      about: "録音をいったん止めます。あとで続きから録れます",
      isDisabled: isBusy,
      onChoose: () => void run(() => minutes.pauseRecording(id)),
    },
    rename: {
      label: "名前と授業名を変える",
      Icon: Pencil,
      about: "授業名は、辞書の言葉を授業ごとに使い分ける時の目印になります",
      onChoose: () => setDialog({ type: "rename" }),
    },
    export: {
      label: "ファイルに書き出す",
      Icon: Download,
      about: "議事録.md と音声.wav を、保存先に書き出します",
      isDisabled: isBusy || isEditing,
      onChoose: () => void exportAs("ask"),
    },
    folder: {
      label: "フォルダを開く",
      Icon: FolderOpen,
      about: "議事録.md と音声.wav のある場所を開きます",
      isDisabled: isBusy,
      onChoose: () => void run(() => minutes.openFolder(id)),
    },
    share: {
      label: "共有する",
      Icon: Share2,
      about: "議事録.md と音声.wav を、選んだアプリへ渡します",
      isDisabled: isBusy,
      onChoose: () => void run(() => minutes.share(id)),
    },
    saveCopy: {
      label: "端末に保存",
      Icon: HardDriveDownload,
      about: "議事録.md と音声.wav の写しを、選んだフォルダに置きます",
      isDisabled: isBusy,
      onChoose: () =>
        void run(async () => {
          if (await minutes.saveCopy(id)) {
            setDone({ message: "選んだフォルダに保存しました" });
          }
        }),
    },
    delete: {
      label: "この録音を削除…",
      Icon: Trash2,
      about: "消す前に、何が残って何が消えるかを確かめます",
      isDisabled: isBusy || isEditing,
      onChoose: () => setDialog({ type: "delete" }),
    },
    correction: {
      label: "一括修正",
      Icon: Replace,
      about: "同じ間違いを、まとめて直します",
      onChoose: () => setDialog({ type: "correction", words: NO_WORDS }),
    },
    summary: {
      label: "AI に要約を頼む",
      Icon: Bot,
      about: isAiLinkOn
        ? "つないだ AI に貼る、頼みの文をコピーします。できた要約は、この画面に出ます"
        : "先に、設定の「AI とつなぐ」をオンにします。押すと、設定の画面を開きます",
      onChoose: () => (isAiLinkOn ? void copyRequest() : onAiSettings()),
    },
    candidates: {
      label: `辞書の候補${candidates.count > 0 ? `（${candidates.count}）` : ""}`,
      Icon: WholeWord,
      about: "直した言葉から、辞書に入れるものを選びます",
      onChoose: () => setDialog({ type: "candidates" }),
    },
    reapply: {
      label: "辞書を当て直す",
      Icon: WholeWord,
      about: "今の辞書で、自分で直していない行を直します",
      isDisabled: isBusy,
      onChoose: () => void reapply(),
    },
    relisten: {
      label: isListening ? "聞き直しています…" : "聞き取りからやり直す",
      Icon: History,
      about: isListening
        ? "聞き取りが終わってから押せます"
        : "自分で直していない行を、音声から聞き直します",
      isDisabled: isBusy || isEditing || isListening,
      onChoose: () => setDialog({ type: "relisten" }),
    },
    separate: {
      label: session.speakerProgress === "paused" ? "話者の続きを分ける" : "話者を分ける",
      Icon: AudioWaveform,
      about: hasSpeakerModel
        ? "声の似かたで、話者1・話者2のように行を分けます"
        : "声を聞き分けるモデルが要ります。押すと、設定の画面を開きます",
      isDisabled: isBusy,
      onChoose: () => (hasSpeakerModel ? void separate() : onSettings()),
    },
    highlights: {
      label: highlighting === "again" ? "重要な発言を選び直す" : "重要な発言を選ぶ",
      Icon: Flag,
      about: hasTextModel
        ? `${THIS_DEVICE}の中だけで、大事そうな発言と、区切りの代表文を抜き出します`
        : "文を読むモデルが要ります。押すと、設定の画面を開きます",
      isDisabled: isBusy,
      onChoose: () => (hasTextModel ? void pickHighlights() : onSettings()),
    },
  };

  const lines = segments.filter((line) => line.status !== "empty").length;
  return (
    <div className="detail">
      <header className="head">
        <div className="head-title">
          <NameField
            name={givenName(summary)}
            isNew={isNew && givenName(summary) === ""}
            canChange={!readOnly}
            onSave={rename}
          />
          <div className="meta">
            <span className="meta-date">{startedAt(summary.createdAt)}</span>
            {summary.state === "recording" && !readOnly && (
              <MicPicker sessionId={id} onError={setError} />
            )}
            {!isLive && <span>{formatClock(summary.durationMs)}</span>}
            {speakers.length > 0 && (
              <button
                type="button"
                className="meta-speakers"
                aria-expanded={showsSpeakers || filter !== null}
                title="話者ごとの長さを見たり、1人だけを読んだりできます"
                onClick={() => {
                  setShowsSpeakers(!(showsSpeakers || filter !== null));
                  setWantedFilter(null);
                }}
              >
                話者{speakers.length}人
              </button>
            )}
            {marks.size > 0 && <span>重要{marks.size}件</span>}
            {summary.courseName && <span className="meta-course">{summary.courseName}</span>}
          </div>
        </div>
        {isLive && <LiveClock summary={summary} />}
        {summary.state === "finalizing" && (
          <span className="tool-status" role="status">
            <LoaderCircle className="spin" size={18} strokeWidth={1.8} aria-hidden />
            {heard === null ? "仕上げています…" : `文字にしています ${heard}%`}
          </span>
        )}
        <div className="acts">
          {places.front.map((tool) => {
            const { label, Icon, about, isOn, isDisabled, onChoose } = tools[tool];
            return (
              <button
                key={tool}
                type="button"
                className={`btn ${tool === "stop" ? "btn-main btn-stop" : ""}`}
                title={about}
                aria-pressed={isOn}
                disabled={isDisabled}
                onClick={onChoose}
              >
                <Icon size={18} strokeWidth={1.9} aria-hidden />
                <span>{label}</span>
              </button>
            );
          })}
          <Menu
            label={
              candidates.count > 0
                ? `そのほかの操作（辞書の候補が${candidates.count}件あります）`
                : "そのほかの操作"
            }
            hasNews={candidates.count > 0 && !readOnly}
            items={places.menu.flatMap((group, at) =>
              group.map((tool, index) => ({
                key: tool,
                ...tools[tool],
                startsGroup: at > 0 && index === 0,
              }))
            )}
          />
        </div>
      </header>

      <div className="bars">
      {error && <InlineError message={error} />}
      {readOnly && (
        <div className="notice notice-warning" role="status">
          <CircleAlert size={18} strokeWidth={2} aria-hidden />
          <span>
            新しい版のアプリで作られた議事録です。壊さないよう、見るだけにしています。直すには、アプリを新しくしてください。
          </span>
        </div>
      )}
      {isReady && !readOnly && (
        <ExportNotice
          status={summary.exportStatus}
          isBusy={isBusy}
          onExport={(onConflict) => void exportAs(onConflict)}
          onOpenFolder={() => void run(() => minutes.openFolder(id))}
          onPickSaveRoot={() => void pickSaveRoot()}
        />
      )}
      {isStopped && (
        <ResumePanel
          isInterrupted={summary.state === "interrupted"}
          isBusy={isBusy}
          onResume={(deviceId) => void run(() => minutes.resumeRecording(id, deviceId))}
          onError={setError}
        />
      )}

      {speakers.length > 0 && (showsSpeakers || filter) && (
        <SpeakerBar
          speakers={speakers}
          unknownMs={unknownMs}
          filter={filter}
          isLive={isLive}
          onFilter={setWantedFilter}
        />
      )}

      </div>

      <PhoneTabs shown={pane} onShow={setPane} />
      <div className="body" data-pane={pane}>
        {isLive || summary.state === "finalizing" ? (
          <LiveSpine summary={summary} isEmpty={lines === 0} />
        ) : (
          <Spine topics={topics} highlights={session.highlights} place={place} onGo={toTopic} />
        )}
      <LineList
        ref={text}
        place={place}
        onlyHighlights={onlyHighlights}
        session={session}
        speakers={speakers}
        filter={filter}
        playingId={playingId}
        canPlay={canPlay}
        newSectionId={newSectionId}
        suggested={suggested}
        onSectionNamed={() => setNewSectionId(null)}
        editor={editor}
        actions={actions}
      />
        <MemoPanel
          memos={session.memos}
          summary={summary}
          isLive={isLive}
          canChange={!readOnly}
          place={place}
          onShow={actions.showLine}
          onAdd={addMemo}
          onRemove={(memo) =>
            void run(async () => {
              await minutes.removeMemo(id, memo.id);
              setDone({
                message: "メモを消しました",
                takeBack: () => minutes.addMemo(id, memo.atMs, memo.text),
              });
            })
          }
        />
      </div>

      {done && (
        <div className="notice undo" role="status">
          <CircleCheck className="text-ok" size={18} strokeWidth={2} aria-hidden />
          <span>{done.message}</span>
          {done.takeBack && (
            <button
              type="button"
              className="btn btn-small"
              disabled={isBusy}
              onClick={() => void takeBack(done.takeBack!)}
            >
              元に戻す
            </button>
          )}
          {done.learn && (
            <button
              type="button"
              className="btn btn-small"
              disabled={isBusy}
              onClick={() => void learn(done.learn!)}
            >
              辞書にも入れる
            </button>
          )}
          <button
            type="button"
            className="btn-icon"
            aria-label="この知らせを閉じる"
            title="閉じる"
            onClick={() => setDone(null)}
          >
            <X size={18} strokeWidth={1.8} aria-hidden />
          </button>
        </div>
      )}
      {canPlay ? (
        <PlayerBar
          ref={player}
          sessionId={id}
          segments={session.minutes.segments}
          durationMs={summary.durationMs}
          onLine={setPlayingId}
          onBroken={reload}
        />
      ) : (
        isReady && wasExported(summary.exportStatus) && <NoAudio onSearch={reload} />
      )}

      <footer className="stat">
        <Lag session={session} />
        {speakerTool === "working" && <Working label="話者を整理しています…" />}
        {highlighting === "working" && <Working label="重要な発言を選んでいます…" />}
        <SaveState
          exportStatus={summary.exportStatus}
          isReady={isReady}
          isSaving={editor.status.type === "saving"}
          hasUnsaved={hasUnsaved || editor.status.type === "failed"}
        />
      </footer>

      {dialog?.type === "correction" && (
        <CorrectionDialog
          session={session}
          initial={dialog.words}
          onClose={() => setDialog(null)}
          onOpenLine={(lineId) => {
            setDialog(null);
            editor.open(lineId);
          }}
          onApplied={(reply, words) => {
            setDialog(null);
            setSuggested(null);
            setDone({
              message:
                reply.changedPlaces > 0
                  ? `「${words.from}」を「${words.to}」に直しました（${reply.changedPlaces}か所・${reply.changedLines}行）`
                  : `これから届く行の「${words.from}」を「${words.to}」に直します`,
              takeBack: () => minutes.removeCorrection(id, reply.ruleId),
              learn: canLearn(words) ? words : undefined,
            });
          }}
        />
      )}
      {dialog?.type === "candidates" && (
        <CandidatesDialog
          sessionId={id}
          isLive={isLive}
          onAnswered={candidates.refresh}
          onReapply={() => {
            setDialog(null);
            void reapply();
          }}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog?.type === "relisten" && (
        <RelistenDialog
          sessionId={id}
          plan={relistening}
          usesDictionary={usesDictionaryInRecognition}
          onStarted={() => {
            setDialog(null);
            setSuggested(null);
            setDone(null);
          }}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog?.type === "delete" && (
        <DeleteDialog
          summary={summary}
          onDeleted={onDeleted}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog?.type === "rename" && (
        <RenameDialog
          summary={summary}
          onRenamed={() => undefined}
          onClose={() => setDialog(null)}
        />
      )}
    </div>
  );
}

/** 一括修正の言葉を、辞書にも入れられるか。消すだけの修正と、辞書には長すぎる言葉は入れられない */
function canLearn({ from, to }: Words): boolean {
  return [from, to].every((word) => word.trim() !== "" && [...word].length <= MAX_WORD_CHARS);
}

/** 一度は書き出せている（音声.wav があるはず）か */
function wasExported(status: ExportStatus): boolean {
  return status.type === "saved" || status.type === "conflict";
}

/** 裏で進んでいることの知らせ */
function Working({ label }: { readonly label: string }) {
  return (
    <span className="footer-item" role="status">
      <LoaderCircle className="spin" size={15} strokeWidth={1.8} aria-hidden />
      {label}
    </span>
  );
}

function Lag({ session }: { readonly session: LoadedSession }) {
  const late = lateness(session.minutes.segments);
  if (late.count === 0) {
    return (
      <span className="footer-item">
        <FileText size={15} strokeWidth={1.8} aria-hidden />
        {session.summary.state === "recording" ? "遅れなし" : "すべて文字になりました"}
      </span>
    );
  }
  const seconds = Math.max(1, Math.round(late.ms / 1000));
  return (
    <span className="footer-item">
      <Hourglass size={15} strokeWidth={1.8} aria-hidden />
      {session.summary.state === "recording"
        ? `約${seconds}秒遅れて聞き取り中`
        : `残り${formatRest(late.ms)}を文字にしています`}
    </span>
  );
}

function SaveState({
  exportStatus,
  isReady,
  isSaving,
  hasUnsaved,
}: {
  readonly exportStatus: ExportStatus;
  readonly isReady: boolean;
  readonly isSaving: boolean;
  readonly hasUnsaved: boolean;
}) {
  if (hasUnsaved) {
    return (
      <span className="footer-item text-error">
        <CircleAlert size={15} strokeWidth={2} aria-hidden />
        まだ保存できていません
      </span>
    );
  }
  if (isSaving) {
    return (
      <span className="footer-item">
        <LoaderCircle className="spin" size={15} strokeWidth={1.8} aria-hidden />
        保存しています…
      </span>
    );
  }
  switch (exportStatus.type) {
    case "saved":
      return (
        <span className="footer-item">
          <CircleCheck className="text-ok" size={15} strokeWidth={2} aria-hidden />
          <span>
            {isPhone ? "アプリの中に保存しました" : <>保存しました：<span className="path">{exportStatus.folder}</span></>}
          </span>
        </span>
      );
    case "failed":
    case "conflict":
      return (
        <span className="footer-item">
          <Save size={15} strokeWidth={1.8} aria-hidden />
          アプリの中には保存しました（議事録.md はまだです）
        </span>
      );
    case "pending":
      return (
        <span className="footer-item">
          <CircleCheck className="text-ok" size={15} strokeWidth={2} aria-hidden />
          保存しました。議事録.md もすぐに書き直します
        </span>
      );
    default:
      return (
        <span className="footer-item">
          <Save size={15} strokeWidth={1.8} aria-hidden />
          {isReady ? "書き出しています…" : "音声と文字を自動で保存しています"}
        </span>
      );
  }
}
