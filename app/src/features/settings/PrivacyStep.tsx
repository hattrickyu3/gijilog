import source from "../../../../PRIVACY.md?raw";
import { readPrivacy } from "../../domain/outgoing";

const { title, paragraphs } = readPrivacy(source);

/** プライバシーの説明。公開の置き場にある物と同じ文を、そのまま出す */
export function PrivacyStep() {
  return (
    <div className="setting">
      <h3>{title}</h3>
      {paragraphs.map((text) => (
        <p key={text} className="help">
          {text}
        </p>
      ))}
    </div>
  );
}
