fn main() {
    println!("cargo:rerun-if-changed=../../assets/poe2-ledger.ico");
    println!("cargo:rerun-if-changed=ui/index.html");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        let ico = std::path::Path::new("../../assets/poe2-ledger.ico");
        if ico.exists() {
            res.set_icon(ico.to_str().unwrap());
        }
        res.set("ProductName", "poe2-ledger — PoE2 Stash Ledger & Passive HUD");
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
