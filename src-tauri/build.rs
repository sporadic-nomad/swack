fn main() {
    // `sqlx::migrate!` embeds the files present in this directory at compile
    // time. Track the directory explicitly so adding a migration rebuilds the
    // binary instead of leaving it with a stale embedded migration set.
    println!("cargo:rerun-if-changed=migrations");
    tauri_build::build()
}
