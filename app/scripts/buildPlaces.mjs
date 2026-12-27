/**
 * 組み立てた PC の場所（C:\Users\名前\… など）を、exe に残さないための計算。値を返すだけで、外には触らない。
 */

/** 引数の区切り。CARGO_ENCODED_RUSTFLAGS の決まり。空白の入った場所でも壊れない */
const SEPARATOR = "\x1f";

/**
 * 場所を短い名前に置きかえる指定を、前からある指定の後ろに足す。
 *
 * 約束：
 *   - 後に書いた置きかえが優先されるので、広い場所（home）を先に、狭い場所を後に置く
 *   - 前からある指定（before）は消さない
 */
export function remapFlags({ home, cargoHome, project, before = "" }) {
  const flags = [
    [home, "home"],
    [cargoHome, "cargo"],
    [project, "gijilog"],
  ].map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
  return [...before.split(SEPARATOR).filter(Boolean), ...flags].join(SEPARATOR);
}

/** 見つけた所の前後を、読める文字だけで切り出す */
function around(text, at, length) {
  const before = text.slice(Math.max(0, at - 24), at).match(/[ -~]*$/)[0];
  const after = text.slice(at, at + length + 60).match(/^[ -~]*/)[0];
  return before + after;
}

/**
 * 組み立てた物の中から、この PC の場所と、利用者名と同じつづりを探す。
 *
 * 約束：
 *   - 大文字と小文字、\ と /、重ねた \\ の違いは区別しない。2バイトで1文字の形（UTF-16）も探す
 *   - places は home で始まる場所。names は、それ以外で利用者名と同じつづりのもの（偶然の一致もある）
 */
export function findPersonalPlaces(bytes, home) {
  const escape = (part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const parts = home.split(/[\\/]+/).filter(Boolean);
  const place = new RegExp(parts.map(escape).join("[\\\\/]+"), "gi");
  const name = new RegExp(escape(parts.at(-1)), "gi");
  // utf16le は、1バイト目が奇数番目から始まる分も見る
  const texts = [
    bytes.toString("latin1"),
    bytes.toString("utf16le"),
    bytes.subarray(1).toString("utf16le"),
  ];
  const found = { places: [], names: [] };
  for (const text of texts) {
    const covered = [];
    for (const hit of text.matchAll(place)) {
      covered.push([hit.index, hit.index + hit[0].length]);
      found.places.push(around(text, hit.index, hit[0].length));
    }
    let next = 0;
    for (const hit of text.matchAll(name)) {
      while (next < covered.length && covered[next][1] <= hit.index) next += 1;
      const isInPlace = next < covered.length && covered[next][0] <= hit.index;
      if (!isInPlace) {
        found.names.push(around(text, hit.index, hit[0].length));
      }
    }
  }
  return found;
}
