import license from "../../../../LICENSE?raw";
import notice from "../../../../NOTICE?raw";
import apache from "../../../../third-party-notices/Apache-2.0.txt?raw";
import appAndroid from "../../../../third-party-notices/app-android.txt?raw";
import appRust from "../../../../third-party-notices/app-rust.txt?raw";
import appWeb from "../../../../third-party-notices/app-web.txt?raw";
import model from "../../../../third-party-notices/model.txt?raw";
import rust from "../../../../third-party-notices/rust.txt?raw";
import terms from "../../../../third-party-notices/Terms.txt?raw";

const TEXTS = [
  { name: "このアプリ（MIT License）", text: license },
  { name: "使っているもの（NOTICE）", text: notice },
  { name: "Apache License 2.0", text: apache },
  { name: "聞き取りモデル", text: model },
  { name: "聞き取りエンジンの利用条件", text: terms },
  { name: "聞き取りエンジンの元の版に付いていた、部品の表記", text: rust },
  { name: "画面の部品", text: appWeb },
  { name: "Rust の部品", text: appRust },
  { name: "Android 版だけの部品", text: appAndroid },
] as const;

/** 同梱しているライセンス文書を、そのまま出す */
export function Licenses() {
  return (
    <>
      {TEXTS.map(({ name, text }) => (
        <section key={name}>
          <h3>{name}</h3>
          <pre tabIndex={0}>{text}</pre>
        </section>
      ))}
    </>
  );
}
