import { lazy, Suspense, useEffect, useRef, useState, type ReactNode } from "react";
import {
  ArrowRight,
  AudioLines,
  BookOpen,
  Bot,
  Check,
  CircleCheck,
  Flag,
  HardDrive,
  Info,
  Mic,
  Split,
  type LucideIcon,
} from "lucide-react";

import { chosenMic } from "../../domain/library";
import { toAppError } from "../../domain/minutesDisplay";
import type { Bootstrap } from "../../generated/Bootstrap";
import type { DictionaryEntryView } from "../../generated/DictionaryEntryView";
import type { SettingsPatch } from "../../generated/SettingsPatch";
import { isPhone } from "../../infra/platform";
import { appVersion, minutes } from "../../infra/tauriBridge";
import { APP_NAME } from "../shell/appName";
import { InlineError } from "../shell/Notices";
import { Switch } from "../shell/Switch";
import { HighlightStep } from "./HighlightStep";
import { AiLinkStep } from "./AiLinkStep";
import { MicStep } from "./MicStep";
import { ModelStep } from "./ModelStep";
import { PrivacyStep } from "./PrivacyStep";
import { SaveRootStep } from "./SaveRootStep";
import { SectionStep } from "./SectionStep";
import { SettingRow } from "./SettingRow";
import { SpeakerStep } from "./SpeakerStep";
import { useMics } from "./useMics";
import type { ModelDownload } from "./useModelDownload";

const Licenses = lazy(() => import("./Licenses").then((m) => ({ default: m.Licenses })));

/** 認識に使うCPUの量の選択肢（スレッド数） */
const THREAD_CHOICES = [1, 2, 4, 6, 8, 12, 16] as const;
/** 見出しの上の端からこの近さ（px）に来たら、その項目を見ているとみなす */
const READING_LINE = 80;

interface Chapter {
  readonly id: string;
  readonly name: string;
  readonly Icon: LucideIcon;
  readonly content: ReactNode;
}

/** 議事録の画面から、ここへ案内する */
export const AI_CHAPTER = "ai";

