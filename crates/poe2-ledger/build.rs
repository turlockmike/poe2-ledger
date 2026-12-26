fn git_out(args: &[&str]) -> Option<String> {
    std::process::Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn main() {
    println!("cargo:rerun-if-changed=../../assets/poe2-ledger.ico");
    println!("cargo:rerun-if-changed=ui/index.html");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/index");
    println!("cargo:rerun-if-changed=../../.git/packed-refs");
    if let Ok(head) = std::fs::read_to_string("../../.git/HEAD")
        && let Some(rel_ref) = head.trim().strip_prefix("ref:")
    {
        let rel = rel_ref.trim();
        if !rel.is_empty() {
            println!("cargo:rerun-if-changed=../../.git/{rel}");
        }
    }

    let git_sha = git_out(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "dev".to_string());
    let commit_count: u16 = git_out(&["rev-list", "--count", "HEAD"])
        .and_then(|s| s.parse::<u32>().ok())
        .map(|n| n.min(u16::MAX as u32) as u16)
        .unwrap_or(0);
    let dirty = git_out(&["status", "--porcelain"]).is_some();
    let sha_tag = if dirty {
        format!("{git_sha}-dirty")
    } else {
        git_sha.clone()
    };

    let pkg_ver = env!("CARGO_PKG_VERSION");
    let mut parts = pkg_ver.split('.').filter_map(|p| {
        p.split('-')
            .next()
            .and_then(|d| d.parse::<u16>().ok())
    });
    let major = parts.next().unwrap_or(3);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);

    let win_ver_str = format!("{major}.{minor}.{patch}.{commit_count}");
    let display_ver = format!("v{win_ver_str} ({sha_tag})");

    println!("cargo:rustc-env=POE2_BUILD_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=POE2_BUILD_COMMIT_COUNT={commit_count}");
    println!("cargo:rustc-env=POE2_BUILD_VERSION={display_ver}");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        let ico = std::path::Path::new("../../assets/poe2-ledger.ico");
        if ico.exists()
            && let Some(ico_str) = ico.to_str()
        {
            res.set_icon(ico_str);
        }
        let packed_ver: u64 = ((major as u64) << 48)
            | ((minor as u64) << 32)
            | ((patch as u64) << 16)
            | (commit_count as u64);
        res.set_version_info(winresource::VersionInfo::FILEVERSION, packed_ver);
        res.set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed_ver);
        res.set("FileVersion", &win_ver_str);
        res.set("ProductVersion", &format!("{win_ver_str} ({sha_tag})"));
        res.set("ProductName", "PoE2 Crafting Bench");
        res.set(
            "FileDescription",
            "PoE2 Crafting Bench — V3 Live Pricer, Craft Advisor, Merchant Repricer & Passive HUD",
        );
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile failed: {e}");
        }
    }
}
