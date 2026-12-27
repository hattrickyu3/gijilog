import type { ReactNode } from "react";

/** 設定1つ。左に名前と説明、右に変えるもの。長いものや失敗の知らせは、下に幅いっぱいで出す */
export function SettingRow({
  title,
  about,
  tag,
  children,
  below,
}: {
  readonly title: string;
  readonly about?: ReactNode;
  /** 名前の横に出す、今の様子 */
  readonly tag?: ReactNode;
  readonly children?: ReactNode;
  readonly below?: ReactNode;
}) {
  return (
    <div className="setting">
      <div className="setting-main">
        <div>
          <h3>
            {title}
            {tag}
          </h3>
          {about && <p>{about}</p>}
        </div>
        {children && <div className="setting-control">{children}</div>}
      </div>
      {below && <div className="setting-below">{below}</div>}
    </div>
  );
}
