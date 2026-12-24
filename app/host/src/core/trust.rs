// Authenticode: a valid signature (WinVerifyTrust, revocation checked for the whole chain when the lists can be
// reached) and the signer's subject in .NET's form ("CN=..., O=..., C=US"). For Microsoft's own packages the chain
// must also end at one of Microsoft's roots, not only carry Microsoft's name.

use std::path::Path;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Cryptography::*;
use windows_sys::Win32::Security::WinTrust::*;

use crate::win::{wide_path, zeroed};

pub const MICROSOFT: &str = "CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US";

const GENERIC_VERIFY_V2: GUID = GUID::from_u128(0x00aac56b_cd44_11d0_8cc2_00c04fc295ee);

/// The signer's subject when the file's signature is valid, None otherwise.
#[cfg(test)]
pub fn valid_signer(path: &Path) -> Option<String> {
    verified(path, |_| true)
}

// A revocation list nobody can reach (no network) doesn't fail the check; a certificate known to be revoked does.
const REVOCATION_UNKNOWN: [i32; 3] = [0x800B010Eu32 as i32, 0x80092013u32 as i32, 0x80092012u32 as i32];

fn verified(path: &Path, chain_ok: impl Fn(HANDLE) -> bool) -> Option<String> {
    match check(path, WTD_REVOKE_WHOLECHAIN, &chain_ok) {
        Err(status) if REVOCATION_UNKNOWN.contains(&status) => check(path, WTD_REVOKE_NONE, &chain_ok).ok().flatten(),
        other => other.ok().flatten(),
    }
}

fn check(path: &Path, revocation: u32, chain_ok: &impl Fn(HANDLE) -> bool) -> Result<Option<String>, i32> {
    let file = wide_path(path);
    let mut info: WINTRUST_FILE_INFO = zeroed();
    info.cbStruct = std::mem::size_of::<WINTRUST_FILE_INFO>() as u32;
    info.pcwszFilePath = file.as_ptr();
    let mut data: WINTRUST_DATA = zeroed();
    data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    data.fdwRevocationChecks = revocation;
    data.dwProvFlags = WTD_REVOCATION_CHECK_CHAIN;
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous.pFile = &raw mut info;
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    let mut action = GENERIC_VERIFY_V2;
    // SAFETY: no window, and structures that say their size and outlive both calls, as does the path one points at.
    let status = unsafe { WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast()) };
    let subject = if status == 0 && chain_ok(data.hWVTStateData) { signer_subject(data.hWVTStateData) } else { None };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: the same structures, to close once the state the call above opened, whatever it answered.
    unsafe { WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut data).cast()) };
    if status == 0 { Ok(subject) } else { Err(status) }
}

// Who signed the file WinVerifyTrust has just checked, inside its state: valid until that is closed.
fn signer(state: HANDLE) -> Option<*const CRYPT_PROVIDER_SGNR> {
    // SAFETY: the state of a verification that isn't closed yet.
    let provider = unsafe { WTHelperProvDataFromStateData(state) };
    if provider.is_null() {
        return None;
    }
    // SAFETY: that state's data; the first signer, not one that countersigned it.
    let signer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, 0, 0) };
    (!signer.is_null()).then_some(signer.cast_const())
}

// The signer's chain ends at the Microsoft root that signs its applications (2011's), checked by Windows' own policy. What
// is part of Windows is signed with another one (2010's) and isn't taken here.
fn microsoft_root(state: HANDLE) -> bool {
    let Some(signer) = signer(state) else { return false };
    // SAFETY: a signer of the state, still open.
    let chain = unsafe { (*signer).pChainContext };
    if chain.is_null() {
        return false;
    }
    let mut para: CERT_CHAIN_POLICY_PARA = zeroed();
    para.cbSize = std::mem::size_of::<CERT_CHAIN_POLICY_PARA>() as u32;
    para.dwFlags = MICROSOFT_ROOT_CERT_CHAIN_POLICY_CHECK_APPLICATION_ROOT_FLAG;
    let mut status: CERT_CHAIN_POLICY_STATUS = zeroed();
    status.cbSize = std::mem::size_of::<CERT_CHAIN_POLICY_STATUS>() as u32;
    // SAFETY: that signer's chain and two structures of ours that say their size.
    let checked = unsafe { CertVerifyCertificateChainPolicy(CERT_CHAIN_POLICY_MICROSOFT_ROOT, chain, &para, &mut status) } != 0;
    checked && status.dwError == 0
}

