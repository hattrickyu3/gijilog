/** 動いている機械の種類。画面の言葉と配置を、ここだけで分ける */

/** Android のスマホで動いているか。Windows 版では、いつも偽 */
export const isPhone: boolean =
  typeof navigator !== "undefined" && /\bAndroid\b/.test(navigator.userAgent);

/** 計算と保存をしている機械の呼び名 */
export const THIS_DEVICE = isPhone ? "このスマホ" : "この PC";
