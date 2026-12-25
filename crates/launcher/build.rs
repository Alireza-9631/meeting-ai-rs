fn main() {
    let icon = "../app/icons/icon.ico";
    println!("cargo:rerun-if-changed={icon}");
    #[cfg(windows)]
    {
        let mut r = tauri_winres::WindowsResource::new();
        r.set_icon(icon).set("ProductName", "Meeting AI").set("FileDescription", "Meeting AI");
        r.compile().expect("the launcher's icon");
    }
}