/** S1 初回設定と S5 設定。中身は同じで、録音に要る3つが揃うまでは、足りないものを上に出す */
export function SettingsPage({
  bootstrap,
  isRecording,
  startsAt,
  download,
  onChange,
  onWorkTurned,
  onList,
  onDictionary,
}: {
  readonly bootstrap: Bootstrap;
  readonly isRecording: boolean;
  /** 開いた時に見せる項目。無ければ、いちばん上 */
  readonly startsAt: string | null;
  readonly download: ModelDownload;
  readonly onChange: (change: (bootstrap: Bootstrap) => Bootstrap) => void;
  /** 話者を分けるか、重要な発言を選ぶか、区切りの候補の選び方の設定を変えた。開いている議事録の様子が変わっていることがある */
  readonly onWorkTurned: () => void;
  readonly onList: () => void;
  readonly onDictionary: () => void;
}) {
  const { mics, error: micError, refresh: refreshMics } = useMics();
  const { settings, models } = bootstrap;
  const missing = [
    !models.some((m) => m.selected && m.state === "ready") && { name: "モデル", id: "listening" },
    mics !== null && !chosenMic(mics, settings.micDeviceId) && { name: "マイク", id: "recording" },
    settings.saveRoot === null && { name: "保存先", id: "saving" },
  ].filter((one) => one !== false);
  // 初めての準備が終わった時だけ、次にすることを出す
  const wasMissing = useRef(false);
  wasMissing.current ||= missing.length > 0;

  const keepSettings = (next: Bootstrap["settings"]) =>
    onChange((shown) => ({ ...shown, settings: next }));
  const keepWork = (next: Bootstrap["settings"]) => {
    keepSettings(next);
    onWorkTurned();
  };

  const chapters: readonly Chapter[] = [
    {
      id: "recording",
      name: "録音",
      Icon: Mic,
      content: (
        <>
          {micError && <InlineError message={micError} />}
          <MicStep
            mics={mics}
            chosenId={settings.micDeviceId}
            isLocked={isRecording}
            onRefresh={refreshMics}
            onChange={keepSettings}
          />
        </>
      ),
    },
    {
      id: "listening",
      name: "文字起こし",
      Icon: AudioLines,
      content: (
        <>
          <ModelStep
            models={models}
            isLocked={isRecording}
            download={download}
            onChange={(next) => onChange((shown) => ({ ...shown, models: next }))}
          />
          <DictionarySettings
            isOn={settings.dictionaryInRecognition}
            onChange={keepSettings}
            onDictionary={onDictionary}
          />
          <ThreadsSetting chosen={settings.recordingThreads} onChange={keepSettings} />
        </>
      ),
    },
    {
      id: "topics",
      name: "区切りと話者",
      Icon: Split,
      content: (
        <>
          <SectionStep
            method={settings.sectionMethod}
            model={bootstrap.textModel}
            onChange={keepWork}
          />
          <SpeakerStep
            isOn={settings.separateSpeakers}
            model={bootstrap.speakerModel}
            download={download}
            onChange={keepWork}
          />
        </>
      ),
    },
    {
      id: "highlights",
      name: "重要の印",
      Icon: Flag,
      content: (
        <HighlightStep
          isOn={settings.pickHighlights}
          model={bootstrap.textModel}
          download={download}
          onChange={keepWork}
        />
      ),
    },
    // Android 版には入れていない（PRIVACY.md）
    ...(isPhone
      ? []
      : [
          {
            id: AI_CHAPTER,
            name: "AI とつなぐ",
            Icon: Bot,
            content: <AiLinkStep onTurned={(aiLink) => keepSettings({ ...settings, aiLink })} />,
          },
        ]),
    {
      id: "saving",
      name: "保存",
      Icon: HardDrive,
      content: (
        <SaveRootStep
          saveRoot={settings.saveRoot}
          onChange={(saveRoot) => keepSettings({ ...settings, saveRoot })}
        />
      ),
    },
    {
      id: "about",
      name: "このアプリについて",
      Icon: Info,
      content: (
        <>
          <PrivacyStep />
          <AboutSettings />
        </>
      ),
    },
  ];
  const { box, current, goTo } = useChapters(chapters.length);
  useEffect(() => {
    if (startsAt !== null) {
      goTo(chapters.findIndex(({ id }) => id === startsAt));
    }
    // 開いた時の1回だけ
  }, []);

  return (
    <div className="settings">
      <nav className="side" aria-label="設定の項目">
        <h1>設定</h1>
        {chapters.map(({ id, name, Icon }, index) => (
          <button
            key={id}
            type="button"
            aria-current={index === current}
            onClick={() => goTo(index)}
          >
            <Icon size={18} strokeWidth={1.9} aria-hidden />
            {name}
          </button>
        ))}
        <p>
          <Check size={18} strokeWidth={1.9} aria-hidden />
          変更はすぐに保存されます
        </p>
      </nav>

      <div ref={box} className="chapters">
        {missing.length > 0 ? (
          <div className="notice notice-warning setup" role="status">
            <span>録音を始めるには、あと{missing.length}つ準備が要ります。</span>
            {missing.map(({ name, id }) => (
              <button
                key={id}
                type="button"
                className="btn"
                onClick={() => goTo(chapters.findIndex((one) => one.id === id))}
              >
                {name}
              </button>
            ))}
          </div>
        ) : (
          wasMissing.current &&
          mics !== null && (
            <div className="notice setup" role="status">
              <CircleCheck className="text-ok" size={18} strokeWidth={2} aria-hidden />
              <span>準備ができました。録音を始められます。</span>
              <button type="button" className="btn btn-main" onClick={onList}>
                録音の一覧へ
                <ArrowRight size={18} strokeWidth={1.9} aria-hidden />
              </button>
            </div>
          )
        )}
        {chapters.map(({ id, name, content }) => (
          <section key={id} aria-label={name} data-chapter>
            <h2>{name}</h2>
            {content}
          </section>
        ))}
      </div>
    </div>
  );
}

/** 左の項目と、右の位置をそろえる。押した時は、滑り終わるまで印を動かし直さない */
function useChapters(count: number) {
  const box = useRef<HTMLDivElement>(null);
  const [current, setCurrent] = useState(0);
  const isGoing = useRef(false);

  useEffect(() => {
    const element = box.current;
    if (!element) {
      return;
    }
    const chapters = () => [...element.querySelectorAll<HTMLElement>("[data-chapter]")];
    const notice = () => {
      if (!isGoing.current) {
        const line = element.scrollTop + READING_LINE;
        setCurrent(Math.max(0, chapters().findLastIndex((one) => one.offsetTop <= line)));
      }
    };
    const release = () => (isGoing.current = false);
    element.addEventListener("scroll", notice, { passive: true });
    element.addEventListener("scrollend", release);
    element.addEventListener("wheel", release, { passive: true });
    return () => {
      element.removeEventListener("scroll", notice);
      element.removeEventListener("scrollend", release);
      element.removeEventListener("wheel", release);
    };
  }, [count]);

  function goTo(index: number) {
    const element = box.current;
    const chapter = element?.querySelectorAll<HTMLElement>("[data-chapter]")[index];
    if (!element || !chapter) {
      return;
    }
    setCurrent(index);
    const top = Math.min(chapter.offsetTop, element.scrollHeight - element.clientHeight);
    if (Math.abs(element.scrollTop - top) > 1) {
      isGoing.current = true;
      const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
      element.scrollTo({ top, behavior: calm ? "auto" : "smooth" });
    }
  }
  return { box, current, goTo };
}

