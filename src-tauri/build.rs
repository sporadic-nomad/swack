fn main() {
    // `sqlx::migrate!` embeds the V2 files present in this directory at compile
    // time. Track it explicitly so adding a migration rebuilds the binary
    // instead of leaving it with a stale embedded migration set.
    println!("cargo:rerun-if-changed=migrations-v2");
    tauri_build::build()
}
