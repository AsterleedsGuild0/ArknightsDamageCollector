fn main() {
    if !tauri_build::is_dev() {
        // A new asset is not yet listed in rustc's include_bytes! dependencies.
        println!("cargo:rerun-if-changed=../dist");
    }
    tauri_build::build();
}
