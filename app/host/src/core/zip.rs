// .gpuvm files: a ZIP (ZIP64 for disks over 4 GB) as .NET's ZipArchive writes and reads it, holding disk.vhdx and
// manifest.json. Entries are stored or deflated.

use std::io::{Read, Seek, SeekFrom, Write};

use windows_sys::Win32::Security::Cryptography::*;
use crate::win::zeroed;

// CRC-32 (the ZIP polynomial) sliced by 16: a whole disk goes through it, so it must keep up with the disk.
const fn crc_tables() -> [[u32; 256]; 16] {
    let mut t = [[0u32; 256]; 16];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut s = 1;
    while s < 16 {
        let mut i = 0;
        while i < 256 {
            let prev = t[s - 1][i];
            t[s][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            i += 1;
        }
        s += 1;
    }
    t
}

static CRC: [[u32; 256]; 16] = crc_tables();

pub fn crc32(initial: u32, data: &[u8]) -> u32 {
    let mut c = !initial;
    let mut chunks = data.chunks_exact(16);
    for b in &mut chunks {
        let x = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        c = CRC[15][(x & 0xff) as usize]
            ^ CRC[14][((x >> 8) & 0xff) as usize]
            ^ CRC[13][((x >> 16) & 0xff) as usize]
            ^ CRC[12][(x >> 24) as usize]
            ^ CRC[11][b[4] as usize]
            ^ CRC[10][b[5] as usize]
            ^ CRC[9][b[6] as usize]
            ^ CRC[8][b[7] as usize]
            ^ CRC[7][b[8] as usize]
            ^ CRC[6][b[9] as usize]
            ^ CRC[5][b[10] as usize]
            ^ CRC[4][b[11] as usize]
            ^ CRC[3][b[12] as usize]
            ^ CRC[2][b[13] as usize]
            ^ CRC[1][b[14] as usize]
            ^ CRC[0][b[15] as usize];
    }
    for &b in chunks.remainder() {
        c = CRC[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// A SHA-256 as it is fed, its handle closed when dropped.
pub struct Sha256(BCRYPT_HASH_HANDLE);

impl Sha256 {
    pub fn new() -> Self {
        let mut h: BCRYPT_HASH_HANDLE = std::ptr::null_mut();
        // SAFETY: Windows' own algorithm, a handle of ours to fill and no memory nor secret given.
        let status = unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, std::ptr::null_mut(), 0, std::ptr::null(), 0, 0) };
        assert!(status == 0, "BCryptCreateHash failed: {status:#x}");
        Sha256(h)
    }
    pub fn update(&mut self, data: &[u8]) {
        for part in data.chunks(1 << 30) {
            // SAFETY: an open hash and a slice with its length, which fits in 32 bits.
            let status = unsafe { BCryptHashData(self.0, part.as_ptr(), part.len() as u32, 0) };
            assert!(status == 0, "BCryptHashData failed: {status:#x}");
        }
    }
    pub fn hex(self) -> String {
        let mut out = [0u8; 32];
        // SAFETY: an open hash, finished once since `self` ends here, and room for its 32 bytes.
        let status = unsafe { BCryptFinishHash(self.0, out.as_mut_ptr(), 32, 0) };
        assert!(status == 0, "BCryptFinishHash failed: {status:#x}");
        crate::wire::hex(&out)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        // SAFETY: made by `new`, owned by this value and closed once.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Method {
    Store,
    Deflate,
}

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const END64: u32 = 0x0606_4b50;
const LOCATOR64: u32 = 0x0706_4b50;
const MAX32: u32 = u32::MAX;

struct Written {
    name: String,
    method: Method,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
}

pub struct Writer<W: Write + Seek> {
    out: W,
    entries: Vec<Written>,
    stamp: (u16, u16),
}

// DOS date and time of now, in local time, as ZIP entries carry them.
fn dos_now() -> (u16, u16) {
    let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = zeroed();
    // SAFETY: a structure of ours to fill.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st) };
    let time = (st.wHour << 11) | (st.wMinute << 5) | (st.wSecond / 2);
    let date = ((st.wYear.saturating_sub(1980)) << 9) | (st.wMonth << 5) | st.wDay;
    (time, date)
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

impl<W: Write + Seek> Writer<W> {
    pub fn new(out: W) -> Self {
        Writer { out, entries: Vec::new(), stamp: dos_now() }
    }

    // Copies `source` into a new entry; `step` sees the bytes read so far. Returns the bytes and their SHA-256.
    pub fn add(&mut self, name: &str, method: Method, source: &mut dyn Read, limit: u64, step: &mut dyn FnMut(u64)) -> Result<(u64, String), String> {
        let offset = self.out.stream_position().map_err(io)?;
        let mut h = Vec::with_capacity(30 + name.len() + 20);
        h.extend_from_slice(&LOCAL.to_le_bytes());
        h.extend_from_slice(&45u16.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(&(if method == Method::Deflate { 8u16 } else { 0 }).to_le_bytes());
        h.extend_from_slice(&self.stamp.0.to_le_bytes());
        h.extend_from_slice(&self.stamp.1.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&MAX32.to_le_bytes());
        h.extend_from_slice(&MAX32.to_le_bytes());
        h.extend_from_slice(&(name.len() as u16).to_le_bytes());
        h.extend_from_slice(&20u16.to_le_bytes());
        h.extend_from_slice(name.as_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(&[0u8; 16]);
        self.out.write_all(&h).map_err(io)?;

        let mut sha = Sha256::new();
        let mut crc = 0u32;
        let mut done = 0u64;
        let mut compressed = 0u64;
        let mut buf = vec![0u8; 4 << 20];
        let mut deflater = (method == Method::Deflate).then(|| Box::new(miniz_oxide::deflate::core::CompressorOxide::new(
            miniz_oxide::deflate::core::create_comp_flags_from_zip_params(1, -15, 0))));
        let mut packed = vec![0u8; 1 << 20];
        loop {
            let n = source.read(&mut buf).map_err(io)?;
            done += n as u64;
            if done > limit {
                return Err("The file holds more data than it says; it isn't imported.".into());
            }
            sha.update(&buf[..n]);
            crc = crc32(crc, &buf[..n]);
            match deflater.as_mut() {
                None => {
                    self.out.write_all(&buf[..n]).map_err(io)?;
                    compressed += n as u64;
                }
                Some(c) => {
                    use miniz_oxide::deflate::core::{compress, TDEFLFlush, TDEFLStatus};
                    let flush = if n == 0 { TDEFLFlush::Finish } else { TDEFLFlush::None };
                    let mut input = &buf[..n];
                    loop {
                        let (status, used, made) = compress(c, input, &mut packed, flush);
                        self.out.write_all(&packed[..made]).map_err(io)?;
                        compressed += made as u64;
                        input = &input[used..];
                        if (status as i32) < 0 {
                            return Err("Couldn't compress the disk.".into());
                        }
                        if status == TDEFLStatus::Done || (flush == TDEFLFlush::None && input.is_empty() && made < packed.len()) {
                            break;
                        }
                    }
                }
            }
            if n == 0 {
                break;
            }
            step(done);
        }
        let end = self.out.stream_position().map_err(io)?;
        self.out.seek(SeekFrom::Start(offset + 14)).map_err(io)?;
        self.out.write_all(&crc.to_le_bytes()).map_err(io)?;
        self.out.seek(SeekFrom::Start(offset + 30 + name.len() as u64 + 4)).map_err(io)?;
        self.out.write_all(&done.to_le_bytes()).map_err(io)?;
        self.out.write_all(&compressed.to_le_bytes()).map_err(io)?;
        self.out.seek(SeekFrom::Start(end)).map_err(io)?;
        self.entries.push(Written { name: name.into(), method, crc, compressed, size: done, offset });
        Ok((done, sha.hex()))
    }

    pub fn finish(mut self) -> Result<W, String> {
        let start = self.out.stream_position().map_err(io)?;
        let mut cd = Vec::new();
        for e in &self.entries {
            cd.extend_from_slice(&CENTRAL.to_le_bytes());
            cd.extend_from_slice(&45u16.to_le_bytes());
            cd.extend_from_slice(&45u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&(if e.method == Method::Deflate { 8u16 } else { 0 }).to_le_bytes());
            cd.extend_from_slice(&self.stamp.0.to_le_bytes());
            cd.extend_from_slice(&self.stamp.1.to_le_bytes());
            cd.extend_from_slice(&e.crc.to_le_bytes());
            cd.extend_from_slice(&MAX32.to_le_bytes());
            cd.extend_from_slice(&MAX32.to_le_bytes());
            cd.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&28u16.to_le_bytes());
            cd.extend_from_slice(&[0u8; 6]);
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&MAX32.to_le_bytes());
            cd.extend_from_slice(e.name.as_bytes());
            cd.extend_from_slice(&1u16.to_le_bytes());
            cd.extend_from_slice(&24u16.to_le_bytes());
            cd.extend_from_slice(&e.size.to_le_bytes());
            cd.extend_from_slice(&e.compressed.to_le_bytes());
            cd.extend_from_slice(&e.offset.to_le_bytes());
        }
        let end64 = start + cd.len() as u64;
        let count = self.entries.len() as u64;
        cd.extend_from_slice(&END64.to_le_bytes());
        cd.extend_from_slice(&44u64.to_le_bytes());
        cd.extend_from_slice(&45u16.to_le_bytes());
        cd.extend_from_slice(&45u16.to_le_bytes());
        cd.extend_from_slice(&[0u8; 8]);
        cd.extend_from_slice(&count.to_le_bytes());
        cd.extend_from_slice(&count.to_le_bytes());
        cd.extend_from_slice(&(end64 - start).to_le_bytes());
        cd.extend_from_slice(&start.to_le_bytes());
        cd.extend_from_slice(&LOCATOR64.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&end64.to_le_bytes());
        cd.extend_from_slice(&1u32.to_le_bytes());
        cd.extend_from_slice(&END.to_le_bytes());
        cd.extend_from_slice(&[0u8; 4]);
        cd.extend_from_slice(&(count as u16).to_le_bytes());
        cd.extend_from_slice(&(count as u16).to_le_bytes());
        cd.extend_from_slice(&MAX32.to_le_bytes());
        cd.extend_from_slice(&MAX32.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        self.out.write_all(&cd).map_err(io)?;
        self.out.flush().map_err(io)?;
        Ok(self.out)
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub method: Method,
    pub compressed: u64,
    pub size: u64,
    offset: u64,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    b.get(i..i + 2).map(|s| u16::from_le_bytes(s.try_into().unwrap()))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    b.get(i..i + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    b.get(i..i + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()))
}

const NOT_ZIP: &str = "not a zip";

// The entries listed in the archive's central directory (at most `max`).
pub fn entries<R: Read + Seek>(r: &mut R, max: usize) -> Result<Vec<Entry>, String> {
    let len = r.seek(SeekFrom::End(0)).map_err(io)?;
    let tail_len = len.min(65_557) as usize;
    let mut tail = vec![0u8; tail_len];
    r.seek(SeekFrom::Start(len - tail_len as u64)).map_err(io)?;
    r.read_exact(&mut tail).map_err(io)?;
    let at = (0..tail_len.saturating_sub(21)).rev().find(|&i| u32_at(&tail, i) == Some(END)).ok_or(NOT_ZIP)?;
    let end_pos = len - (tail_len - at) as u64;
    let mut count = u16_at(&tail, at + 10).ok_or(NOT_ZIP)? as u64;
    let mut cd_size = u32_at(&tail, at + 12).ok_or(NOT_ZIP)? as u64;
    let mut cd_start = u32_at(&tail, at + 16).ok_or(NOT_ZIP)? as u64;
    if end_pos >= 20 {
        let mut loc = [0u8; 20];
        r.seek(SeekFrom::Start(end_pos - 20)).map_err(io)?;
        r.read_exact(&mut loc).map_err(io)?;
        if u32_at(&loc, 0) == Some(LOCATOR64) {
            let pos = u64_at(&loc, 8).ok_or(NOT_ZIP)?;
            let mut e = [0u8; 56];
            r.seek(SeekFrom::Start(pos)).map_err(io)?;
            r.read_exact(&mut e).map_err(io)?;
            if u32_at(&e, 0) != Some(END64) {
                return Err(NOT_ZIP.into());
            }
            count = u64_at(&e, 32).ok_or(NOT_ZIP)?;
            cd_size = u64_at(&e, 40).ok_or(NOT_ZIP)?;
            cd_start = u64_at(&e, 48).ok_or(NOT_ZIP)?;
        }
    }
    if count > max as u64 || cd_size > 1 << 20 || cd_start.checked_add(cd_size).is_none_or(|e| e > len) {
        return Err(NOT_ZIP.into());
    }
    let mut cd = vec![0u8; cd_size as usize];
    r.seek(SeekFrom::Start(cd_start)).map_err(io)?;
    r.read_exact(&mut cd).map_err(io)?;
    let mut out = Vec::new();
    let mut i = 0usize;
    for _ in 0..count {
        if u32_at(&cd, i) != Some(CENTRAL) {
            return Err(NOT_ZIP.into());
        }
        let method = match u16_at(&cd, i + 10).ok_or(NOT_ZIP)? {
            0 => Method::Store,
            8 => Method::Deflate,
            _ => return Err(NOT_ZIP.into()),
        };
        let mut compressed = u32_at(&cd, i + 20).ok_or(NOT_ZIP)? as u64;
        let mut size = u32_at(&cd, i + 24).ok_or(NOT_ZIP)? as u64;
        let n = u16_at(&cd, i + 28).ok_or(NOT_ZIP)? as usize;
        let m = u16_at(&cd, i + 30).ok_or(NOT_ZIP)? as usize;
        let k = u16_at(&cd, i + 32).ok_or(NOT_ZIP)? as usize;
        let mut offset = u32_at(&cd, i + 42).ok_or(NOT_ZIP)? as u64;
        let name = cd.get(i + 46..i + 46 + n).ok_or(NOT_ZIP)?;
        let extra = cd.get(i + 46 + n..i + 46 + n + m).ok_or(NOT_ZIP)?;
        let mut j = 0usize;
        while j + 4 <= extra.len() {
            let (id, sz) = (u16_at(extra, j).unwrap(), u16_at(extra, j + 2).unwrap() as usize);
            if id == 1 {
                let mut p = j + 4;
                for field in [&mut size, &mut compressed, &mut offset] {
                    if *field == MAX32 as u64 {
                        *field = u64_at(extra, p).ok_or(NOT_ZIP)?;
                        p += 8;
                    }
                }
            }
            j += 4 + sz;
        }
        out.push(Entry { name: String::from_utf8_lossy(name).into_owned(), method, compressed, size, offset });
        i += 46 + n + m + k;
    }
    Ok(out)
}

// A reader of one entry's uncompressed bytes.
pub fn open<'a, R: Read + Seek>(r: &'a mut R, e: &Entry) -> Result<Box<dyn Read + 'a>, String> {
    let mut h = [0u8; 30];
    r.seek(SeekFrom::Start(e.offset)).map_err(io)?;
    r.read_exact(&mut h).map_err(io)?;
    if u32_at(&h, 0) != Some(LOCAL) {
        return Err(NOT_ZIP.into());
    }
    let skip = u16_at(&h, 26).unwrap() as i64 + u16_at(&h, 28).unwrap() as i64;
    r.seek(SeekFrom::Current(skip)).map_err(io)?;
    let raw = r.take(e.compressed);
    Ok(match e.method {
        Method::Store => Box::new(raw),
        Method::Deflate => Box::new(Inflate { src: raw, state: miniz_oxide::inflate::stream::InflateState::new_boxed(miniz_oxide::DataFormat::Raw), inbuf: vec![0; 1 << 20], start: 0, end: 0, done: false }),
    })
}

struct Inflate<R: Read> {
    src: R,
    state: Box<miniz_oxide::inflate::stream::InflateState>,
    inbuf: Vec<u8>,
    start: usize,
    end: usize,
    done: bool,
}

impl<R: Read> Read for Inflate<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        use miniz_oxide::{MZError, MZFlush, MZStatus};
        loop {
            if self.done || out.is_empty() {
                return Ok(0);
            }
            if self.start == self.end {
                self.start = 0;
                self.end = self.src.read(&mut self.inbuf)?;
            }
            let eof = self.end == 0;
            let r = miniz_oxide::inflate::stream::inflate(&mut self.state, &self.inbuf[self.start..self.end], out, if eof { MZFlush::Finish } else { MZFlush::None });
            self.start += r.bytes_consumed;
            match r.status {
                Ok(MZStatus::StreamEnd) => self.done = true,
                Ok(_) => {}
                Err(MZError::Buf) if r.bytes_written == 0 && eof => return Err(std::io::Error::other("the data ends early")),
                Err(MZError::Buf) => {}
                Err(_) => return Err(std::io::Error::other("the data isn't valid")),
            }
            if r.bytes_written > 0 {
                return Ok(r.bytes_written);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn roundtrip(method: Method) {
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8 ^ (i / 7919) as u8).collect();
        let mut w = Writer::new(Cursor::new(Vec::new()));
        let mut seen = 0;
        let (n, sha) = w.add("disk.vhdx", method, &mut &data[..], u64::MAX, &mut |d| seen = d).unwrap();
        assert_eq!(n, data.len() as u64);
        assert_eq!(seen, n);
        assert_eq!(sha, crate::wire::hex(&crate::wire::sha256(&data)));
        w.add("manifest.json", Method::Deflate, &mut &b"{}"[..], u64::MAX, &mut |_| {}).unwrap();
        let mut c = w.finish().unwrap();
        let list = entries(&mut c, 10).unwrap();
        assert_eq!(list.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["disk.vhdx", "manifest.json"]);
        assert_eq!(list[0].size, data.len() as u64);
        let mut back = Vec::new();
        open(&mut c, &list[0]).unwrap().read_to_end(&mut back).unwrap();
        assert!(back == data);
        let mut m = String::new();
        open(&mut c, &list[1]).unwrap().read_to_string(&mut m).unwrap();
        assert_eq!(m, "{}");
    }

    #[test]
    fn stored_and_deflated_entries_read_back() {
        roundtrip(Method::Store);
        roundtrip(Method::Deflate);
    }

    #[test]
    fn crc_matches_the_zip_polynomial() {
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xCBF4_3926);
        let long: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
        let bytewise = long.iter().fold(!0u32, |c, &b| CRC[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8));
        assert_eq!(crc32(0, &long), !bytewise);
        assert_eq!(crc32(crc32(0, &long[..333]), &long[333..]), !bytewise);
    }

    #[test]
    fn a_limit_stops_a_source_larger_than_it_says() {
        let mut w = Writer::new(Cursor::new(Vec::new()));
        assert!(w.add("d", Method::Store, &mut &[0u8; 100][..], 99, &mut |_| {}).is_err());
    }

    #[test]
    fn junk_is_not_an_archive() {
        assert!(entries(&mut Cursor::new(vec![0u8; 5000]), 10).is_err());
        assert!(entries(&mut Cursor::new(Vec::new()), 10).is_err());
    }
}