type KeepSettings = (settings: Bootstrap["settings"]) => void;

/** 設定を1つ保存する。約束：保存できた時だけ画面の値を変える。だめなら理由を持つ */
function useSaveSetting(onChange: KeepSettings) {
  const [error, setError] = useState<string | null>(null);
  const save = (patch: SettingsPatch) => {
    setError(null);
    minutes
      .updateSettings(patch)
      .then(onChange, (reason) => setError(toAppError(reason).message));
  };
  return { error, save };
}

/** 設定の画面に見せる、辞書の言葉の数 */
const SHOWN_WORDS = 6;

/** 辞書の言葉を、書き終えた後の置き換えだけでなく、聞き取りにも使うか */
function DictionarySettings({
  isOn,
  onChange,
  onDictionary,
}: {
  readonly isOn: boolean;
  readonly onChange: KeepSettings;
  readonly onDictionary: () => void;
}) {
  const { error, save } = useSaveSetting(onChange);
  const [words, setWords] = useState<readonly DictionaryEntryView[]>([]);
  useEffect(() => void minutes.dictionary().then(setWords, () => undefined), []);
  const rest = words.length - SHOWN_WORDS;
  return (
    <>
      <SettingRow
        title="よく出る言葉"
        about="授業の用語や人の名前を辞書に入れると、変換の間違いが減ります。"
      >
        <div className="words-shown">
          {words.slice(0, SHOWN_WORDS).map((word) => (
            <span key={word.id}>{word.surface}</span>
          ))}
          {rest > 0 && <small>ほか{rest}語</small>}
          <button type="button" onClick={onDictionary}>
            <BookOpen size={15} strokeWidth={1.9} aria-hidden />
            辞書を開く
          </button>
        </div>
      </SettingRow>
      <SettingRow
        title="辞書の言葉で聞き取る"
        about="登録した言葉が、崩れずに最初から正しく出やすくなります。似た別の言葉まで登録した言葉になることがあるので、変わった行には印を付け、もとの聞き取りに戻せるようにしています。録音中なら、次の行から効きます。"
        below={error && <InlineError message={error} />}
      >
        <Switch
          label="辞書の言葉を、聞き取りの手がかりにも使う"
          isOn={isOn}
          onTurn={(dictionaryInRecognition) => save({ dictionaryInRecognition })}
        />
      </SettingRow>
    </>
  );
}

function ThreadsSetting({
  chosen,
  onChange,
}: {
  readonly chosen: Bootstrap["settings"]["recordingThreads"];
  readonly onChange: KeepSettings;
}) {
  const { error, save } = useSaveSetting(onChange);
  const available = navigator.hardwareConcurrency || 4;
  const choices = new Set<number>(THREAD_CHOICES.filter((count) => count <= available));
  if (chosen !== "auto") {
    choices.add(chosen);
  }
  return (
    <SettingRow
      title="録音中に使うCPUの量"
      about="少なくすると、ほかの作業が軽くなる代わりに、文字が出るのが遅れます。次の録音から変わります。"
      below={error && <InlineError message={error} />}
    >
      <select
        className="select"
        aria-label="録音中に使うCPUの量"
        value={chosen}
        onChange={({ target: { value } }) =>
          save({ recordingThreads: value === "auto" ? "auto" : Number(value) })
        }
      >
        <option value="auto">自動（おすすめ）</option>
        {[...choices]
          .sort((a, b) => a - b)
          .map((count) => (
            <option key={count} value={count}>
              {count}スレッド
            </option>
          ))}
      </select>
    </SettingRow>
  );
}

function AboutSettings() {
  const [version, setVersion] = useState("");
  const [isOpen, setIsOpen] = useState(false);
  useEffect(() => void appVersion().then(setVersion, () => undefined), []);
  return (
    <>
      <SettingRow title="バージョン" about={APP_NAME}>
        <b>{version}</b>
      </SettingRow>
      <SettingRow
        title="使っている部品の表記"
        about="文字起こしなどに使っている、公開された部品とモデルのライセンスです。"
        below={
          isOpen && (
            <Suspense fallback={<p>読み込んでいます…</p>}>
              <Licenses />
            </Suspense>
          )
        }
      >
        <button
          type="button"
          className="btn"
          aria-expanded={isOpen}
          onClick={() => setIsOpen(!isOpen)}
        >
          {isOpen ? "閉じる" : "開く"}
        </button>
      </SettingRow>
    </>
  );
}
