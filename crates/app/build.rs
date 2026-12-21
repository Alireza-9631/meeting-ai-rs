fn main() {
    // the release script sets the version of the build (scripts/build-release.ps1)
    println!("cargo:rerun-if-env-changed=MEETINGAI_VERSION");
    tauri_build::build()
}
