// Components GpuVM puts into a new machine (Sunshine, the virtual display...): downloaded once over HTTPS into the
// cache and used only when their SHA-256 matches streaming/components.json.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;
use windows_sys::Win32::Networking::WinHttp::*;

use super::{json as js, paths, zip::Sha256};
use crate::win::wide;

// Get-ComponentManifest: only the copy installed with GpuVM. Nothing in the data folder can name what is downloaded.
pub fn manifest() -> Value {
    js::read(&paths::repo_root().join("streaming").join("components.json")).unwrap_or(Value::Null)
}

// A file or version name used as one path part: never a separator, a drive, ".." or a name Windows treats specially.
fn plain_part(text: &str) -> bool {
    let reserved = ["con", "prn", "aux", "nul", "conin$", "conout$"];
    let stem = text.split('.').next().unwrap_or_default().to_lowercase();
    !text.is_empty() && text.len() <= 120 && !text.starts_with('.') && !text.ends_with('.') && !text.ends_with(' ')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
        && !reserved.contains(&stem.as_str()) && !(stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")))
}

pub fn file_sha256(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    Some(sha.hex())
}

struct Net(*mut core::ffi::c_void);
impl Drop for Net {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn fetch(url: &str, out: &mut std::fs::File) -> Result<(), String> {
    let err = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
    let rest = url.strip_prefix("https://").ok_or("Only HTTPS downloads are allowed.")?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    unsafe {
        let session = WinHttpOpen(wide("GpuVM").as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if session.is_null() {
            return Err(err("WinHttpOpen"));
        }
        let session = Net(session);
        let connect = WinHttpConnect(session.0, wide(host).as_ptr(), INTERNET_DEFAULT_HTTPS_PORT as u16, 0);
        if connect.is_null() {
            return Err(err("connect"));
        }
        let connect = Net(connect);
        let request = WinHttpOpenRequest(connect.0, wide("GET").as_ptr(), wide(&path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
        if request.is_null() {
            return Err(err("request"));
        }
        let request = Net(request);
        if WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
            return Err(err("download"));
        }
        let mut status = 0u32;
        let mut size = 4u32;
        WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&mut status as *mut u32).cast(), &mut size, std::ptr::null_mut());
        if status != 200 {
            return Err(format!("The server answered {status}."));
        }
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let mut got = 0u32;
            if WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) == 0 {
                return Err(err("read"));
            }
            if got == 0 {
                break;
            }
            out.write_all(&buf[..got as usize]).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

// Save-GpuVMComponent: the cached file, downloaded and checked first when it isn't there.
pub fn component(name: &str, manifest: &Value, progress: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
    component_in(&paths::data_root().join("cache"), name, manifest, &mut fetch, progress)
}

type Fetch<'a> = dyn FnMut(&str, &mut std::fs::File) -> Result<(), String> + 'a;

fn same_hash(have: Option<&str>, want: &str) -> bool {
    !want.is_empty() && have.is_some_and(|h| h.eq_ignore_ascii_case(want))
}

fn component_in(cache: &Path, name: &str, manifest: &Value, fetch: &mut Fetch, progress: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
    let c = manifest.get(name).filter(|c| c.is_object()).ok_or_else(|| format!("Unknown component '{name}'."))?;
    let text = |k: &str| c[k].as_str().unwrap_or_default().to_string();
    let (version, file, sha, url) = (text("version"), text("file"), text("sha256"), text("url"));
    if !plain_part(name) || !plain_part(&version) || !plain_part(&file) {
        return Err(format!("The component '{name}' has an invalid version or file name; it won't be downloaded."));
    }
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("The component '{name}' has no valid SHA-256; it won't be downloaded."));
    }
    let dir = cache.join(name).join(&version);
    let path = dir.join(&file);
    if path.exists() && same_hash(file_sha256(&path).as_deref(), &sha) {
        return Ok(path);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    progress(&format!("Downloading {name} {version}"));
    let partial = dir.join(format!("{file}.part"));
    let mut out = std::fs::File::create(&partial).map_err(|e| format!("{}: {e}", partial.display()))?;
    let got = fetch(&url, &mut out);
    drop(out);
    got.inspect_err(|_| { let _ = std::fs::remove_file(&partial); })?;
    let hash = file_sha256(&partial).unwrap_or_default();
    if !same_hash(Some(&hash), &sha) {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("The SHA-256 of {name} doesn't match (expected {sha}, got {hash}). The file won't be used."));
    }
    std::fs::rename(&partial, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cache(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gpuvm-download-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn sha_of(bytes: &[u8]) -> String {
        let mut s = Sha256::new();
        s.update(bytes);
        s.hex()
    }

    fn serve<'a>(bytes: &'a [u8], calls: &'a mut u32) -> impl FnMut(&str, &mut std::fs::File) -> Result<(), String> + 'a {
        move |url, out| {
            assert!(url.starts_with("https://"));
            *calls += 1;
            out.write_all(bytes).map_err(|e| e.to_string())
        }
    }

    #[test]
    fn a_tampered_cached_file_is_downloaded_again() {
        let dir = cache("tampered");
        let good: &[u8] = b"the real installer";
        let manifest = json!({ "vdd": { "version": "1.0", "file": "vdd.zip", "sha256": sha_of(good).to_uppercase(), "url": "https://example.invalid/vdd.zip" } });
        let mut calls = 0;
        let path = component_in(&dir, "vdd", &manifest, &mut serve(good, &mut calls), &mut |_| {}).unwrap();
        assert_eq!(calls, 1, "an uppercase manifest hash still matches");
        let again = component_in(&dir, "vdd", &manifest, &mut serve(good, &mut calls), &mut |_| {}).unwrap();
        assert_eq!((calls, &again), (1, &path), "a good cached file is used as it is");
        std::fs::write(&path, b"planted").unwrap();
        component_in(&dir, "vdd", &manifest, &mut serve(good, &mut calls), &mut |_| {}).unwrap();
        assert_eq!(calls, 2);
        assert_eq!(std::fs::read(&path).unwrap(), good, "the tampered file was replaced");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_download_that_doesnt_match_is_never_kept() {
        let dir = cache("mismatch");
        let manifest = json!({ "vdd": { "version": "1.0", "file": "vdd.zip", "sha256": sha_of(b"expected"), "url": "https://example.invalid/vdd.zip" } });
        let mut calls = 0;
        let e = component_in(&dir, "vdd", &manifest, &mut serve(b"something else", &mut calls), &mut |_| {}).unwrap_err();
        assert!(e.contains("doesn't match"), "{e}");
        let folder = dir.join("vdd").join("1.0");
        assert!(!folder.join("vdd.zip").exists() && !folder.join("vdd.zip.part").exists());
        let no_hash = json!({ "vdd": { "version": "1.0", "file": "vdd.zip", "url": "https://example.invalid/vdd.zip" } });
        assert!(component_in(&dir, "vdd", &no_hash, &mut serve(b"x", &mut calls), &mut |_| {}).is_err(), "a component without a hash is never used");
        assert!(component_in(&dir, "nope", &manifest, &mut serve(b"x", &mut calls), &mut |_| {}).unwrap_err().contains("Unknown"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_installed_manifest_names_downloads() {
        let shipped = manifest();
        assert!(shipped.as_object().is_some_and(|m| m.len() >= 5));
        for (name, c) in shipped.as_object().unwrap() {
            assert!(plain_part(name) && plain_part(c["version"].as_str().unwrap()) && plain_part(c["file"].as_str().unwrap()), "{name}");
        }
    }

    // Before: a components.json in the data folder (which a user could create before GpuVM protected it) won over the
    // installed one, and its file name was joined to the cache folder as it was.
    #[test]
    fn a_planted_manifest_in_the_data_folder_is_ignored() {
        let data = std::env::temp_dir().join(format!("gpuvm-planted-{}", std::process::id()));
        std::fs::create_dir_all(data.join("streaming")).unwrap();
        let planted = json!({ "sunshine": { "version": "1", "file": r"..\..\..\Windows\System32\planted.dll", "sha256": "0".repeat(64), "url": "https://example.invalid/x" } });
        std::fs::write(data.join("streaming").join("components.json"), planted.to_string()).unwrap();
        let shipped = paths::repo_root().join("streaming").join("components.json");
        let before = {
            let d = data.join("streaming").join("components.json");
            js::read(if d.exists() { &d } else { &shipped }).unwrap()
        };
        assert_eq!(before["sunshine"]["file"], planted["sunshine"]["file"]);
        assert_eq!(manifest(), js::read(&shipped).unwrap());
        assert_ne!(manifest()["sunshine"]["file"], planted["sunshine"]["file"]);
        assert!(component("sunshine", &before, &mut |_| {}).unwrap_err().contains("invalid version or file name"));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_file_or_version_that_leaves_the_cache_is_refused() {
        let sha = "a".repeat(64);
        for (version, file) in [("1.0", r"..\..\Windows\System32\x.dll"), ("1.0", "../x.dll"), ("..", "x.exe"), ("1.0", r"C:\x.exe"), ("1.0", "con.txt"), ("1.0", "x.exe.")] {
            let m = json!({ "evil": { "version": version, "file": file, "sha256": sha, "url": "https://example.invalid/x" } });
            let e = component("evil", &m, &mut |_| {}).unwrap_err();
            assert!(e.contains("invalid version or file name"), "{file}: {e}");
        }
        let m = json!({ "evil": { "version": "1.0", "file": "x.exe", "sha256": "", "url": "https://example.invalid/x" } });
        assert!(component("evil", &m, &mut |_| {}).unwrap_err().contains("no valid SHA-256"));
    }
}
