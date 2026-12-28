"""make_notices.py の約束を確かめる。  python scripts/test_make_notices.py"""

import unittest

from make_notices import FULL_TEXT_CHARS, PHONE_CLASSPATH, Component, MissingLicense, java_components, render

LONG = "。" * FULL_TEXT_CHARS


def part(name: str, *texts: str, version: str = "1.0.0") -> Component:
    long_texts = tuple(text + LONG for text in texts)
    return Component(name, version, "MIT", f"https://example.com/{name}", long_texts)


class RenderTest(unittest.TestCase):
    def test_every_component_and_every_text_appears(self):
        out = render("見出し", [part("b", "文B"), part("a", "文A1", "文A2")])
        for expected in ("見出し", "a 1.0.0", "b 1.0.0", "文A1", "文A2", "文B", "https://example.com/a"):
            self.assertIn(expected, out)

    def test_same_text_is_written_once_even_if_wrapped_differently(self):
        out = render("", [part("a", "同じ 文\n続き"), part("b", "同じ  文 続き")])
        self.assertEqual(out.count("続き"), 1)
        self.assertEqual(out.count("全文 [1]"), 2)

    def test_texts_with_different_copyright_are_both_kept(self):
        out = render("", [part("a", "Copyright A\nMIT"), part("b", "Copyright B\nMIT")])
        self.assertIn("Copyright A", out)
        self.assertIn("Copyright B", out)

    def test_order_of_input_does_not_change_the_result(self):
        parts = [part("a", "x"), part("b", "y"), part("a", "z", version="2.0.0")]
        self.assertEqual(render("", parts), render("", parts[::-1]))

    def test_component_without_a_full_text_is_refused(self):
        one_short = LONG[1:]
        for texts in ((), ("",), ("LICENSE-MIT を見よ",), (one_short, one_short), (one_short + "\n",)):
            with self.assertRaises(MissingLicense):
                Component("a", "1.0.0", "MIT", "", texts)
        Component("a", "1.0.0", "MIT", "", ("案内", LONG))

    def test_empty_list_is_refused(self):
        with self.assertRaises(ValueError):
            render("", [])


class JavaTest(unittest.TestCase):
    def test_only_what_goes_into_the_apk_is_listed(self):
        used, other = f"a,{PHONE_CLASSPATH}", "testOnly"
        lock = f"# 案内\nandroidx.core:core:1.13.1={used}\nandroidx.test:runner:1.0={other}\nempty={used}\n"
        self.assertEqual([(c.name, c.version) for c in java_components(lock)], [("androidx.core:core", "1.13.1")])

    def test_unknown_source_is_refused(self):
        with self.assertRaises(MissingLicense):
            java_components(f"com.example:thing:1.0={PHONE_CLASSPATH}\n")


if __name__ == "__main__":
    unittest.main()
