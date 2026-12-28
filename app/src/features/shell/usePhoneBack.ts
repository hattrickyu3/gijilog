import { useEffect, useRef } from "react";

import { isPhone } from "../../infra/platform";

/**
 * スマホの「戻る」で、最初の画面へ戻れるようにする。
 *
 * 約束：
 *   - 最初の画面でない間だけ、戻り先を1つ積む。最初の画面で「戻る」と、アプリが裏へ回る（MainActivity.kt）
 *   - 画面の中のボタンで最初の画面へ戻った時は、積んだ物を片づける
 *   - Windows 版では何もしない
 */
export function usePhoneBack(isHome: boolean, goHome: () => void): void {
  const home = useRef(goHome);
  home.current = goHome;
  const isStacked = useRef(false);
  /** 自分で片づけた分の知らせ。「戻る」とみなさない */
  const own = useRef(0);

  useEffect(() => {
    if (!isPhone) {
      return;
    }
    const back = () => {
      if (own.current > 0) {
        own.current -= 1;
        return;
      }
      if (isStacked.current) {
        isStacked.current = false;
        home.current();
      }
    };
    window.addEventListener("popstate", back);
    return () => window.removeEventListener("popstate", back);
  }, []);

  useEffect(() => {
    if (!isPhone) {
      return;
    }
    if (!isHome && !isStacked.current) {
      isStacked.current = true;
      history.pushState(null, "");
    } else if (isHome && isStacked.current) {
      isStacked.current = false;
      own.current += 1;
      history.back();
    }
  }, [isHome]);
}
