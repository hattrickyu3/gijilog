/**
 * 配布用の exe を作る（npm run build:exe）。
 *
 * 約束：
 *   - 組み立てた PC の場所を、アプリの exe にも中の中継ぎの exe にも残さない。残っていたら、内訳を出して失敗で終わる
 *   - 利用者名や場所は、この場で調べる。ソースには書かない
 */
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { findPersonalPlaces, remapFlags } from "./buildPlaces.mjs";

const app = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const home = homedir();
const root = resolve(app, "..");
const flags = remapFlags({
  home,
  cargoHome: process.env.CARGO_HOME ?? join(home, ".cargo"),
  project: root,
  before: process.env.CARGO_ENCODED_RUSTFLAGS,
});

function run(command, args, cwd, env) {
  const { status } = spawnSync(command, args, {
    cwd,
    stdio: "inherit",
    env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags, ...env },
  });
  if (status !== 0) {
    process.exit(status ?? 1);
  }
}

// AI の側が起動する中継ぎを先に作り、アプリの exe に埋め込む
const relayTarget = join(app, "src-tauri", "target", "relay");
run("cargo", ["build", "--release", "--locked", "-p", "minutes-mcp", "--target-dir", relayTarget], root);
const relay = join(relayTarget, "release", "gijilog-mcp.exe");
const tauri = join(app, "node_modules", "@tauri-apps", "cli", "tauri.js");
run(process.execPath, [tauri, "build", "--no-bundle"], app, { GIJILOG_RELAY_EXE: relay });

const exe = join(app, "src-tauri", "target", "release", "gijilog.exe");
let isClean = true;
for (const file of [relay, exe]) {
  const { places, names } = findPersonalPlaces(readFileSync(file), home);
  console.log(
    `${basename(file)}：この PC の場所 ${places.length}か所、場所ではない同じつづり ${names.length}か所`
  );
  [...places, ...names].slice(0, 20).forEach((text) => console.log(`  ${text}`));
  isClean &&= places.length === 0;
}
if (!isClean) {
  console.error("exe に、この PC の場所が残っています。このままでは配らないでください。");
  process.exit(1);
}
