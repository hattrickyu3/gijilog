import { lazy, Suspense, useEffect, useRef, useState } from "react";
import {
  ArrowRight,
  BookOpen,
  FlaskConical,
  List,
  LoaderCircle,
  Menu as MenuIcon,
  Search,
  Settings,
} from "lucide-react";

import {
  addAlert,
  isOpenForRecording,
  settleAudioAlerts,
  toAppError,
  type Alert,
} from "./domain/minutesDisplay";
import { DictionaryPage } from "./features/dictionary/DictionaryPage";
import { useAudioImport } from "./features/library/useAudioImport";
import { LibraryPage } from "./features/library/LibraryPage";
import { LiveClock } from "./features/minutes/LiveClock";
import { MinutesPage } from "./features/minutes/MinutesPage";
import { useSessionFeed } from "./features/minutes/useSessionFeed";
import { AI_CHAPTER, SettingsPage } from "./features/settings/SettingsPage";
import { useModelDownload } from "./features/settings/useModelDownload";
import { CloseDialog } from "./features/shell/CloseDialog";
import { Menu } from "./features/shell/Menu";
import { InlineError, Notices } from "./features/shell/Notices";
import { BackButton, TitleBar } from "./features/shell/TitleBar";
import { usePhoneBack } from "./features/shell/usePhoneBack";
import type { Bootstrap } from "./generated/Bootstrap";
import type { SessionSummary } from "./generated/SessionSummary";
import { isTauriRuntime, minutes, onAppEvents } from "./infra/tauriBridge";
import "./styles/index.css";

type Page = "library" | "minutes" | "dictionary" | "settings" | "check";

// 任意のパスを受け取る動作確認は、配布用のビルドに入れない（設計書 7.1）
const EngineCheck = import.meta.env.DEV
  ? lazy(() => import("./features/dev/EngineCheck").then((m) => ({ default: m.EngineCheck })))
  : null;

/** 左上の三本線で開く、画面の行き先 */
const PAGES = [
  { page: "library", label: "録音の一覧", Icon: List },
  { page: "dictionary", label: "辞書", Icon: BookOpen },
  { page: "settings", label: "設定", Icon: Settings },
  ...(EngineCheck ? [{ page: "check", label: "確認", Icon: FlaskConical } as const] : []),
] as const;

/** 録音を始めるのに要る、モデルと保存先が揃っているか */
function isPrepared({ settings, models }: Bootstrap): boolean {
  return settings.saveRoot !== null && models.some((m) => m.selected && m.state === "ready");
}

