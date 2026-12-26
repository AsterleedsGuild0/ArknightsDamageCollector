fn main() {
    if !tauri_build::is_dev() {
        // A new asset is not yet listed in rustc's include_bytes! dependencies.
        println!("cargo:rerun-if-changed=../dist");
    } else if std::env::var("PROFILE").is_ok_and(|profile| profile == "release") {
        // Without `custom-protocol` the window loads the Vite dev server's address, so a
        // distributed program would show whatever answers on that local port.
        panic!(
            "a release build must embed the frontend: use `bun run tauri build`, or pass \
             `--features tauri/custom-protocol` after building gui/dist"
        );
    }
    tauri_build::build();
}
