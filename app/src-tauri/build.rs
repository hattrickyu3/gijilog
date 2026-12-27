fn main() {
    // tauri-build はアイコンの変更を見張らない。これが無いと、差し替えても前のアイコンのまま exe ができる
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build();
}
