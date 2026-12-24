// Files of this PC sent into a running machine, to Desktop\Received of the user signed in there, as one tar archive
// through the agent (big files go straight to their place). This PC's files are listed and opened with the person's
// rights (this process's token with the administrator groups deny-only and no privileges), never through a link, and each one
// is checked to still be under the folder that was chosen.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::FromRawHandle;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows_sys::Win32::Foundation::{GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{CreateRestrictedToken, ImpersonateLoggedOnUser, RevertToSelf, SID_AND_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetFinalPathNameByHandleW, GetFullPathNameW, BY_HANDLE_FILE_INFORMATION,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::inside::{self, load_state, load_vm, name_arg, ps_string, strings};
use super::power::power_state;
use crate::fault::CANCELLED;
use crate::core::{broker, guest, json as js, paths, round};
use crate::win::wide;
use crate::worker::{only, pattern_error, Args, Ctx};

const RECEIVE_OPEN: &str = include_str!("../../../../guest/run/receive-open.ps1");
const RECEIVE_CLOSE: &str = include_str!("../../../../guest/run/receive-close.ps1");
const RESOLVER: &str = include_str!("../../../../guest/run/desktop-resolver.ps1");
const FOLDERS: &str = include_str!("../../../../guest/run/folders.ps1");
const BIG_FILE: &str = include_str!("../../../../guest/run/big-file.ps1");
const SEND_ENTRIES: &str = include_str!("../../../../guest/run/send-entries.ps1");
const MAX_ENTRIES: usize = 200_000;
const MAX_NAME: usize = 1024;
const CHUNK: usize = 4 << 20;
const DIRECT_MIN: u64 = 16 << 20;
const PIECE: u64 = 8 << 20;
const READ: u32 = 0x8000_0000;
const LIST_DIRECTORY: u32 = 0x1;
const SHARE_ALL: u32 = 0x7;
const OPEN_EXISTING: u32 = 3;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_REPARSE: u32 = 0x400;

// The groups that make someone an administrator, as Windows turns them off in a token that isn't elevated:
// Administrators, and "Local account and member of Administrators group".
const ADMIN_GROUPS: [&str; 2] = ["S-1-5-32-544", "S-1-5-114"];

// The person's token: the administrator groups deny-only and every privilege off, made once.
fn token() -> Result<HANDLE, String> {
    static TOKEN: OnceLock<usize> = OnceLock::new();
    if let Some(t) = TOKEN.get() {
        return Ok(*t as HANDLE);
    }
    unsafe {
        let mut own: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), 0x000F_01FF, &mut own) == 0 {
            return Err("Couldn't read the process's token.".into());
        }
        let mut deny = ADMIN_GROUPS.map(|_| SID_AND_ATTRIBUTES { Sid: std::ptr::null_mut(), Attributes: 0 });
        let valid = ADMIN_GROUPS.iter().zip(&mut deny).all(|(sid, group)| ConvertStringSidToSidW(wide(sid).as_ptr(), &mut group.Sid) != 0);
        let mut restricted: HANDLE = std::ptr::null_mut();
        let made = valid && CreateRestrictedToken(own, 1, deny.len() as u32, deny.as_ptr(), 0, std::ptr::null(), 0, std::ptr::null(), &mut restricted) != 0;
        let error = GetLastError();
        deny.iter().for_each(|group| { LocalFree(group.Sid.cast()); });
        windows_sys::Win32::Foundation::CloseHandle(own);
        if !made {
            return Err(format!("Couldn't create the user's token ({error})."));
        }
        Ok(*TOKEN.get_or_init(|| restricted as usize) as HANDLE)
    }
}

fn as_person<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let t = token()?;
    if unsafe { ImpersonateLoggedOnUser(t) } == 0 {
        return Err("Couldn't act as your user; nothing is sent.".into());
    }
    let out = f();
    unsafe { RevertToSelf() };
    out
}

// Opened where the caller already acts as the person: no link at the name is followed.
fn open_raw(path: &str, directory: bool) -> Result<File, String> {
    let h = unsafe {
        CreateFileW(wide(path).as_ptr(), if directory { LIST_DIRECTORY } else { READ }, SHARE_ALL, std::ptr::null(), OPEN_EXISTING,
            OPEN_REPARSE_POINT | if directory { BACKUP_SEMANTICS } else { 0 }, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        let error = unsafe { GetLastError() };
        if error == 5 {
            return Err(format!("Your user can't access {path}; nothing is sent."));
        }
        return Err(format!("{path} couldn't be opened (error {error}); nothing is sent."));
    }
    Ok(unsafe { File::from_raw_handle(h as _) })
}

fn open(path: &str, directory: bool) -> Result<File, String> {
    as_person(|| open_raw(path, directory))
}

fn attributes(f: &File, path: &str) -> Result<u32, String> {
    use std::os::windows::io::AsRawHandle;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle() as HANDLE, &mut info) } == 0 {
        return Err(format!("{path} couldn't be read; nothing is sent."));
    }
    if info.dwFileAttributes & ATTR_REPARSE != 0 {
        return Err(format!("{path} is a link; choose the real location."));
    }
    Ok(info.dwFileAttributes)
}

