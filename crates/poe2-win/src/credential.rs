//! Native Windows Credential Manager storage for `POESESSID` and generic app secrets.
//!
//! Uses `CRED_TYPE_GENERIC` with `CRED_PERSIST_LOCAL_MACHINE` via Win32 `CredReadW` /
//! `CredWriteW` / `CredDeleteW` so session cookies never touch plain-text project files.

use anyhow::{Result, bail};

/// Canonical Windows Credential Manager target name for the PoE2 Trade2 session cookie.
pub const POE_SESSION_CRED_TARGET: &str = "poe2-ledger/poesessid";

/// Normalize a raw `POESESSID` value or `Cookie:` header fragment into the bare session token.
///
/// Accepts:
/// - Raw hex/alphanumeric token (`"0123456789abcdef..."`)
/// - Full or partial cookie string (`"POESESSID=0123456789abcdef; Path=/; HttpOnly"`)
/// - Multi-cookie header (`"cf_clearance=xyz; poesessid=0123456789abcdef; foo=bar"`)
/// - Surrounded by whitespace or single/double quotes
pub fn normalize_poe_session(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    if trimmed.is_empty() {
        return String::new();
    }

    let lower = trimmed.to_ascii_lowercase();
    let candidate = if let Some(idx) = lower.find("poesessid=") {
        let after = &trimmed[idx + "poesessid=".len()..];
        after
            .split(|c: char| c == ';' || c.is_whitespace() || c == '"' || c == '\'')
            .next()
            .unwrap_or("")
    } else {
        trimmed
            .split(|c: char| c == ';' || c.is_whitespace() || c == '"' || c == '\'')
            .next()
            .unwrap_or("")
    };

    candidate
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect()
}

/// Read a UTF-8 generic credential secret from Windows Credential Manager.
///
/// Returns `None` if the credential does not exist, cannot be read, or is empty.
#[cfg(windows)]
pub fn read_credential(target: &str) -> Option<String> {
    use windows::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };
    use windows::core::PCWSTR;

    let target = target.trim();
    if target.is_empty() {
        return None;
    }
    let wide_target = to_wide_null(target);
    let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();

    let ok = unsafe {
        CredReadW(
            PCWSTR(wide_target.as_ptr()),
            CRED_TYPE_GENERIC,
            Some(0),
            &mut cred_ptr,
        )
    };
    if ok.is_err() || cred_ptr.is_null() {
        return None;
    }

    unsafe {
        let cred = &*cred_ptr;
        let result = if !cred.CredentialBlob.is_null() && cred.CredentialBlobSize > 0 {
            let slice = std::slice::from_raw_parts(
                cred.CredentialBlob,
                cred.CredentialBlobSize as usize,
            );
            let s = String::from_utf8_lossy(slice)
                .trim_end_matches('\0')
                .to_string();
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        };
        CredFree(cred_ptr.cast());
        result
    }
}

/// Non-Windows stub returning `None`.
#[cfg(not(windows))]
pub fn read_credential(_target: &str) -> Option<String> {
    None
}

/// Write a UTF-8 generic credential secret into Windows Credential Manager
/// (`CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`).
#[cfg(windows)]
pub fn write_credential(target: &str, secret: &str) -> Result<()> {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    use windows::core::PWSTR;

    let target = target.trim();
    if target.is_empty() {
        bail!("credential target name must not be empty");
    }
    if secret.is_empty() {
        bail!("credential secret must not be empty");
    }
    let mut blob = secret.as_bytes().to_vec();
    let blob_len = u32::try_from(blob.len())
        .map_err(|_| anyhow::anyhow!("credential secret exceeds Windows blob limit"))?;

    let mut wide_target = to_wide_null(target);
    let mut wide_user = to_wide_null("poe2-crafting-bench");

    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(wide_target.as_mut_ptr()),
        CredentialBlobSize: blob_len,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(wide_user.as_mut_ptr()),
        ..Default::default()
    };

    unsafe { CredWriteW(&cred, 0) }
        .map_err(|e| anyhow::anyhow!("CredWriteW failed for '{target}': {e}"))?;
    Ok(())
}

