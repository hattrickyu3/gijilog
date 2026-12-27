import { useEffect, useState } from "react";
import {
  Activity,
  AlertCircle,
  CheckCircle2,
  Clock,
  Cpu,
  FileAudio,
  Gauge,
  Play,
  RefreshCw,
} from "lucide-react";
import {
  AudioFilePath,
  DEFAULT_MODEL_PATH,
  DEFAULT_THREADS,
  DEFAULT_WAV_PATH,
  EngineStatus,
  ModelFilePath,
  ThreadCount,
  TranscriptionRecord,
  formatRtfx,
} from "../../domain/transcription";
import {
  fetchEngineStatus,
  invokeTranscribeWav,
  isTauriRuntime,
} from "../../infra/tauriBridge";
import "./engineCheck.css";

type ActiveTab = "transcribe" | "history";

/** 開発ビルドだけの動作確認。録音の画面とは別に、エンジン単体を試す */
export function EngineCheck() {
  const [activeTab, setActiveTab] = useState<ActiveTab>("transcribe");
  const [modelPathInput, setModelPathInput] = useState(DEFAULT_MODEL_PATH);
  const [wavPathInput, setWavPathInput] = useState(DEFAULT_WAV_PATH);
  const [threadsInput, setThreadsInput] = useState(String(DEFAULT_THREADS));

  const [engineStatus, setEngineStatus] = useState<EngineStatus | null>(null);
  const [statusLoading, setStatusLoading] = useState(false);
  const [statusError, setStatusError] = useState<string | null>(null);

  const [running, setRunning] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [records, setRecords] = useState<TranscriptionRecord[]>([]);

  const inTauri = isTauriRuntime();
  const latestRecord = records[0] ?? null;

  async function handleCheckEngine() {
    setStatusError(null);
    setStatusLoading(true);
    try {
      const modelPath = new ModelFilePath(modelPathInput);
      const status = await fetchEngineStatus(modelPath);
      setEngineStatus(status);
    } catch (err) {
      setEngineStatus(null);
      setStatusError(err instanceof Error ? err.message : String(err));
    } finally {
      setStatusLoading(false);
    }
  }

  async function handleTranscribe() {
    setRunError(null);
    setRunning(true);
    try {
      const wavPath = new AudioFilePath(wavPathInput);
      const modelPath = new ModelFilePath(modelPathInput);
      const threads = new ThreadCount(Number(threadsInput));

      const res = await invokeTranscribeWav(wavPath, modelPath, threads);
      const record: TranscriptionRecord = {
        id: `${Date.now()}`,
        wavPath: wavPath.value,
        text: res.text,
        audioSeconds: res.audioSeconds,
        elapsedMs: res.elapsedMs,
        rtfX: res.rtfX,
        createdAt: new Date().toLocaleTimeString("ja-JP", {
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        }),
      };
      setRecords((prev) => [record, ...prev]);
    } catch (err) {
      setRunError(err instanceof Error ? err.message : String(err));
    } finally {
      setRunning(false);
    }
  }

  useEffect(() => {
    if (inTauri) {
      void handleCheckEngine();
    }
  }, [inTauri]);

  return (
    <div className="page engine-check">
        <header className="page-header">
          <div>
            <h1 className="page-title">動作確認（開発用）</h1>
            <p className="page-subtitle">
              端末内文字起こしエンジン（haas-core / 三値版 v1.5）疎通検証
            </p>
          </div>
          <div className="header-actions">
            <button
              type="button"
              className="btn"
              onClick={() => void handleCheckEngine()}
              disabled={statusLoading}
            >
              <RefreshCw size={18} strokeWidth={1.8} />
              <span>{statusLoading ? "確認中…" : "接続を確認"}</span>
            </button>
            <button
              type="button"
              className="btn btn-main"
              onClick={() => void handleTranscribe()}
              disabled={running}
            >
              <Play size={18} strokeWidth={1.8} />
              <span>{running ? "文字起こし中…" : "文字起こしを実行"}</span>
            </button>
          </div>
        </header>

        <section className="status-strip" aria-label="エンジンの状態">
          <div className="metric-cell">
            <div className="metric-label">
              <Cpu size={16} strokeWidth={1.8} />
              <span>実行モード</span>
            </div>
            <div className="metric-value">
              {inTauri ? (
                <span className="tag-ok">
                  <CheckCircle2 size={16} strokeWidth={2} />
                  Tauri 接続
                </span>
              ) : (
                <span className="tag-warn">
                  <AlertCircle size={16} strokeWidth={2} />
                  ブラウザ表示
                </span>
              )}
            </div>
            <div className="metric-note">
              {engineStatus
                ? `${engineStatus.engineName} / 推奨 ${engineStatus.recommendedThreads} スレッド`
                : "Rust 側と未接続"}
            </div>
          </div>

          <div className="metric-cell">
            <div className="metric-label">
              <Gauge size={16} strokeWidth={1.8} />
              <span>最新の実時間倍率</span>
            </div>
            <div className="metric-big metric-accent">
              {latestRecord
                ? formatRtfx(latestRecord.audioSeconds, latestRecord.elapsedMs)
                : "—"}
            </div>
            <div className="metric-note">1.0x 以上で実時間より高速</div>
          </div>

          <div className="metric-cell">
            <div className="metric-label">
              <Clock size={16} strokeWidth={1.8} />
              <span>最新の処理時間</span>
            </div>
            <div className="metric-big">
              {latestRecord ? (
                <>
                  {Math.round(latestRecord.elapsedMs)}
                  <span className="metric-unit">ms</span>
                </>
              ) : (
                "—"
              )}
            </div>
            <div className="metric-note">
              {latestRecord
                ? `音声長 ${latestRecord.audioSeconds.toFixed(2)} 秒`
                : "未計測"}
            </div>
          </div>
        </section>

        {statusError && (
          <div className="notice-error" role="alert">
            <AlertCircle size={18} strokeWidth={2} />
            <span>{statusError}</span>
          </div>
        )}

        {runError && (
          <div className="notice-error" role="alert">
            <AlertCircle size={18} strokeWidth={2} />
            <span>{runError}</span>
          </div>
        )}

        <div className="engine-tabs">
          <button
            type="button"
            className="btn"
            aria-pressed={activeTab === "transcribe"}
            onClick={() => setActiveTab("transcribe")}
          >
            <FileAudio size={18} strokeWidth={1.8} />
            <span>音声検証</span>
          </button>
          <button
            type="button"
            className="btn"
            aria-pressed={activeTab === "history"}
            onClick={() => setActiveTab("history")}
          >
            <Activity size={18} strokeWidth={1.8} />
            <span>実行履歴（{records.length}）</span>
          </button>
        </div>

        {activeTab === "transcribe" ? (
          <div className="content-grid">
            <section className="section-block">
              <h2 className="section-title">実行条件</h2>
              <div className="form-grid">
                <label className="field">
                  <span className="field-label">モデルファイル（.safetensors）</span>
                  <input
                    type="text"
                    value={modelPathInput}
                    onChange={(e) => setModelPathInput(e.target.value)}
                  />
                </label>

                <label className="field">
                  <span className="field-label">音声ファイル（16kHz WAV）</span>
                  <input
                    type="text"
                    value={wavPathInput}
                    onChange={(e) => setWavPathInput(e.target.value)}
                  />
                </label>

                <label className="field field-short">
                  <span className="field-label">スレッド数（1〜64）</span>
                  <input
                    type="number"
                    min={1}
                    max={64}
                    value={threadsInput}
                    onChange={(e) => setThreadsInput(e.target.value)}
                  />
                </label>
              </div>
            </section>

            <section className="section-block">
              <h2 className="section-title">最新の文字起こし結果</h2>
              {latestRecord ? (
                <div className="result-surface">
                  <div className="result-meta">
                    <span>{latestRecord.wavPath}</span>
                    <span>{latestRecord.createdAt}</span>
                  </div>
                  <p className="result-text">{latestRecord.text}</p>
                </div>
              ) : (
                <div className="empty-state">
                  <FileAudio size={20} strokeWidth={1.8} />
                  <p>
                    まだ文字起こし結果がありません。右上の「文字起こしを実行」を押して試してください。
                  </p>
                </div>
              )}
            </section>
          </div>
        ) : (
          <section className="section-block">
            <h2 className="section-title">実行履歴</h2>
            {records.length === 0 ? (
              <div className="empty-state">
                <Activity size={20} strokeWidth={1.8} />
                <p>実行履歴はまだありません。</p>
              </div>
            ) : (
              <table className="data-table">
                <thead>
                  <tr>
                    <th>時刻</th>
                    <th>音声ファイル</th>
                    <th className="num">音声長</th>
                    <th className="num">処理時間</th>
                    <th className="num">倍率</th>
                    <th>書き起こし</th>
                  </tr>
                </thead>
                <tbody>
                  {records.map((rec) => (
                    <tr key={rec.id}>
                      <td className="num">{rec.createdAt}</td>
                      <td>{rec.wavPath}</td>
                      <td className="num">{rec.audioSeconds.toFixed(2)}s</td>
                      <td className="num">{Math.round(rec.elapsedMs)}ms</td>
                      <td className="num">
                        {formatRtfx(rec.audioSeconds, rec.elapsedMs)}
                      </td>
                      <td>{rec.text}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        )}
    </div>
  );
}