fn final_path(f: &File) -> Result<String, String> {
    use std::os::windows::io::AsRawHandle;
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(f.as_raw_handle() as HANDLE, buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
    if n == 0 || n >= buf.len() {
        return Err("Couldn't tell where a file is; nothing is sent.".into());
    }
    let p = String::from_utf16_lossy(&buf[..n]);
    Ok(if let Some(rest) = p.strip_prefix(r"\\?\UNC\") { format!(r"\\{rest}") } else { p.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(p) })
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn under(path: &str, root: &str) -> bool {
    same(path, root) || path.to_lowercase().starts_with(&(root.trim_end_matches('\\').to_lowercase() + "\\"))
}

pub fn full_path(path: &str) -> String {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetFullPathNameW(wide(path).as_ptr(), buf.len() as u32, buf.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    if n > 0 && n < buf.len() { String::from_utf16_lossy(&buf[..n]) } else { path.to_string() }
}

// The real place of a chosen file or folder, opened as the person: itself, not a link or reached through one.
fn root_of(path: &str, directory: bool) -> Result<String, String> {
    let f = open(path, directory)?;
    if (attributes(&f, path)? & ATTR_DIRECTORY != 0) != directory {
        return Err(format!("{path} changed while it was being prepared; try again."));
    }
    let real = final_path(&f)?;
    if !same(real.trim_end_matches('\\'), crate::win::long_path(path).trim_end_matches('\\')) {
        return Err(format!("{path} goes through a link to another folder; choose the real location."));
    }
    Ok(real)
}

fn open_file(path: &str, root: &str) -> Result<File, String> {
    let f = open(path, false)?;
    if attributes(&f, path)? & ATTR_DIRECTORY != 0 {
        return Err(format!("{path} changed while it was sent; try again."));
    }
    if !under(&final_path(&f)?, root) {
        return Err(format!("{path} now leads outside the chosen folder; nothing is sent."));
    }
    Ok(f)
}

struct Entry {
    rel: String,
    full: String,
    size: u64,
    dir: bool,
    root: String,
}

// Everything under a checked folder, listed as the person: links are skipped (counted), a folder that can't be
// listed stops the copy, and every folder must still be under the root.
fn list(top: &str, top_rel: &str, root: &str, out: &mut Vec<Entry>) -> Result<usize, String> {
    as_person(|| {
        let mut links = 0;
        let mut pending = vec![(top.to_string(), top_rel.to_string())];
        while let Some((dir, rel)) = pending.pop() {
            let f = open_raw(&dir, true)?;
            attributes(&f, &dir)?;
            if !under(&final_path(&f)?, root) {
                return Err(format!("{dir} now leads outside the chosen folder; nothing is sent."));
            }
            drop(f);
            let children: Vec<_> = std::fs::read_dir(&dir).and_then(|r| r.collect::<Result<Vec<_>, _>>()).map_err(|_| format!("{dir} couldn't be read; nothing is sent."))?;
            for child in children {
                let meta = child.metadata().map_err(|_| format!("{dir} couldn't be read; nothing is sent."))?;
                if meta.file_attributes() & ATTR_REPARSE != 0 {
                    links += 1;
                    continue;
                }
                let name = child.file_name().to_string_lossy().into_owned();
                let child_rel = format!(r"{rel}\{name}");
                let full = format!(r"{}\{name}", dir.trim_end_matches('\\'));
                if meta.is_dir() {
                    out.push(Entry { rel: child_rel.clone(), full: full.clone(), size: 0, dir: true, root: root.to_string() });
                    pending.push((full, child_rel));
                } else {
                    out.push(Entry { rel: child_rel, full, size: meta.len(), dir: false, root: root.to_string() });
                }
            }
        }
        Ok(links)
    })
}

fn starts(text: &str, prefix: &str) -> bool {
    text.to_lowercase().starts_with(&prefix.to_lowercase())
}

fn importable(source: &str) -> Result<(), String> {
    if source.encode_utf16().count() <= 3 {
        return Err("A whole drive can't be imported; choose a folder.".into());
    }
    let shown = |p: PathBuf| Some(p.display().to_string());
    let inside = [paths::default_root().ok().map(|p| p.display().to_string()), shown(paths::data_root()), shown(paths::windows_dir())];
    let not_above = inside.iter().cloned().chain([shown(paths::program_files()), shown(paths::program_files_x86()), shown(paths::program_data()), shown(paths::profiles_dir())]);
    for (i, p) in not_above.enumerate() {
        let Some(p) = p else { continue };
        let p = full_path(&p).trim_end_matches('\\').to_string();
        let above = starts(&format!(r"{p}\"), &format!(r"{source}\"));
        let within = i < 3 && starts(&format!(r"{source}\"), &format!(r"{p}\"));
        if above || within {
            return Err(format!("{source} can't be imported: it contains or is inside {p}."));
        }
    }
    Ok(())
}

fn sendable(path: &str) -> Result<(String, std::fs::Metadata), String> {
    let b = path.as_bytes();
    let drive = b.len() >= 4 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    if !drive || path.split('\\').skip(1).any(|p| p == "." || p == "..") {
        return Err(format!("{path} isn't a file or folder on a disk of this PC."));
    }
    // Written out long first: the protected folders below are compared by name, and a short name would slip past them.
    let full = crate::win::long_path(&full_path(path)).trim_end_matches('\\').to_string();
    let meta = std::fs::symlink_metadata(&full).map_err(|_| format!("{full} doesn't exist."))?;
    if meta.file_attributes() & ATTR_REPARSE != 0 {
        return Err(format!("{full} is a link; choose the real location."));
    }
    if meta.is_dir() {
        importable(&full)?;
        return Ok((full, meta));
    }
    let protected = [paths::default_root().ok().map(|p| p.display().to_string()), Some(paths::data_root().display().to_string()), Some(paths::windows_dir().display().to_string())];
    for p in protected.into_iter().flatten().filter(|p| !p.is_empty()) {
        let p = full_path(&p).trim_end_matches('\\').to_string();
        if starts(&format!(r"{full}\"), &format!(r"{p}\")) {
            return Err(format!("{full} can't be sent: it's inside {p}."));
        }
    }
    Ok((full, meta))
}

// Get-UniqueName: "name (2).ext" while the name is taken (ignoring case, as a hashtable's keys do).
fn unique(name: &str, taken: &[String]) -> String {
    let free = |n: &str| !taken.iter().any(|t| same(t, n));
    if free(name) {
        return name.to_string();
    }
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..).map(|i| format!("{base} ({i}){ext}")).find(|c| free(c)).unwrap_or_default()
}

// Assert-TransferName: a name another machine gave is a plain relative path.
fn transfer_name_ok(name: &str) -> Result<(), String> {
    let n = name.encode_utf16().count();
    if n == 0 || n > MAX_NAME {
        return Err("A file name isn't valid; nothing is copied.".into());
    }
    let bad = |p: &str| {
        p.is_empty() || p == "." || p == ".." || p.encode_utf16().count() > 255 || p.ends_with([' ', '.']) || p.chars().any(|c| (c as u32) < 0x20 || "<>:\"/|?*".contains(c))
    };
    if name.split('\\').any(bad) {
        return Err(format!("The name {name} isn't valid; nothing is copied."));
    }
    Ok(())
}

// Get-GuestTransferEntries: what the source machine lists, checked as data from a machine that could lie.
fn guest_entries(from: &str, list_of: &[String]) -> Result<(Vec<Entry>, usize), String> {
    let raw = guest::run(from, SEND_ENTRIES, &[json!(list_of)], 585)?.pop().unwrap_or(Value::Null);
    checked_entries(&raw)
}

fn checked_entries(raw: &Value) -> Result<(Vec<Entry>, usize), String> {
    let list = match &raw["entries"] {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        one => vec![one.clone()],
    };
    if list.len() > MAX_ENTRIES {
        return Err(format!("There are more than {MAX_ENTRIES} files; choose fewer."));
    }
    if list.is_empty() {
        return Err("Nothing to send was found in that machine.".into());
    }
    let mut entries = Vec::new();
    let mut tops: Vec<String> = Vec::new();
    let (mut top_from, mut top_to) = (String::new(), String::new());
    for e in &list {
        let mut rel = ps_string(&e["rel"]);
        transfer_name_ok(&rel)?;
        let size = match &e["size"] {
            Value::Number(n) if n.is_i64() || n.is_u64() => n.as_i64().filter(|s| *s >= 0),
            _ => None,
        }
        .ok_or("The source machine gave a size that isn't valid.")?;
        let parts: Vec<&str> = rel.split('\\').collect();
        if parts.len() == 1 {
            top_from = rel.clone();
            top_to = unique(&rel, &tops);
            tops.push(top_to.clone());
            rel = top_to.clone();
        } else if same(parts[0], &top_from) {
            rel = format!("{top_to}{}", &rel[parts[0].len()..]);
        } else {
            return Err(format!("The name {rel} isn't valid; nothing is copied."));
        }
        entries.push(Entry { rel, full: ps_string(&e["full"]), size: size as u64, dir: js::truthy(&e["dir"]), root: String::new() });
    }
    let skipped = raw["skipped"].as_u64().unwrap_or(0) as usize;
    Ok((entries, skipped))
}

// A file of the source machine, read whole through its agent; any other length means it changed.
fn guest_file(from: &str, e: &Entry) -> Result<Vec<u8>, String> {
    if e.size == 0 {
        return Ok(Vec::new());
    }
    let (_, blob) = broker::agent_blob(from, "sys.read", json!({ "path": e.full }), None, 120)?;
    blob.filter(|b| b.len() as u64 == e.size).ok_or_else(|| format!("{} changed while it was sent; try again.", e.rel))
}

fn host_entries(list_of: &[String]) -> Result<(Vec<Entry>, usize), String> {
    let mut entries = Vec::new();
    let mut tops: Vec<String> = Vec::new();
    let mut skipped = 0;
    for p in list_of {
        let (full, meta) = sendable(p)?;
        let leaf = full.rsplit('\\').next().unwrap_or_default().to_string();
        let top = unique(&leaf, &tops);
        tops.push(top.clone());
        let root = root_of(&full, meta.is_dir())?;
        if !meta.is_dir() {
            entries.push(Entry { rel: top, full, size: meta.len(), dir: false, root });
            continue;
        }
        entries.push(Entry { rel: top.clone(), full: full.clone(), size: 0, dir: true, root: root.clone() });
        skipped += list(&full, &top, &root, &mut entries)?;
    }
    Ok((entries, skipped))
}

// [Convert]::ToString(n, 8).PadLeft(width, '0').
fn octal(n: u64, width: usize) -> String {
    format!("{n:0width$o}")
}

fn ustar(buf: &mut [u8], at: usize, name: &str, size: u64, kind: u8, modified: u64) {
    let mut put = |off: usize, text: &[u8]| buf[at + off..at + off + text.len()].copy_from_slice(text);
    put(0, name.as_bytes());
    put(100, octal(if kind == b'5' { 493 } else { 420 }, 7).as_bytes());
    put(108, b"0000000");
    put(116, b"0000000");
    put(124, octal(size, 11).as_bytes());
    put(136, octal(modified, 11).as_bytes());
    buf[at + 156] = kind;
    buf[at + 257..at + 263].copy_from_slice(b"ustar\0");
    buf[at + 263..at + 265].copy_from_slice(b"00");
    buf[at + 148..at + 156].fill(b' ');
    let sum: u64 = buf[at..at + 512].iter().map(|&b| b as u64).sum();
    let check = octal(sum, 6) + "\0 ";
    buf[at + 148..at + 148 + check.len()].copy_from_slice(check.as_bytes());
}

// A pax record with the full UTF-8 name, then the ustar header (ASCII name, its last 99 characters).
fn tar_header(name: &str, size: u64, directory: bool) -> Vec<u8> {
    let modified = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let tar_name = name.replace('\\', "/") + if directory { "/" } else { "" };
    let record = format!("path={tar_name}\n");
    let body = record.len();
    let mut length = body + 1;
    while length.to_string().len() + 1 + body != length {
        length = length.to_string().len() + 1 + body;
    }
    let pax = format!("{length} {record}").into_bytes();
    let pax_blocks = pax.len().div_ceil(512);
    let mut out = vec![0u8; 512 + pax_blocks * 512 + 512];
    ustar(&mut out, 0, "PaxHeader", pax.len() as u64, b'x', modified);
    out[512..512 + pax.len()].copy_from_slice(&pax);
    let ascii: Vec<char> = tar_name.encode_utf16().map(|u| if (0x20..=0x7e).contains(&u) { u as u8 as char } else { '_' }).collect();
    let ascii: String = if ascii.len() > 99 { ascii[ascii.len() - 99..].iter().collect() } else { ascii.iter().collect() };
    ustar(&mut out, 512 + pax_blocks * 512, &ascii, if directory { 0 } else { size }, if directory { b'5' } else { b'0' }, modified);
    out
}

fn plain_name(part: &str) -> bool {
    part.chars().all(|c| (' '..='~').contains(&c))
}

// Windows' tar.exe (bsdtar 3.8) skips any name its ANSI code page can't spell ("Archive entry has empty or unreadable
// filename"), whatever the header holds, and the machine's code page isn't known here. So every name part outside
// printable ASCII goes in as a placeholder (big files are written at that path too) and the machine renames them back
// after unpacking, deepest first: the names in the archive, and the map, [{ p: placeholder path, n: real name }].
fn archive_names(rels: &[&str]) -> (Vec<String>, Vec<Value>) {
    let mut given: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut renames: Vec<(String, String)> = Vec::new();
    let names = rels.iter().map(|rel| {
        let (mut real, mut archived) = (String::new(), String::new());
        for part in rel.split('\\') {
            let sep = if real.is_empty() { "" } else { "\\" };
            real = format!("{real}{sep}{part}");
            let name = if plain_name(part) {
                part.to_string()
            } else {
                given.entry(real.to_lowercase()).or_insert_with(|| {
                    let placeholder = format!("~gpuvm-{}", renames.len() + 1);
                    renames.push((format!("{archived}{sep}{placeholder}"), part.to_string()));
                    placeholder
                }).clone()
            };
            archived = format!("{archived}{sep}{name}");
        }
        archived
    }).collect();
    renames.sort_by_key(|(p, _)| std::cmp::Reverse(p.matches('\\').count()));
    (names, renames.into_iter().map(|(p, n)| json!({ "p": p, "n": n })).collect())
}

struct Pipe<'a> {
    vm: &'a str,
    archive: String,
    offset: u64,
    buffer: Vec<u8>,
    sent: u64,
    total: u64,
    marker: PathBuf,
    next: Option<Instant>,
}

impl Pipe<'_> {
    fn progress(&mut self, ctx: &mut Ctx) {
        if self.next.is_some_and(|n| Instant::now() < n) {
            return;
        }
        self.next = Some(Instant::now() + Duration::from_millis(500));
        let percent = (100 * self.sent / self.total).min(99);
        let sent = self.sent.min(self.total);
        let (unit, label) = if self.total >= 1 << 30 { ((1u64 << 30) as f64, "GB") } else { ((1u64 << 20) as f64, "MB") };
        ctx.progress(&format!("Sending {percent} % · {} of {} {label}", round(sent as f64 / unit, 1), round(self.total as f64 / unit, 1)));
    }

    fn flush(&mut self, ctx: &mut Ctx) -> Result<(), String> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        if self.marker.exists() {
            return Err(CANCELLED.into());
        }
        broker::agent_blob(self.vm, "sys.write", json!({ "path": self.archive, "offset": self.offset }), Some(&self.buffer), 120)?;
        self.offset += self.buffer.len() as u64;
        self.sent += self.buffer.len() as u64;
        self.buffer.clear();
        self.progress(ctx);
        Ok(())
    }

    fn write(&mut self, mut bytes: &[u8], ctx: &mut Ctx) -> Result<(), String> {
        while !bytes.is_empty() {
            let n = bytes.len().min(CHUNK - self.buffer.len());
            self.buffer.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if self.buffer.len() == CHUNK {
                self.flush(ctx)?;
            }
        }
        Ok(())
    }
}

struct Receiver {
    dest: String,
    staging: String,
    archive: String,
    free: i64,
    profile: String,
    desktop: String,
    sid: String,
}

fn open_receiver(vm: &str, id: &str, folder: &str) -> Result<Receiver, String> {
    let a = guest::run(vm, RECEIVE_OPEN, &[json!(id), json!(folder), json!(RESOLVER), json!(FOLDERS)], 585)?.pop().unwrap_or(Value::Null);
    if js::truthy(&a["error"]) {
        return Err(guest::text(&a["error"], 400));
    }
    Ok(Receiver {
        dest: guest::text(&a["dest"], 400),
        staging: guest::text(&a["staging"], 460),
        archive: guest::text(&a["archive"], 480),
        free: a["free"].as_i64().or_else(|| a["free"].as_f64().map(|f| f as i64)).unwrap_or(0),
        profile: guest::text(&a["profile"], 400),
        desktop: guest::text(&a["desktop"], 400),
        sid: guest::text(&a["sid"], 200),
    })
}

struct Done {
    ok: bool,
    names: Vec<String>,
    error: String,
    dest: String,
    bytes: i64,
    files: i64,
}

fn close_receiver(vm: &str, id: &str, r: &Receiver, folder: &str, cancel: bool) -> Result<Done, String> {
    let info = json!({ "dest": r.dest, "staging": r.staging, "archive": r.archive, "profile": r.profile, "desktop": r.desktop, "folder": folder, "sid": r.sid });
    let a = guest::run(vm, RECEIVE_CLOSE, &[json!(id), json!(cancel), json!(FOLDERS), info], 585)?.pop().unwrap_or(Value::Null);
    let names = match &a["names"] {
        Value::Array(n) => n.iter().map(|x| guest::text(x, 260)).collect(),
        Value::Null => Vec::new(),
        one => vec![guest::text(one, 260)],
    };
    Ok(Done {
        ok: js::truthy(&a["ok"]),
        names,
        error: guest::text(&a["error"], 300),
        dest: guest::text(&a["dest"], 400),
        bytes: a["bytes"].as_i64().unwrap_or(-1),
        files: a["files"].as_i64().unwrap_or(-1),
    })
}

pub fn folder_ok(folder: &str) -> bool {
    let n = folder.encode_utf16().count();
    (1..=60).contains(&n) && folder != "." && folder != ".." && !folder.ends_with(['.', ' ']) && !folder.chars().any(|c| (c as u32) < 0x20 || "\\/:*?\"<>|".contains(c))
}

// Open-TransferSession: a machine files go to or come from runs and GpuVM has its password.
fn reachable(root: &std::path::Path, vm: &str) -> Result<(), String> {
    let saved = load_state(root, vm)?;
    if !js::truthy(&saved["guest"]) {
        return Err(format!("Save the Windows password of '{vm}' to send files to it."));
    }
    if power_state(&load_vm(root, vm)?) != "Running" {
        return Err(format!("The VM '{vm}' is off."));
    }
    Ok(())
}

// Files big enough to go straight to their place instead of into the archive.
fn goes_direct(e: &Entry) -> bool {
    !e.dir && e.size >= DIRECT_MIN
}

/// A big file being read: here, or in the machine it comes from.
enum Source<'a> {
    Here(File),
    Machine(&'a str),
}

impl Source<'_> {
    // Fills `piece` from `at`; false when the file no longer has that much.
    fn read(&mut self, e: &Entry, at: u64, piece: &mut [u8]) -> Result<bool, String> {
        match self {
            Source::Here(f) => {
                f.seek(SeekFrom::Start(at)).map_err(|err| format!("{}: {err}", e.full))?;
                let mut got = 0;
                while got < piece.len() {
                    let n = f.read(&mut piece[got..]).map_err(|err| format!("{}: {err}", e.full))?;
                    if n == 0 {
                        break;
                    }
                    got += n;
                }
                Ok(got == piece.len())
            }
            Source::Machine(name) => {
                let (_, blob) = broker::agent_blob(name, "sys.read", json!({ "path": e.full, "offset": at, "length": piece.len() }), None, 120)?;
                let Some(blob) = blob.filter(|b| b.len() == piece.len()) else { return Ok(false) };
                piece.copy_from_slice(&blob);
                Ok(true)
            }
        }
    }
}

/// One sending: the machine the files go to and the folder in it, and the machine they come from (this PC without one).
struct Sending<'a> {
    vm: &'a str,
    from: Option<&'a str>,
    folder: &'a str,
    id: &'a str,
    marker: PathBuf,
}

// The module's Send-GpuVMFile, from this PC or from another running machine (`from`, with paths inside it): the
// result it gives. A machine's files pass through this process's memory only.
pub fn send(vm: &str, paths_in: &[String], from: Option<&str>, folder: &str, id: &str, ctx: &mut Ctx) -> Result<Value, String> {
    if from.is_some_and(|f| f.eq_ignore_ascii_case(vm)) {
        return Err("Choose another machine to send to.".into());
    }
    let root = paths::default_root()?;
    reachable(&root, vm)?;
    if let Some(f) = from {
        reachable(&root, f)?;
    }
    let sending = Sending { vm, from, folder, id, marker: inside::transfer_marker(id) };
    let mut receiving = None;
    let outcome = sending.run(paths_in, &mut receiving, ctx);
    // Still receiving: it failed or was cancelled on the way, and the machine deletes what arrived.
    if let Some(r) = receiving {
        let _ = close_receiver(vm, id, &r, folder, true);
    }
    let _ = std::fs::remove_file(&sending.marker);
    outcome
}

impl Sending<'_> {
    fn run(&self, paths_in: &[String], receiving: &mut Option<Receiver>, ctx: &mut Ctx) -> Result<Value, String> {
        let (vm, folder) = (self.vm, self.folder);
        let (entries, skipped) = self.measure(paths_in, ctx)?;
        let total: u64 = entries.iter().map(|e| e.size).sum();
        let files = entries.iter().filter(|e| !e.dir).count();
        let r = receiving.insert(open_receiver(vm, self.id, folder)?);
        if total as i64 + (512 << 20) > r.free {
            return Err(format!("It doesn't fit: it's {} MB and {vm} has {} MB free.", total.div_ceil(1 << 20), r.free.max(0) >> 20));
        }
        let (names, renames) = archive_names(&entries.iter().map(|e| e.rel.as_str()).collect::<Vec<_>>());
        self.send_renames(&r.archive, &renames)?;
        let mut pipe = Pipe { vm, archive: r.archive.clone(), offset: 0, buffer: Vec::with_capacity(CHUNK), sent: 0, total: total.max(1), marker: self.marker.clone(), next: None };
        self.archive(&entries, &names, &mut pipe, ctx)?;
        pipe.flush(ctx)?;
        for (e, name) in entries.iter().zip(&names).filter(|(e, _)| goes_direct(e)) {
            self.send_big(e, &format!(r"{}\{}", r.staging.trim_end_matches('\\'), name), &mut pipe, ctx)?;
        }
        // Closed for good from here: a machine that couldn't save them isn't asked to cancel too.
        let r = receiving.take().ok_or("Nothing is receiving in the machine.")?;
        let done = close_receiver(vm, self.id, &r, folder, false)?;
        if !done.ok {
            return Err(format!("The machine couldn't save the files. {}", done.error));
        }
        if done.files != files as i64 || done.bytes != total as i64 {
            return Err(format!("The copy didn't arrive whole in {vm} ({} of {files} files, {} of {total} bytes in {}).", done.files, done.bytes, done.dest));
        }
        ctx.progress(&format!("Ready on {vm}'s desktop, in {folder}"));
        if skipped > 0 {
            ctx.warning(&format!("{skipped} links (shortcuts to other folders) were skipped."));
        }
        Ok(json!({ "name": vm, "from": self.from.unwrap_or_default(), "folder": folder, "path": done.dest, "items": done.names, "files": files, "bytes": total }))
    }

    fn measure(&self, paths_in: &[String], ctx: &mut Ctx) -> Result<(Vec<Entry>, usize), String> {
        match self.from {
            Some(f) => {
                ctx.progress(&format!("Measuring in {f}"));
                guest_entries(f, paths_in)
            }
            None => {
                ctx.progress("Measuring");
                host_entries(paths_in)
            }
        }
    }

    // The real names of what goes in under a placeholder, next to the archive.
    fn send_renames(&self, archive: &str, renames: &[Value]) -> Result<(), String> {
        if renames.is_empty() {
            return Ok(());
        }
        let map = match archive.rsplit_once('\\') { Some((dir, _)) => format!(r"{dir}\names.json"), None => return Err("Nothing is receiving in the machine.".into()) };
        let text = serde_json::to_vec(renames).map_err(|e| e.to_string())?;
        for (i, piece) in text.chunks(CHUNK).enumerate() {
            broker::agent_blob(self.vm, "sys.write", json!({ "path": map, "offset": i * CHUNK }), Some(piece), 120)?;
        }
        Ok(())
    }

    fn archive(&self, entries: &[Entry], names: &[String], pipe: &mut Pipe, ctx: &mut Ctx) -> Result<(), String> {
        let mut buf = vec![0u8; CHUNK];
        for (e, name) in entries.iter().zip(names) {
            if e.dir {
                pipe.write(&tar_header(name, 0, true), ctx)?;
                continue;
            }
            if goes_direct(e) {
                continue;
            }
            if let Some(source) = self.from {
                let bytes = guest_file(source, e)?;
                pipe.write(&tar_header(name, e.size, false), ctx)?;
                pipe.write(&bytes, ctx)?;
            } else {
                pipe.write(&tar_header(name, e.size, false), ctx)?;
                archive_host_file(e, &mut buf, pipe, ctx)?;
            }
            let pad = (512 - (e.size % 512)) % 512;
            pipe.write(&vec![0u8; pad as usize], ctx)?;
        }
        pipe.write(&[0u8; 1024], ctx)
    }

    fn send_big(&self, e: &Entry, dest: &str, pipe: &mut Pipe, ctx: &mut Ctx) -> Result<(), String> {
        guest::run(self.vm, BIG_FILE, &[json!(dest), json!(e.size)], 585)?;
        let mut source = match self.from {
            Some(name) => Source::Machine(name),
            None => Source::Here(open_file(&e.full, &e.root)?),
        };
        let mut piece = vec![0u8; PIECE as usize];
        let mut at = 0u64;
        while at < e.size {
            if self.marker.exists() {
                return Err(CANCELLED.into());
            }
            let piece = &mut piece[..PIECE.min(e.size - at) as usize];
            if !source.read(e, at, piece)? {
                return Err(format!("{} changed while it was sent; try again.", e.rel));
            }
            broker::agent_blob(self.vm, "sys.write", json!({ "path": dest, "offset": at }), Some(&*piece), 120)?;
            pipe.sent += piece.len() as u64;
            pipe.progress(ctx);
            at += piece.len() as u64;
        }
        Ok(())
    }
}

// As many bytes as its header says, or an error: a file that shrank would leave the archive unreadable.
fn archive_host_file(e: &Entry, buf: &mut [u8], pipe: &mut Pipe, ctx: &mut Ctx) -> Result<(), String> {
    let mut f = open_file(&e.full, &e.root)?;
    let mut left = e.size;
    while left > 0 {
        let n = f.read(&mut buf[..left.min(CHUNK as u64) as usize]).map_err(|err| format!("{}: {err}", e.full))?;
        if n == 0 {
            return Err(format!("{} changed while it was sent; try again.", e.rel));
        }
        pipe.write(&buf[..n], ctx)?;
        left -= n as u64;
    }
    Ok(())
}

pub fn send_file(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Path", "FromVM", "Folder", "TransferId"])?;
    let from = args.get("FromVM").map(ps_string).filter(|f| !f.is_empty());
    let folder = args.get("Folder").map(ps_string).unwrap_or_else(|| "Received".into());
    if !folder_ok(&folder) {
        return Err(pattern_error("Folder", &folder, r#"^(?!\.{1,2}$)(?!.*[. ]$)[^\\/:*?"<>|\x00-\x1f]{1,60}$"#));
    }
    let id = match args.get("TransferId") {
        Some(v) => ps_string(v),
        None => crate::wire::hex(&crate::wire::random::<16>()),
    };
    if !inside::transfer_id_ok(&id) {
        return Err(pattern_error("TransferId", &id, "^[a-f0-9]{8,32}$"));
    }
    let name = name_arg(args, "Name")?;
    let list = strings(args.get("Path"));
    if list.is_empty() {
        return Err("Cannot bind argument to parameter 'Path' because it is an empty array.".into());
    }
    send(name, &list, from.as_deref(), &folder, &id, ctx).map(|v| vec![v])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tar_headers_are_ustar_with_a_pax_name() {
        let h = tar_header(r"Fotos\año.png", 1234, false);
        assert_eq!(h.len(), 1536);
        assert_eq!(&h[257..263], b"ustar\0");
        assert_eq!(h[156], b'x');
        assert_eq!(&h[512..535], "23 path=Fotos/año.png\n".as_bytes());
        assert_eq!(&h[1024..1024 + 13], b"Fotos/a_o.png");
        assert_eq!(&h[1024 + 124..1024 + 135], b"00000002322");
        assert_eq!(&h[1024 + 100..1024 + 107], b"0000644");
        let sum: u64 = h[1024..1536].iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { 32 } else { b as u64 }).sum();
        assert_eq!(&h[1024 + 148..1024 + 156], (octal(sum, 6) + "\0 ").as_bytes());
        let d = tar_header("dir", 0, true);
        assert_eq!(d[1024 + 156], b'5');
        assert_eq!(&d[1024..1028], b"dir/");
    }

    // Needs the GpuVM service and a running machine with its agent: GPUVM_TEST_VM=<name> cargo test -- --ignored live
    #[test]
    #[ignore]
    fn live_lists_and_reads_files_of_a_machine() {
        let Ok(vm) = std::env::var("GPUVM_TEST_VM") else { return };
        let setup = "New-Item -ItemType Directory -Force C:\\GpuVM\\t55c-src\\sub | Out-Null; Set-Content -NoNewline C:\\GpuVM\\t55c-src\\a.txt 'hello'; Set-Content -NoNewline C:\\GpuVM\\t55c-src\\sub\\b.txt ''";
        guest::run(&vm, setup, &[], 60).unwrap();
        let (entries, skipped) = guest_entries(&vm, &[r"C:\GpuVM\t55c-src".to_string()]).unwrap();
        assert_eq!(skipped, 0);
        let rels: Vec<_> = entries.iter().map(|e| e.rel.as_str()).collect();
        assert!(rels.contains(&"t55c-src") && rels.contains(&r"t55c-src\a.txt") && rels.contains(&r"t55c-src\sub\b.txt"));
        let a = entries.iter().find(|e| e.rel.ends_with("a.txt")).unwrap();
        assert_eq!(guest_file(&vm, a).unwrap(), b"hello");
        let b = entries.iter().find(|e| e.rel.ends_with("b.txt")).unwrap();
        assert_eq!(guest_file(&vm, b).unwrap(), b"");
        assert_eq!(guest_entries(&vm, &[r"C:\GpuVM\t55c-none".to_string()]).err().unwrap(), "Nothing to send was found in that machine.");
        guest::run(&vm, "Remove-Item -Recurse -Force C:\\GpuVM\\t55c-src", &[], 60).unwrap();
    }

    // Names of a copy: two chosen items with one name, and what is under each, stay apart.
    #[test]
    fn items_of_another_machine_with_one_name_stay_apart() {
        let raw = json!({ "skipped": 0, "entries": [
            { "rel": "x.txt", "full": r"C:\a\x.txt", "size": 1, "dir": false },
            { "rel": "x.txt", "full": r"C:\b\x.txt", "size": 2, "dir": false },
            { "rel": "Fotos", "full": r"C:\a\Fotos", "size": 0, "dir": true },
            { "rel": r"Fotos\1.jpg", "full": r"C:\a\Fotos\1.jpg", "size": 3, "dir": false },
            { "rel": "Fotos", "full": r"C:\b\Fotos", "size": 0, "dir": true },
            { "rel": r"Fotos\1.jpg", "full": r"C:\b\Fotos\1.jpg", "size": 4, "dir": false },
        ] });
        let (entries, _) = checked_entries(&raw).unwrap();
        let rels: Vec<_> = entries.iter().map(|e| e.rel.as_str()).collect();
        assert_eq!(rels.join("|"), r"x.txt|x (2).txt|Fotos|Fotos\1.jpg|Fotos (2)|Fotos (2)\1.jpg");
        let liar = json!({ "entries": [{ "rel": "a", "full": "x", "size": -1, "dir": false }] });
        assert_eq!(checked_entries(&liar).err().unwrap(), "The source machine gave a size that isn't valid.");
        let stray = json!({ "entries": [{ "rel": "a", "full": "x", "size": 1 }, { "rel": r"b\c", "full": "y", "size": 1 }] });
        assert_eq!(checked_entries(&stray).err().unwrap(), r"The name b\c isn't valid; nothing is copied.");
        assert_eq!(checked_entries(&json!({ "entries": [] })).err().unwrap(), "Nothing to send was found in that machine.");
    }

    #[test]
    fn names_from_another_machine_are_checked() {
        assert!(transfer_name_ok(r"docs\a.txt").is_ok());
        for bad in ["", r"..\x", r"a\\b", "a:b", "a ", "a.", r"\a", "a\u{1}"] {
            assert!(transfer_name_ok(bad).is_err(), "{bad:?}");
        }
        assert_eq!(transfer_name_ok(&"a".repeat(1025)).unwrap_err(), "A file name isn't valid; nothing is copied.");
    }

    #[test]
    fn names_and_folders_follow_the_module() {
        assert_eq!(unique("a.txt", &["A.TXT".into()]), "a (2).txt");
        assert_eq!(unique("dir", &["dir".into(), "dir (2)".into()]), "dir (3)");
        assert!(folder_ok("Received") && folder_ok("Mis cosas"));
        assert!(!folder_ok("..") && !folder_ok("a.") && !folder_ok("a/b") && !folder_ok(&"x".repeat(61)));
        assert!(under(r"C:\A\b", r"c:\a") && !under(r"C:\AB", r"C:\A"));
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gpuvm-send-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn junction(link: &std::path::Path, target: &std::path::Path) {
        let ok = std::process::Command::new("cmd.exe").args(["/d", "/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap().status.success();
        assert!(ok);
    }

    fn short_path(path: &str) -> String {
        let mut buf = vec![0u16; 32768];
        let n = unsafe { windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(wide(path).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        assert!(n > 0 && n < buf.len());
        String::from_utf16_lossy(&buf[..n])
    }

    #[test]
    fn a_short_name_is_the_same_place_and_a_link_still_is_not() {
        use crate::win::{check_access, long_path, PathAccess};
        let d = scratch("short");
        let long = long_path(&d.join("Carpeta con nombre largo").display().to_string());
        std::fs::create_dir_all(&long).unwrap();
        let long = long_path(&long);
        std::fs::write(format!(r"{long}\archivo.txt"), "x").unwrap();
        let short = short_path(&long);
        if short.eq_ignore_ascii_case(&long) {
            eprintln!("this volume makes no 8.3 names; nothing to check");
            std::fs::remove_dir_all(&d).unwrap();
            return;
        }
        check_access(&short, PathAccess::ListFolder).unwrap();
        check_access(&format!(r"{short}\archivo.txt"), PathAccess::ReadFile).unwrap();
        assert!(same(&sendable(&short).unwrap().0, &long));
        assert!(same(&root_of(&short, true).unwrap(), &long));
        assert!(same(&root_of(&format!(r"{short}\archivo.txt"), false).unwrap(), &format!(r"{long}\archivo.txt")));

        let link = d.join("Enlace con nombre largo");
        junction(&link, std::path::Path::new(&long));
        let short_link = short_path(&long_path(&link.display().to_string()));
        assert!(check_access(&short_link, PathAccess::ListFolder).unwrap_err().contains("goes through a link"));
        assert!(check_access(&format!(r"{short_link}\archivo.txt"), PathAccess::ReadFile).unwrap_err().contains("goes through a link"));
        assert!(sendable(&short_link).unwrap_err().contains("is a link"));
        assert!(root_of(&format!(r"{short_link}\archivo.txt"), false).unwrap_err().contains("goes through a link"));
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sends_plain_items_of_this_pc_never_windows_or_links() {
        let d = scratch("plain");
        let file = d.join("foto.png");
        std::fs::write(&file, "x").unwrap();
        assert!(sendable(&file.display().to_string()).is_ok());
        assert!(sendable(&d.display().to_string()).is_ok());
        assert!(sendable("foto.png").is_err());
        let hosts = format!(r"{}\System32\drivers\etc\hosts", std::env::var("SystemRoot").unwrap());
        assert!(sendable(&hosts).unwrap_err().contains("can't be sent: it's inside"));
        let link = d.join("enlace");
        junction(&link, &PathBuf::from(std::env::var("SystemRoot").unwrap()));
        assert!(sendable(&link.display().to_string()).unwrap_err().contains("is a link"));
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn skips_links_inside_a_folder_and_keeps_two_items_with_one_name_apart() {
        let d = scratch("list");
        let (a, b) = (d.join(r"a\Proyecto"), d.join(r"b\Proyecto"));
        std::fs::create_dir_all(a.join("sub")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join(r"sub\uno.txt"), "uno").unwrap();
        std::fs::write(b.join("dos.txt"), "dos").unwrap();
        junction(&a.join("fuera"), &PathBuf::from(std::env::var("SystemRoot").unwrap()));
        let (entries, skipped) = host_entries(&[a.display().to_string(), b.display().to_string()]).unwrap();
        assert_eq!(skipped, 1);
        let rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
        assert!(rels.contains(&r"Proyecto\sub\uno.txt") && rels.contains(&r"Proyecto (2)\dos.txt"));
        assert!(!rels.iter().any(|r| r.contains("fuera")));
        let uno = entries.iter().find(|e| e.rel.ends_with("uno.txt")).unwrap();
        let mut text = String::new();
        open_file(&uno.full, &uno.root).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "uno");
        // A folder swapped for a junction after the listing leads outside: refused.
        std::fs::remove_dir_all(a.join("sub")).unwrap();
        std::fs::create_dir_all(d.join(r"elsewhere")).unwrap();
        std::fs::write(d.join(r"elsewhere\uno.txt"), "otro").unwrap();
        junction(&a.join("sub"), &d.join("elsewhere"));
        assert!(open_file(&uno.full, &uno.root).unwrap_err().contains("is a link") || open_file(&uno.full, &uno.root).unwrap_err().contains("outside"));
        std::fs::remove_dir(a.join("sub")).unwrap();
        std::fs::remove_dir(a.join("fuera")).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_only_administrators_read_is_refused_even_elevated() {
        let d = scratch("admin");
        let f = d.join("secreto.txt");
        std::fs::write(&f, "x").unwrap();
        // The user's own entry goes too: some temporary folders give their files one that isn't inherited.
        let user = format!("*{}", crate::win::own_sid().unwrap());
        let change = |args: &[&str]| assert!(std::process::Command::new("icacls.exe").arg(&f).args(args).output().unwrap().status.success(), "{args:?}");
        change(&["/inheritance:r", "/grant:r", "*S-1-5-32-544:F", "*S-1-5-18:F", "/Q"]);
        change(&["/remove:g", &user, "/Q"]);
        let path = f.display().to_string();
        assert!(root_of(&path, false).unwrap_err().contains("can't access"));
        // Windows' other group for the administrators with an account of this PC.
        change(&["/grant", "*S-1-5-114:F", "/Q"]);
        assert!(root_of(&path, false).unwrap_err().contains("can't access"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn names_outside_ascii_go_in_as_placeholders_renamed_deepest_first() {
        let (names, map) = archive_names(&["Carpeta ñ", r"Carpeta ñ\😀.txt", r"CARPETA Ñ\plain.txt", r"Carpeta ñ\日本", r"Carpeta ñ\日本\a€.txt", "ascii.txt"]);
        assert_eq!(names, ["~gpuvm-1", r"~gpuvm-1\~gpuvm-2", r"~gpuvm-1\plain.txt", r"~gpuvm-1\~gpuvm-3", r"~gpuvm-1\~gpuvm-3\~gpuvm-4", "ascii.txt"]);
        assert_eq!(map, [
            json!({ "p": r"~gpuvm-1\~gpuvm-3\~gpuvm-4", "n": "a€.txt" }),
            json!({ "p": r"~gpuvm-1\~gpuvm-2", "n": "😀.txt" }),
            json!({ "p": r"~gpuvm-1\~gpuvm-3", "n": "日本" }),
            json!({ "p": "~gpuvm-1", "n": "Carpeta ñ" }),
        ]);
        let (names, map) = archive_names(&[r"a\b c.txt", "x ~!.txt"]);
        assert_eq!((names, map.len()), (vec![r"a\b c.txt".to_string(), "x ~!.txt".to_string()], 0));
    }

    #[test]
    fn writes_a_tar_that_windows_reads_back_with_every_name() {
        let d = scratch("tar");
        let long = format!("Carpeta ñ\\{}.txt", "n".repeat(120));
        let entries = [("Carpeta ñ", None), (long.as_str(), Some("largo")), ("Carpeta ñ\\😀.txt", Some("x")), ("Carpeta ñ\\日本", None), ("Carpeta ñ\\日本\\a😀b.txt", Some("y"))];
        let (names, map) = archive_names(&entries.iter().map(|(n, _)| *n).collect::<Vec<_>>());
        let mut tar = Vec::new();
        for ((_, body), name) in entries.iter().zip(&names) {
            match body {
                None => tar.extend(tar_header(name, 0, true)),
                Some(body) => {
                    tar.extend(tar_header(name, body.len() as u64, false));
                    tar.extend(body.as_bytes());
                    tar.extend(vec![0u8; (512 - body.len() % 512) % 512]);
                }
            }
        }
        tar.extend([0u8; 1024]);
        std::fs::write(d.join("t.tar"), &tar).unwrap();
        std::fs::write(d.join("names.json"), serde_json::to_vec(&map).unwrap()).unwrap();
        std::fs::write(d.join("folders.ps1"), FOLDERS).unwrap();
        std::fs::create_dir(d.join("x")).unwrap();
        let tar_exe = format!(r"{}\System32\tar.exe", std::env::var("SystemRoot").unwrap());
        assert!(std::process::Command::new(tar_exe).arg("-x").arg("-f").arg(d.join("t.tar")).arg("-C").arg(d.join("x")).status().unwrap().success());
        // As the machine's receive-close does it, with Windows PowerShell 5.1.
        let restore = format!(". '{}'; Restore-GpuVMNames -Staging '{}' -Map '{}'", d.join("folders.ps1").display(), d.join("x").display(), d.join("names.json").display());
        let ps = paths::system32().join(r"WindowsPowerShell\v1.0\powershell.exe");
        let out = std::process::Command::new(ps).args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &restore]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(std::fs::read_to_string(d.join("x").join(&long)).unwrap(), "largo");
        assert_eq!(std::fs::read_to_string(d.join("x").join("Carpeta ñ").join("😀.txt")).unwrap(), "x");
        assert_eq!(std::fs::read_to_string(d.join("x").join("Carpeta ñ").join("日本").join("a😀b.txt")).unwrap(), "y");
        assert_eq!(std::fs::read_dir(d.join("x")).unwrap().count(), 1, "no placeholder is left");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_machine_isnt_sent_its_own_files_and_a_cancelled_transfer_writes_nothing_more() {
        let id = json!(1);
        let mut out = Vec::new();
        let mut ctx = Ctx::new(&id, &mut out);
        assert_eq!(send("vm1", &["C:\\x".into()], Some("VM1"), "Received", "0123abcd", &mut ctx).unwrap_err(), "Choose another machine to send to.");

        let d = scratch("cancel");
        let marker = d.join("x.cancel");
        std::fs::write(&marker, "cancel").unwrap();
        let mut pipe = Pipe { vm: "no-such-machine", archive: "a.tar".into(), offset: 0, buffer: Vec::new(), sent: 0, total: 1, marker, next: None };
        // Kept until a whole piece is ready; the cancel is seen before that piece goes.
        pipe.write(b"abc", &mut ctx).unwrap();
        assert_eq!(pipe.flush(&mut ctx).unwrap_err(), CANCELLED);
        assert_eq!((pipe.offset, pipe.sent), (0, 0));
        assert!(out.is_empty(), "no progress after the cancel");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn small_files_go_in_the_archive_and_big_ones_are_read_in_pieces() {
        let id = json!(1);
        let mut out = Vec::new();
        let mut ctx = Ctx::new(&id, &mut out);
        let d = scratch("archive");
        std::fs::create_dir(d.join("in")).unwrap();
        std::fs::write(d.join(r"in\a.txt"), "small").unwrap();
        std::fs::write(d.join(r"in\empty.txt"), "").unwrap();
        std::fs::File::create(d.join(r"in\big.bin")).unwrap().set_len(DIRECT_MIN).unwrap();
        let sending = Sending { vm: "no-such-machine", from: None, folder: "Received", id: "0123abcd", marker: d.join("x.cancel") };
        let (mut entries, _) = sending.measure(&[d.join("in").display().to_string()], &mut ctx).unwrap();
        let names: Vec<String> = entries.iter().map(|e| e.rel.clone()).collect();
        // Less than one piece in all: nothing is sent to the machine until the last flush.
        let pipe = || Pipe { vm: "no-such-machine", archive: "a.tar".into(), offset: 0, buffer: Vec::new(), sent: 0, total: 1, marker: d.join("x.cancel"), next: None };
        let mut p = pipe();
        sending.archive(&entries, &names, &mut p, &mut ctx).unwrap();
        assert_eq!((p.offset, p.buffer.len() % 512), (0, 0));
        std::fs::write(d.join("t.tar"), &p.buffer).unwrap();
        std::fs::create_dir(d.join("x")).unwrap();
        assert!(std::process::Command::new(paths::system32().join("tar.exe")).arg("-x").arg("-f").arg(d.join("t.tar")).arg("-C").arg(d.join("x")).status().unwrap().success());
        assert_eq!(std::fs::read_to_string(d.join(r"x\in\a.txt")).unwrap(), "small");
        assert_eq!(std::fs::read(d.join(r"x\in\empty.txt")).unwrap(), b"");
        assert!(!d.join(r"x\in\big.bin").exists(), "it goes straight to its place");

        let big = entries.iter().position(|e| goes_direct(e)).unwrap();
        let mut source = Source::Here(open_file(&entries[big].full, &entries[big].root).unwrap());
        let mut piece = vec![1u8; 1024];
        assert_eq!(source.read(&entries[big], DIRECT_MIN - 1024, &mut piece), Ok(true));
        assert!(piece.iter().all(|b| *b == 0));
        assert_eq!(source.read(&entries[big], DIRECT_MIN - 1023, &mut piece), Ok(false), "the file ends before the piece does");

        let small = entries.iter().position(|e| e.rel.ends_with("a.txt")).unwrap();
        entries[small].size += 1;
        assert_eq!(sending.archive(&entries, &names, &mut pipe(), &mut ctx).unwrap_err(), r"in\a.txt changed while it was sent; try again.");
        drop(source);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn this_pc_paths_are_checked() {
        assert!(sendable(r"relative\x").unwrap_err().contains("isn't a file or folder"));
        assert!(sendable(r"C:\a\..\b").unwrap_err().contains("isn't a file or folder"));
        assert!(sendable(r"C:\no-such-gpuvm-file").unwrap_err().contains("doesn't exist"));
        assert!(sendable(r"C:\").is_err());
    }
}
