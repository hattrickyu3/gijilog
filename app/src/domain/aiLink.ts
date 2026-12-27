/** AI とつなぐ（設計書 MCP の 4〜6章）の、文の組み立て。値を返すだけ */

import type { AiPeerKind } from "../generated/AiPeerKind";
import type { AiReadView } from "../generated/AiReadView";
import { formatWhen } from "./notes";

/** オンにする前に、必ず見せる文 */
export const BEFORE_TURNING_ON = [
  "つないだ AI が、録り終えた議事録の題名と本文を読み、要約と、まだ名前の無い議事録の題名と話者の名前を書き込めるようになります。",
  "読まれた文字は、その AI の会社へ渡り、その会社の決まりで扱われます。先生や参加者の了解が要る内容かを、先に考えてください。",
  "音声と自分のメモは渡しません。",
] as const;

/** つなげる相手。約束：特定の製品の名前を並べない */
export const PEERS: readonly {
  readonly kind: AiPeerKind;
  readonly name: string;
  readonly how: string;
  /** つないだ後に、利用者がすること */
  readonly next: string;
}[] = [
  {
    kind: "desktop",
    name: "デスクトップの AI アプリ",
    how: "パソコンに入れて使う AI アプリ用です。押すと、入れるファイルのあるフォルダが開きます。",
    next: "開いたフォルダの「ぎじログ.mcpb」を AI アプリの窓へドラッグし、「インストール」を押してください。ドラッグできない時は、AI アプリの「設定」→「拡張機能」→「詳細設定」→「拡張機能をインストール」から、同じファイルを選びます。",
  },
  {
    kind: "command",
    name: "コマンドで使う AI",
    how: "PowerShell などの黒い画面で使う AI 用です。押すと、登録の1行をコピーします。",
    next: "下の1行を PowerShell に貼り付けて、Enter を押してください。前に登録してあれば、貼らなくても使えます。",
  },
  {
    kind: "other",
    name: "ほかの AI",
    how: "MCP（AI に道具を足すための共通の決まり）に対応した AI 用です。押すと、つなぐ部品の場所をコピーします。",
    next: "下の場所を、AI の設定で MCP の起動コマンドとして貼り付けてください。",
  },
];

/** AI に貼る、要約の頼み方。約束：探さなくて済むよう id を入れる */
export function summaryRequest(title: string, id: string): string {
  return `ぎじログの議事録「${title}」（id：${id}）を最後まで読んで、全体と区切りごとの要約を作り、ぎじログに保存してください。`;
}

/** 読まれた記録1件の文。約束：消した議事録は、題名の代わりに「消した議事録」と出す */
export function readLine({ at, peer, tool, count, title, chars }: AiReadView): string {
  const what = tool === "read_summaries" ? "要約" : tool === "find_minutes" ? "題名" : "本文";
  const whose = count === 1 ? (title === null ? "消した議事録" : `「${title}」`) : `${count}件`;
  const read =
    count === 0
      ? tool === "find_minutes"
        ? "探しましたが、当てはまる議事録はありませんでした"
        : "読める議事録はありませんでした"
      : `${whose}の${what}を読みました`;
  return `${formatWhen(at)}　${peer}：${read}（${chars.toLocaleString("ja-JP")}字）`;
}
