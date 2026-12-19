fn main() {
    println!("cargo:rerun-if-changed=../../assets/poe2-ledger.ico");
    println!("cargo:rerun-if-changed=ui/index.html");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/packed-refs");
    if let Ok(head) = std::fs::read_to_string("../../.git/HEAD")
        && let Some(rel_ref) = head.trim().strip_prefix("ref:")
    {
        let rel = rel_ref.trim();
        if !rel.is_empty() {
            println!("cargo:rerun-if-changed=../../.git/{rel}");
        }
    }

    let git_sha = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "dev".to_string());
    let pkg_ver = env!("CARGO_PKG_VERSION");
    println!("cargo:rustc-env=POE2_BUILD_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=POE2_BUILD_VERSION=v{pkg_ver} ({git_sha})");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        let ico = std::path::Path::new("../../assets/poe2-ledger.ico");
        if ico.exists() {
            res.set_icon(ico.to_str().unwrap());
        }
        res.set("ProductName", "PoE2 Crafting Bench");
        res.set(
            "FileDescription",
            "PoE2 Crafting Bench — Craft Solver, Simulator, Merchant Repricer & Passive HUD",
        );
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile failed: {e}");
        }
    }
}
