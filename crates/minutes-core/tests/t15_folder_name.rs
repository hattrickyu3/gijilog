//! T-15：フォルダ名。使えない文字、予約名、空、60文字と61文字、同名あり。

mod common;

use common::{file_names, TempFolder};
use minutes_core::domain::time::LocalMinute;
use minutes_core::store::export::{create_session_folder, folder_base_name, folder_title};

#[test]
fn t15_unusable_characters_become_underscores() {
    assert_eq!(
        folder_title(r#"a\b/c:d*e?f"g<h>i|j"#),
        "a_b_c_d_e_f_g_h_i_j"
    );
    assert_eq!(folder_title("一\t二\n三"), "一_二_三");
    assert_eq!(folder_title("経営学入門 第12回"), "経営学入門 第12回");
}

#[test]
fn t15_trailing_dots_and_spaces_are_removed() {
    assert_eq!(folder_title("  議事録. . "), "議事録");
    assert_eq!(folder_title("第1回.終わり"), "第1回.終わり");
}

#[test]
fn t15_empty_titles_get_a_name() {
    for empty in ["", "   ", "...", " . "] {
        assert_eq!(folder_title(empty), "無題の録音", "{empty:?}");
    }
}

#[test]
fn t15_reserved_names_are_prefixed() {
    for name in ["CON", "con", "NUL.txt", "COM1", "lpt9"] {
        assert_eq!(folder_title(name), format!("_{name}"));
    }
    assert_eq!(folder_title("CONTROL"), "CONTROL");
}

#[test]
fn t15_sixty_characters_fit_and_the_sixty_first_is_dropped() {
    let sixty = "あ".repeat(60);
    assert_eq!(folder_title(&sixty), sixty);
    assert_eq!(folder_title(&format!("{sixty}い")), sixty);
    // 切った所が空白や点になったら、それも除く
    assert_eq!(
        folder_title(&format!("{}. い", "あ".repeat(59))),
        "あ".repeat(59)
    );
}

/// 決めた名前が、本物のファイルシステムでそのまま作れること。同名には番号が付くこと
#[test]
fn t15_folders_are_really_created_and_numbered() {
    let temp = TempFolder::new("t15");
    let at = LocalMinute::from_rfc3339("2026-12-24T10:30:00+09:00").unwrap();
    let base = folder_base_name(at, "経営学入門 第12回");
    assert_eq!(base, "2026-12-24_1030_経営学入門 第12回");
    for _ in 0..3 {
        create_session_folder(temp.path(), &base, &mut |_| {}).unwrap();
    }
    let long = folder_base_name(at, &"長".repeat(100));
    create_session_folder(temp.path(), &long, &mut |_| {}).unwrap();
    for title in ["CON", "a:b?.", ""] {
        let folder =
            create_session_folder(temp.path(), &folder_base_name(at, title), &mut |_| {}).unwrap();
        assert!(folder.is_dir());
    }
    let names = file_names(temp.path());
    for expected in [
        base.clone(),
        format!("{base}_2"),
        format!("{base}_3"),
        long,
        "2026-12-24_1030__CON".into(),
        "2026-12-24_1030_a_b_".into(),
        "2026-12-24_1030_無題の録音".into(),
    ] {
        assert!(names.contains(&expected), "{expected} が {names:?} に無い");
    }
}

#[test]
fn a_missing_save_root_is_an_error_not_a_new_folder() {
    let temp = TempFolder::new("t15-missing");
    let gone = temp.path().join("抜かれたUSB");
    assert!(create_session_folder(&gone, "x", &mut |_| {}).is_err());
    assert!(!gone.exists());
}

/// 場所は、作る前に渡される（先に記録できる）。最後に渡された場所と、作れた場所は同じ
#[test]
fn the_place_is_told_before_the_folder_exists() {
    let temp = TempFolder::new("t15-told");
    std::fs::create_dir(temp.path().join("授業")).unwrap();
    let mut told = Vec::new();
    let made = create_session_folder(temp.path(), "授業", &mut |folder| {
        assert!(!folder.exists());
        told.push(folder.to_owned());
    })
    .unwrap();
    assert_eq!(told, std::slice::from_ref(&made));
    assert!(made.ends_with("授業_2") && made.is_dir());
}