/// Non-Windows stub returning an error.
#[cfg(not(windows))]
pub fn write_credential(_target: &str, _secret: &str) -> Result<()> {
    bail!("Windows Credential Manager is only available on Windows")
}

/// Delete a generic credential from Windows Credential Manager.
///
/// Returns `Ok(true)` if an entry existed and was deleted, `Ok(false)` if not found.
#[cfg(windows)]
pub fn delete_credential(target: &str) -> Result<bool> {
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
    use windows::core::PCWSTR;

    let target = target.trim();
    if target.is_empty() {
        return Ok(false);
    }
    let wide_target = to_wide_null(target);

    match unsafe { CredDeleteW(PCWSTR(wide_target.as_ptr()), CRED_TYPE_GENERIC, Some(0)) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
        Err(e) => bail!("CredDeleteW failed for '{target}': {e}"),
    }
}

/// Non-Windows stub returning `Ok(false)`.
#[cfg(not(windows))]
pub fn delete_credential(_target: &str) -> Result<bool> {
    Ok(false)
}

/// Read and normalize the stored PoE2 `POESESSID` session token from Windows Credential Manager.
pub fn read_poe_session() -> Option<String> {
    let raw = read_credential(POE_SESSION_CRED_TARGET)?;
    let norm = normalize_poe_session(&raw);
    if norm.is_empty() { None } else { Some(norm) }
}

/// Normalize and persist `POESESSID` into Windows Credential Manager.
pub fn write_poe_session(sid: &str) -> Result<()> {
    let norm = normalize_poe_session(sid);
    if norm.is_empty() {
        bail!("POESESSID is empty after normalization");
    }
    write_credential(POE_SESSION_CRED_TARGET, &norm)
}

/// Delete the stored `POESESSID` from Windows Credential Manager.
pub fn clear_poe_session() -> Result<bool> {
    delete_credential(POE_SESSION_CRED_TARGET)
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_poe_session_handles_raw_and_cookie_strings() {
        assert_eq!(
            normalize_poe_session("0123456789abcdef0123456789abcdef"),
            "0123456789abcdef0123456789abcdef"
        );
        assert_eq!(
            normalize_poe_session("  POESESSID=deadbeef1234; Path=/; HttpOnly  "),
            "deadbeef1234"
        );
        assert_eq!(
            normalize_poe_session("cf_clearance=abc; poesessid=9988aabbcc; other=1"),
            "9988aabbcc"
        );
        assert_eq!(
            normalize_poe_session("\"POESESSID=cafe1234\"\r\n"),
            "cafe1234"
        );
        assert_eq!(normalize_poe_session("   "), "");
        assert_eq!(normalize_poe_session("POESESSID=; Path=/"), "");
    }

    #[cfg(windows)]
    #[test]
    fn windows_credential_manager_roundtrip_isolated_target() {
        const TEST_TARGET: &str = "poe2-ledger/_unit_test_dummy";
        let _ = delete_credential(TEST_TARGET);

        assert_eq!(read_credential(TEST_TARGET), None);

        write_credential(TEST_TARGET, "test_secret_token_987654").expect("write credential");
        assert_eq!(
            read_credential(TEST_TARGET).as_deref(),
            Some("test_secret_token_987654")
        );

        // Overwrite works cleanly
        write_credential(TEST_TARGET, "updated_secret_token_123").expect("overwrite credential");
        assert_eq!(
            read_credential(TEST_TARGET).as_deref(),
            Some("updated_secret_token_123")
        );

        assert!(delete_credential(TEST_TARGET).expect("delete existing"));
        assert_eq!(read_credential(TEST_TARGET), None);
        assert!(!delete_credential(TEST_TARGET).expect("delete already missing"));
    }
}
