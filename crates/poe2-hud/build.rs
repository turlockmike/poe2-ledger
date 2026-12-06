fn main() {
    println!("cargo:rerun-if-changed=../../assets/poe2pricer.ico");
    println!("cargo:rerun-if-changed=ui/index.html");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        let ico = std::path::Path::new("../../assets/poe2pricer.ico");
        if ico.exists() {
            res.set_icon(ico.to_str().unwrap());
        }
        res.set("ProductName", "poe2-hud — PoE2 Stash Tracker & Passive HUD");
        res.set(
            "FileDescription",
            "Passive Path of Exile 2 HUD overlay and Stash Tracker companion",
        );
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile failed: {e}");
        }
    }
}