export function App() {
  const [page, setPage] = useState<Page>("library");
  const [bootstrap, setBootstrap] = useState<Bootstrap | null>(null);
  const [startError, setStartError] = useState<string | null>(null);
  /** 開いている議事録。録音している議事録とは別のことがある */
  const [openId, setOpenId] = useState<string | null>(null);
  const [recording, setRecording] = useState<SessionSummary | null>(null);
  const [recoveredIds, setRecoveredIds] = useState<readonly string[]>([]);
  const [alerts, setAlerts] = useState<readonly Alert[]>([]);
  // 知らせの帯を閉じても、保存できていないことは残す
  const [unsavedIds, setUnsavedIds] = useState<readonly string[]>([]);
  const [isClosing, setIsClosing] = useState(false);
  /** 一覧で探している言葉と、選んでいる録音。ほかの画面から戻っても残す */
  const [query, setQuery] = useState("");
  const [chosenId, setChosenId] = useState<string | null>(null);
  /** 設定を開いた時に見せる項目 */
  const [settingsAt, setSettingsAt] = useState<string | null>(null);
  /** この画面から始めたばかりの録音 */
  const [startedId, setStartedId] = useState<string | null>(null);
  /** 要約づくり。アプリ全体で1つだけで、画面を切り替えても続く */
  const feed = useSessionFeed(openId);
  const { reload } = feed;
  const download = useModelDownload({
    model: (model) =>
      changeBootstrap((shown) => ({
        ...shown,
        models: shown.models.map((m) => (m.variant === model.variant ? model : m)),
      })),
    speaker: (speakerModel) => {
      changeBootstrap((shown) => ({ ...shown, speakerModel }));
      // 待っていた議事録があれば、話者を分け始めている
      reload();
    },
    text: (textModel) => {
      changeBootstrap((shown) => ({ ...shown, textModel }));
      reload();
    },
  });

  /** 取り込みが済んだ時に、見ている物を横取りしてよいか。一覧で待っている時だけ */
  const isWaitingInList = useRef(false);
  isWaitingInList.current = page === "library" && recording === null;
  const audioImport = useAudioImport({
    // 前の失敗の知らせは、選び直した時に片づける
    onStarted: () => setAlerts((shown) => shown.filter((alert) => alert.code !== "IMPORT_FAILED")),
    onImported: (view) => isWaitingInList.current && open(view.id),
    onFailed: (message) =>
      setAlerts((shown) =>
        addAlert(shown, { code: "IMPORT_FAILED", severity: "error", sessionId: null, message })
      ),
  });

  function changeBootstrap(change: (bootstrap: Bootstrap) => Bootstrap) {
    setBootstrap((shown) => shown && change(shown));
  }

  /** 声と文を読むモデルの様子を取り直す。壊れていれば、設定の画面で取り直せるようになる */
  function refreshModels() {
    minutes.bootstrap().then(
      ({ speakerModel, textModel }) =>
        changeBootstrap((shown) => ({ ...shown, speakerModel, textModel })),
      () => undefined
    );
  }

  function openSettings(chapter: string | null = null) {
    setSettingsAt(chapter);
    setPage("settings");
  }

  function open(sessionId: string) {
    setOpenId(sessionId);
    setChosenId(sessionId);
    setPage("minutes");
  }

  useEffect(() => {
    if (!isTauriRuntime()) {
      setStartError("この画面はアプリの中で動きます。アプリとして起動してください。");
      return;
    }
    const events = onAppEvents({
      "app:alert": (alert) => {
        setAlerts((shown) => addAlert(shown, alert));
        const { code, sessionId } = alert;
        if (sessionId && (code === "STORE_WRITE_FAILED" || code === "STORE_SAVED")) {
          setUnsavedIds((shown) => [
            ...shown.filter((id) => id !== sessionId),
            ...(code === "STORE_WRITE_FAILED" ? [sessionId] : []),
          ]);
        }
        if (code === "SPEAKERS_UNAVAILABLE" || code === "HIGHLIGHTS_UNAVAILABLE") {
          // 話者を分ける処理か、文を読む処理（重要な発言・区切りの候補）が止まった。モデルが壊れていることもあるので、両方の様子を取り直す
          reload();
          refreshModels();
        }
      },
      // 同時に録音できるのは1件だけなので、録音中の知らせが来たものが、今の録音になる
      "session:updated": ({ summary }) =>
        setRecording((shown) => {
          if (isOpenForRecording(summary.state)) {
            return summary;
          }
          return shown?.id === summary.id ? null : shown;
        }),
      "recording:level": (level) => {
        if (level.level > 0 && level.sessionId !== null) {
          setAlerts(settleAudioAlerts);
        }
      },
      "app:close-requested": () => setIsClosing(true),
    });
    events.ready
      .then(minutes.bootstrap)
      .then(async (loaded) => {
        setBootstrap(loaded);
        setRecoveredIds(loaded.recoveredIds);
        if (loaded.activeSessionId) {
          setRecording(await minutes.session(loaded.activeSessionId));
          open(loaded.activeSessionId);
        } else if (!isPrepared(loaded)) {
          setPage("settings");
        }
      })
      .catch((reason) => setStartError(toAppError(reason).message));
    return events.stop;
  }, []);

  usePhoneBack(page === "library", () => setPage("library"));

  const isShowingRecording = page === "minutes" && openId === recording?.id;

  return (
    <div className="app">
      <TitleBar
        lead={
          page === "library" ? (
            <Menu
              label="メニュー"
              Icon={MenuIcon}
              look="tbtn"
              opens="right"
              items={PAGES.map(({ page: target, label, Icon }) => ({
                key: target,
                label,
                Icon,
                isCurrent: page === target,
                onChoose: () => (target === "settings" ? openSettings() : setPage(target)),
              }))}
            />
          ) : (
            <BackButton onBack={() => setPage("library")} />
          )
        }
      >
        {page === "library" && (
          <label className="search tbar-search">
            <Search size={16} strokeWidth={1.9} aria-hidden />
            <input
              type="search"
              aria-label="録音を探す"
              placeholder="録音や授業の名前を探す"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape") {
                  setQuery("");
                }
              }}
            />
          </label>
        )}
      </TitleBar>

      {recording && !isShowingRecording && page !== "library" && (
        <div className="recording-strip">
          <LiveClock summary={recording} showsLevel />
          <button type="button" className="btn btn-main" onClick={() => open(recording.id)}>
            <span>録音の画面へ</span>
            <ArrowRight size={18} strokeWidth={1.9} aria-hidden />
          </button>
        </div>
      )}
      <Notices
        alerts={alerts}
        onDismiss={(code) => setAlerts((shown) => shown.filter((a) => a.code !== code))}
      />

      <main className="screen">
        {page === "check" && EngineCheck ? (
          <Suspense fallback={<Loading />}>
            <EngineCheck />
          </Suspense>
        ) : startError ? (
          <div className="page">
            <InlineError message={startError} />
          </div>
        ) : !bootstrap ? (
          <Loading isStarting />
        ) : page === "settings" ? (
          <SettingsPage
            bootstrap={bootstrap}
            isRecording={recording !== null}
            startsAt={settingsAt}
            download={download}
            onChange={changeBootstrap}
            onWorkTurned={reload}
            onList={() => setPage("library")}
            onDictionary={() => setPage("dictionary")}
          />
        ) : page === "dictionary" ? (
          <DictionaryPage />
        ) : page === "minutes" && openId ? (
          <MinutesPage
            feed={feed}
            usesDictionaryInRecognition={bootstrap.settings.dictionaryInRecognition}
            hasSpeakerModel={bootstrap.speakerModel.state === "ready"}
            onSpeakerModelTrouble={refreshModels}
            hasTextModel={bootstrap.textModel.state === "ready"}
            onTextModelTrouble={refreshModels}
            isAiLinkOn={bootstrap.settings.aiLink}
            onAiSettings={() => openSettings(AI_CHAPTER)}
            onSettings={() => openSettings()}
            hasUnsaved={unsavedIds.includes(openId)}
            isNew={startedId === openId}
            onDeleted={() => {
              setPage("library");
              setOpenId(null);
            }}
            onSaveRoot={({ path }) =>
              changeBootstrap((shown) => ({
                ...shown,
                settings: { ...shown.settings, saveRoot: path },
              }))
            }
            onLostDraft={(text) =>
              setAlerts((shown) =>
                addAlert(shown, {
                  code: "DRAFT_LOST",
                  severity: "error",
                  sessionId: openId,
                  message: `画面を離れる時に、直した文字を保存できませんでした。もう一度入れてください：${text}`,
                })
              )
            }
          />
        ) : (
          <LibraryPage
            bootstrap={bootstrap}
            recording={recording}
            recoveredIds={recoveredIds}
            audioImport={audioImport}
            query={query}
            chosenId={chosenId}
            onChoose={setChosenId}
            onStarted={(view) => {
              // 前の録音の知らせは片づけ、始める間に届いた、この録音の知らせは残す
              setAlerts((shown) => shown.filter((alert) => alert.sessionId === view.id));
              setRecording(view);
              setStartedId(view.id);
              open(view.id);
            }}
            onOpen={open}
            onDeleted={(id) => setOpenId((shown) => (shown === id ? null : shown))}
            onSettings={() => openSettings()}
            onDismissRecovered={() => setRecoveredIds([])}
          />
        )}
      </main>

      {isClosing && (
        <CloseDialog
          recording={recording}
          isImporting={audioImport.running !== null}
          onCancel={() => setIsClosing(false)}
        />
      )}
    </div>
  );
}

/** 起動が長引いた時だけ、わけを出す。ふだんの起動は、これより早く終わる */
const EXPLAIN_AFTER_MS = 3000;

function Loading({ isStarting = false }: { readonly isStarting?: boolean }) {
  const [isLong, setIsLong] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setIsLong(true), EXPLAIN_AFTER_MS);
    return () => window.clearTimeout(timer);
  }, []);
  return (
    <div className="page">
      <div className="empty" role="status">
        <LoaderCircle className="spin" size={24} strokeWidth={1.8} aria-hidden />
        <p>
          読み込んでいます…
          {isStarting && isLong && (
            <>
              <br />
              前の版の録音や設定を引き継いでいる時は、1分ほどかかることがあります。
            </>
          )}
        </p>
      </div>
    </div>
  );
}