fn signer_subject(state: HANDLE) -> Option<String> {
    let signer = signer(state)?;
    // SAFETY: a signer of the state, still open: as many certificates as it counts, its own first.
    let cert = unsafe {
        if (*signer).csCertChain == 0 || (*signer).pasCertChain.is_null() {
            return None;
        }
        (*(*signer).pasCertChain).pCert
    };
    if cert.is_null() {
        return None;
    }
    // SAFETY: a certificate always has its information, which lives as long as it does.
    let name = unsafe { &raw const (*(*cert).pCertInfo).Subject };
    let flags = CERT_X500_NAME_STR | CERT_NAME_STR_REVERSE_FLAG;
    // SAFETY: that name; without a buffer it only says the characters it needs, the NUL included.
    let n = unsafe { CertNameToStrW(X509_ASN_ENCODING, name, flags, std::ptr::null_mut(), 0) };
    if n <= 1 {
        return None;
    }
    let mut buf = vec![0u16; n as usize];
    // SAFETY: the same name and a buffer valid for the length given.
    unsafe { CertNameToStrW(X509_ASN_ENCODING, name, flags, buf.as_mut_ptr(), n) };
    Some(String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// Test-MicrosoftSignature: valid, and signed by Microsoft exactly (the whole subject, not a prefix).
pub fn is_microsoft(path: &Path) -> bool {
    verified(path, microsoft_root).as_deref() == Some(MICROSOFT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_own_files_carry_microsofts_signature() {
        let windir = std::env::var("windir").unwrap();
        // notepad.exe is catalog-signed (no embedded signature): only an embedded one counts here, like the module's check.
        let kernel = Path::new(&windir).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let signer = valid_signer(&kernel);
        assert!(signer.is_none() || signer.as_deref().unwrap().starts_with("CN=Microsoft"));
        let me = std::env::current_exe().unwrap();
        assert!(!is_microsoft(&me));
        assert!(!is_microsoft(Path::new(r"C:\does-not-exist.msixbundle")));
    }

    // The packages GpuVM downloaded, as Get-AuthenticodeSignature reads them: cargo test -- --ignored signatures
    #[test]
    #[ignore]
    fn signatures_of_the_downloaded_packages() {
        let cache = Path::new(r"C:\ProgramData\GpuVM\cache");
        let mut packages = 0;
        for entry in walk(cache) {
            let name = entry.to_string_lossy().to_lowercase();
            if name.ends_with(".msixbundle") || name.ends_with(".appx") {
                assert!(is_microsoft(&entry), "{}", entry.display());
                packages += 1;
                let copy = std::env::temp_dir().join(format!("gpuvm-trust-{}.appx", std::process::id()));
                let mut bytes = std::fs::read(&entry).unwrap();
                let mid = bytes.len() / 2;
                bytes[mid] ^= 0xff;
                std::fs::write(&copy, bytes).unwrap();
                assert!(!is_microsoft(&copy), "a changed package must not pass");
                std::fs::remove_file(&copy).unwrap();
            } else if name.ends_with(".msi") {
                assert!(valid_signer(&entry).unwrap().starts_with("CN=David Lane, O=David Lane"));
                assert!(verified(&entry, microsoft_root).is_none(), "a valid signature from another root isn't Microsoft's");
            } else if name.ends_with(".xml") {
                assert!(valid_signer(&entry).is_none());
            }
        }
        assert!(packages >= 2);
    }

    fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
        }
        out
    }
}
