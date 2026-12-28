/**
 * 配布用の APK（arm64 の Android 用）を作る（npm run build:apk）。
 *
 * 前もって要る物：JDK、Android SDK（ANDROID_HOME）、NDK（NDK_HOME）、Rust の aarch64-linux-android
 * 署名に使う物：GIJILOG_SIGNING に、gijilog.p12（鍵）と password.txt（鍵の合言葉）の入ったフォルダ
 *
 * 約束：
 *   - 鍵のフォルダが決まっていなければ、署名の無い APK を作って、そう伝える
 *   - 鍵のフォルダがこの置き場の中なら、何も作らずに止まる。合言葉は、画面にも引数にも出さない
 *   - 組み立てた PC の場所を、APK の中のどのファイルにも残さない。残っていたら、内訳を出して失敗で終わる
 *   - でき上がりは app/src-tauri/target/apk/gijilog.apk
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { findPersonalPlaces, remapFlags } from "./buildPlaces.mjs";
import { zipEntries } from "./zipEntries.mjs";

const app = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const root = resolve(app, "..");
const home = homedir();

function stop(message) {
  console.error(message);
  process.exit(1);
}

function run(command, args, env) {
  const { status } = spawnSync(command, args, { cwd: app, stdio: "inherit", env: { ...process.env, ...env } });
  if (status !== 0) {
    process.exit(status ?? 1);
  }
}

const sdk = process.env.ANDROID_HOME ?? stop("ANDROID_HOME に、Android SDK の場所を入れてください");
const tools = join(sdk, "build-tools", readdirSync(join(sdk, "build-tools")).sort().at(-1));
const signing = process.env.GIJILOG_SIGNING && resolve(process.env.GIJILOG_SIGNING);
if (signing) {
  if (!relative(root, signing).startsWith("..") && !/^[a-z]:/i.test(relative(root, signing))) {
    stop("署名の鍵は、この置き場の外に置いてください");
  }
  for (const name of ["gijilog.p12", "password.txt"]) {
    existsSync(join(signing, name)) || stop(`GIJILOG_SIGNING のフォルダに ${name} がありません`);
  }
}

// CARGO_ENCODED_RUSTFLAGS を渡すと、Tauri が足すつなぎ先の指定が効かなくなるので、同じ物をここで足す
const links = ["-landroid", "-llog", "-lOpenSLES"].map((name) => `-Clink-arg=${name}`).join("\x1f");
const flags = remapFlags({
  home,
  cargoHome: process.env.CARGO_HOME ?? join(home, ".cargo"),
  project: root,
  before: [process.env.CARGO_ENCODED_RUSTFLAGS, links].filter(Boolean).join("\x1f"),
});
const toolchain = readFileSync(join(app, "src-tauri", "rust-toolchain.toml"), "utf8").match(/channel = "(.+)"/)[1];
const tauri = join(app, "node_modules", "@tauri-apps", "cli", "tauri.js");
run(process.execPath, [tauri, "android", "build", "--target", "aarch64", "--apk", "--ci"], {
  CARGO_ENCODED_RUSTFLAGS: flags,
  // Gradle の中から呼ばれる時も、同じ Rust を使わせる。違うと、全部を2回組み立てる
  RUSTUP_TOOLCHAIN: toolchain,
});

const outputs = join(app, "src-tauri", "gen", "android", "app", "build", "outputs", "apk", "universal", "release");
const built = join(outputs, "app-universal-release-unsigned.apk");
const folder = join(app, "src-tauri", "target", "apk");
const apk = join(folder, "gijilog.apk");
mkdirSync(folder, { recursive: true });
rmSync(apk, { force: true });
// 16KB 区切りのスマホでも、部品を広げずにそのまま読めるようにそろえる
run(join(tools, "zipalign.exe"), ["-P", "16", "4", built, apk]);
if (signing) {
  const signer = ["-jar", join(tools, "lib", "apksigner.jar")];
  run("java", [
    ...signer, "sign", "--ks", join(signing, "gijilog.p12"), "--ks-type", "PKCS12",
    "--ks-pass", `file:${join(signing, "password.txt")}`, "--v4-signing-enabled", "false", apk,
  ]);
  run("java", [...signer, "verify", "--verbose", "--print-certs", apk]);
} else {
  console.log("GIJILOG_SIGNING が無いので、署名はしていません。このままではスマホに入れられません");
}

let left = 0;
const entries = zipEntries(readFileSync(apk));
for (const { name, data } of entries) {
  const { places, names } = findPersonalPlaces(data, home);
  [...places, ...names].slice(0, 20).forEach((text) => console.log(`  ${name}：${text}`));
  left += places.length;
}
console.log(`gijilog.apk の中の ${entries.length}個のファイル：この PC の場所 ${left}か所`);
if (left > 0) {
  stop("APK に、この PC の場所が残っています。このままでは配らないでください。");
}
