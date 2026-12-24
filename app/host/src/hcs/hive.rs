//! A Windows registry hive file (regf) read and changed in this process. The hive comes from a disk a guest controls
//! (a machine's own, or one imported from a file), so it is never handed to the host's registry: loading it there
//! would make the kernel parse whatever the guest wrote. Here every offset and count is checked before use.
//!
//! A hive Windows didn't reconcile keeps its newest changes in its transaction logs (SYSTEM.LOG1/LOG2): they are
//! replayed first, the change is made in memory, and the hive is written back whole with its logs removed.

use std::cmp::Ordering;

const BASE: usize = 4096;
const HBIN: usize = 4096;
/// The largest hive this reads: a log entry may not grow it past this (the guest writes its logs).
const MAX_BINS: usize = 128 << 20;
/// The most subkeys one key's list may name (Windows' biggest keys hold thousands): an index list whose leaves are
/// all the same full leaf would otherwise name billions.
const MAX_SUBKEYS: usize = 1 << 20;
const LOG_HEADER: usize = 512;

pub enum Data<'a> {
    Dword(u32),
    String(&'a str),
    ExpandString(&'a str),
    Binary(&'a [u8]),
}

impl Data<'_> {
    fn kind(&self) -> u32 {
        match self {
            Data::String(_) => 1,
            Data::ExpandString(_) => 2,
            Data::Binary(_) => 3,
            Data::Dword(_) => 4,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        match self {
            Data::Dword(v) => v.to_le_bytes().to_vec(),
            Data::String(s) | Data::ExpandString(s) => s.encode_utf16().chain(Some(0)).flat_map(|c| c.to_le_bytes()).collect(),
            Data::Binary(b) => b.to_vec(),
        }
    }
}

pub struct Hive {
    data: Vec<u8>,
    /// Where the bin for cells added by this change starts in `data` (it is appended at the first one), so later steps
    /// read and change those cells like any other.
    new_bin: Option<usize>,
    bins_size: usize,
    /// Whether the logs had changes the hive file didn't (they are part of the hive now).
    pub replayed: usize,
}

fn rd16(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| format!("hive: read past the end at {at}"))
}

fn rd32(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| format!("hive: read past the end at {at}"))
}

fn rd64(b: &[u8], at: usize) -> Result<u64, String> {
    b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| format!("hive: read past the end at {at}"))
}

fn wr32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn checksum(base: &[u8]) -> u32 {
    let mut x = 0u32;
    for i in 0..127 {
        x ^= u32::from_le_bytes(base[i * 4..i * 4 + 4].try_into().unwrap());
    }
    match x {
        0 => 1,
        0xFFFF_FFFF => 0xFFFF_FFFE,
        v => v,
    }
}

/// Marvin32, the hash Windows puts in each transaction log entry.
fn marvin32(data: &[u8], seed: u64) -> u64 {
    fn block(p0: &mut u32, p1: &mut u32) {
        *p1 ^= *p0;
        *p0 = p0.rotate_left(20);
        *p0 = p0.wrapping_add(*p1);
        *p1 = p1.rotate_left(9);
        *p1 ^= *p0;
        *p0 = p0.rotate_left(27);
        *p0 = p0.wrapping_add(*p1);
        *p1 = p1.rotate_left(19);
    }
    let (mut p0, mut p1) = (seed as u32, (seed >> 32) as u32);
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        p0 = p0.wrapping_add(u32::from_le_bytes(c.try_into().unwrap()));
        block(&mut p0, &mut p1);
    }
    let r = chunks.remainder();
    let last = match r.len() {
        0 => 0x80,
        1 => 0x8000 | r[0] as u32,
        2 => 0x80_0000 | r[0] as u32 | (r[1] as u32) << 8,
        _ => 0x8000_0000 | r[0] as u32 | (r[1] as u32) << 8 | (r[2] as u32) << 16,
    };
    p0 = p0.wrapping_add(last);
    block(&mut p0, &mut p1);
    block(&mut p0, &mut p1);
    (p1 as u64) << 32 | p0 as u64
}

const MARVIN_SEED: u64 = 0x82EF_4D88_7A4E_55C5;

struct LogEntry {
    seq: u32,
    bins_size: usize,
    pages: Vec<(usize, Vec<u8>)>,
}

/// The valid entries of one log file, in order (reading stops at the first entry that isn't whole).
fn log_entries(log: &[u8]) -> Vec<LogEntry> {
    let mut out = Vec::new();
    if log.len() < LOG_HEADER || &log[0..4] != b"regf" {
        return out;
    }
    let mut at = LOG_HEADER;
    while at + 40 <= log.len() && &log[at..at + 4] == b"HvLE" {
        let parsed = (|| -> Result<LogEntry, String> {
            let size = rd32(log, at + 4)? as usize;
            if size < 40 || size % 512 != 0 || at + size > log.len() {
                return Err("size".into());
            }
            let e = &log[at..at + size];
            let seq = rd32(e, 12)?;
            let bins_size = rd32(e, 16)? as usize;
            let count = rd32(e, 20)? as usize;
            if marvin32(&e[0..32], MARVIN_SEED) != rd64(e, 32)? || marvin32(&e[40..], MARVIN_SEED) != rd64(e, 24)? {
                return Err("hash".into());
            }
            if bins_size % HBIN != 0 || bins_size > MAX_BINS || count > size / 8 {
                return Err("counts".into());
            }
            let mut refs = Vec::with_capacity(count);
            for i in 0..count {
                refs.push((rd32(e, 40 + i * 8)? as usize, rd32(e, 44 + i * 8)? as usize));
            }
            let mut data_at = 40 + count * 8;
            let mut pages = Vec::with_capacity(count);
            for (offset, len) in refs {
                if len % 512 != 0 || data_at + len > e.len() || offset + len > bins_size {
                    return Err("page".into());
                }
                pages.push((offset, e[data_at..data_at + len].to_vec()));
                data_at += len;
            }
            Ok(LogEntry { seq, bins_size, pages })
        })();
        let Ok(entry) = parsed else { break };
        at += rd32(log, at + 4).unwrap_or(0) as usize;
        out.push(entry);
    }
    out
}

impl Hive {
    /// Reads a hive file and replays its transaction logs (each may be missing or stale).
    pub fn open(primary: Vec<u8>, logs: &[Option<Vec<u8>>]) -> Result<Hive, String> {
        let mut data = primary;
        if data.len() < BASE + HBIN || &data[0..4] != b"regf" {
            return Err("not a registry hive".into());
        }
        if rd32(&data, 0x14)? != 1 || rd32(&data, 0x1C)? != 0 || rd32(&data, 0x20)? != 1 {
            return Err("an unexpected kind of registry hive".into());
        }
        if checksum(&data[..BASE]) != rd32(&data, 0x1FC)? {
            return Err("the hive's header is damaged".into());
        }
        let (seq1, seq2) = (rd32(&data, 4)?, rd32(&data, 8)?);
        let mut bins_size = rd32(&data, 0x28)? as usize;
        if bins_size % HBIN != 0 || BASE + bins_size > data.len() {
            return Err("the hive's size doesn't match its file".into());
        }
        data.truncate(BASE + bins_size);

        // A hive whose sequence numbers match is whole: Windows ignores later log entries then, and so does this.
        // A dirty one takes the entries from where its file stopped (its secondary sequence number), from both logs in
        // order (Windows switches logs), each log counted only when its entries start at the sequence its own header
        // names. The entries must follow one another from there; anything else is refused, never guessed.
        let dirty = seq1 != seq2;
        let mut entries: Vec<LogEntry> = Vec::new();
        let mut firsts: Vec<u32> = Vec::new();
        if dirty {
            for log in logs.iter().flatten() {
                let list = log_entries(log);
                let header_seq = rd32(log, 4).unwrap_or(0);
                if list.first().is_some_and(|e| e.seq == header_seq) {
                    firsts.push(header_seq);
                    entries.extend(list);
                }
            }
        }
        entries.sort_by_key(|e| e.seq);
        entries.dedup_by_key(|e| e.seq);
        // The entry the hive file stopped at when a log has it; otherwise the first log that starts after it.
        let start = if entries.iter().any(|e| e.seq == seq2) { seq2 } else { firsts.iter().copied().filter(|&s| s >= seq2).min().unwrap_or(u32::MAX) };
        let mut next = start;
        let mut replayed = 0;
        for e in entries.iter().filter(|e| e.seq >= start) {
            if e.seq != next {
                break;
            }
            if e.bins_size > bins_size {
                data.resize(BASE + e.bins_size, 0);
            } else {
                data.truncate(BASE + e.bins_size);
            }
            bins_size = e.bins_size;
            for (offset, page) in &e.pages {
                data[BASE + offset..BASE + offset + page.len()].copy_from_slice(page);
            }
            next = next.wrapping_add(1);
            replayed += 1;
        }
        if dirty && replayed == 0 {
            return Err("the hive wasn't saved whole and its logs don't have what is missing".into());
        }
        if replayed > 0 {
            wr32(&mut data, 4, next);
            wr32(&mut data, 8, next);
            wr32(&mut data, 0x28, bins_size as u32);
        }
        let hive = Hive { data, new_bin: None, bins_size, replayed };
        hive.nk(hive.root()?)?;
        Ok(hive)
    }

    fn root(&self) -> Result<u32, String> {
        rd32(&self.data, 0x24)
    }

    /// The data of an allocated cell (after its size field).
    fn cell(&self, off: u32) -> Result<&[u8], String> {
        let at = BASE + off as usize;
        let size = rd32(&self.data, at)? as i32;
        if size >= 0 || (size.unsigned_abs() as usize) < 8 || at + size.unsigned_abs() as usize > self.data.len() {
            return Err(format!("hive: bad cell at {off:#x}"));
        }
        Ok(&self.data[at + 4..at + size.unsigned_abs() as usize])
    }

    fn nk(&self, off: u32) -> Result<&[u8], String> {
        let c = self.cell(off)?;
        if c.len() < 0x4C || &c[0..2] != b"nk" {
            return Err(format!("hive: no key at {off:#x}"));
        }
        Ok(c)
    }

    fn key_name(&self, off: u32) -> Result<Vec<u16>, String> {
        let c = self.nk(off)?;
        let len = rd16(c, 0x48)? as usize;
        let name = c.get(0x4C..0x4C + len).ok_or("hive: key name past its cell")?;
        Ok(if rd16(c, 2)? & 0x20 != 0 {
            name.iter().map(|&b| b as u16).collect()
        } else {
            name.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect()
        })
    }

    /// The keys a subkey list names, ri lists unfolded (they hold only leaf lists).
    fn list(&self, off: u32, depth: u32) -> Result<Vec<u32>, String> {
        let c = self.cell(off)?;
        if c.len() < 4 {
            return Err("hive: short subkey list".into());
        }
        let count = rd16(c, 2)? as usize;
        let mut out = Vec::new();
        match &c[0..2] {
            b"lf" | b"lh" => {
                for i in 0..count {
                    out.push(rd32(c, 4 + i * 8)?);
                }
            }
            b"li" => {
                for i in 0..count {
                    out.push(rd32(c, 4 + i * 4)?);
                }
            }
            b"ri" if depth == 0 => {
                let mut leaves = std::collections::HashSet::new();
                for i in 0..count {
                    let leaf = rd32(c, 4 + i * 4)?;
                    if !leaves.insert(leaf) {
                        return Err(format!("hive: an index list at {off:#x} names one leaf twice"));
                    }
                    let keys = self.list(leaf, 1)?;
                    if out.len() + keys.len() > MAX_SUBKEYS {
                        return Err(format!("hive: too many subkeys under the list at {off:#x}"));
                    }
                    out.extend(keys);
                }
            }
            _ => return Err(format!("hive: unexpected subkey list at {off:#x}")),
        }
        Ok(out)
    }

    fn subkeys(&self, nk: u32) -> Result<Vec<u32>, String> {
        let c = self.nk(nk)?;
        if rd32(c, 0x14)? == 0 {
            return Ok(Vec::new());
        }
        self.list(rd32(c, 0x1C)?, 0)
    }

    fn child(&self, nk: u32, name: &str) -> Result<Option<u32>, String> {
        let want: Vec<u16> = name.encode_utf16().collect();
        for k in self.subkeys(nk)? {
            if compare(&self.key_name(k)?, &want) == Ordering::Equal {
                return Ok(Some(k));
            }
        }
        Ok(None)
    }

    fn path(&self, path: &str) -> Result<u32, String> {
        let mut cur = self.root()?;
        for part in path.split('\\').filter(|p| !p.is_empty()) {
            cur = self.child(cur, part)?.ok_or_else(|| format!("the hive has no {path}"))?;
        }
        Ok(cur)
    }

    fn value_offsets(&self, nk: u32) -> Result<Vec<u32>, String> {
        let c = self.nk(nk)?;
        let count = rd32(c, 0x24)? as usize;
        if count == 0 {
            return Ok(Vec::new());
        }
        let list = self.cell(rd32(c, 0x28)?)?;
        (0..count).map(|i| rd32(list, i * 4)).collect()
    }

    fn value_name(&self, vk: &[u8]) -> Result<Vec<u16>, String> {
        let len = rd16(vk, 2)? as usize;
        let name = vk.get(0x14..0x14 + len).ok_or("hive: value name past its cell")?;
        Ok(if rd16(vk, 0x10)? & 1 != 0 { name.iter().map(|&b| b as u16).collect() } else { name.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect() })
    }

    pub fn dword(&self, path: &str, name: &str) -> Result<Option<u32>, String> {
        let key = self.path(path)?;
        let want: Vec<u16> = name.encode_utf16().collect();
        for v in self.value_offsets(key)? {
            let vk = self.cell(v)?;
            if vk.len() < 0x14 || &vk[0..2] != b"vk" {
                return Err("hive: bad value".into());
            }
            if compare(&self.value_name(vk)?, &want) == Ordering::Equal && rd32(vk, 0x0C)? == 4 && rd32(vk, 4)? == 0x8000_0004 {
                return Ok(Some(rd32(vk, 8)?));
            }
        }
        Ok(None)
    }

    /// Strings of one value, for checks: REG_SZ / REG_EXPAND_SZ without the trailing NUL.
    pub fn string(&self, path: &str, name: &str) -> Result<Option<String>, String> {
        let key = self.path(path)?;
        let want: Vec<u16> = name.encode_utf16().collect();
        for v in self.value_offsets(key)? {
            let vk = self.cell(v)?;
            if compare(&self.value_name(vk)?, &want) != Ordering::Equal || !matches!(rd32(vk, 0x0C)?, 1 | 2) {
                continue;
            }
            let size = rd32(vk, 4)? as usize;
            if size & 0x8000_0000 != 0 {
                return Ok(None);
            }
            let data = self.cell(rd32(vk, 8)?)?.get(..size).ok_or("hive: value data past its cell")?;
            let w: Vec<u16> = data.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).take_while(|&c| c != 0).collect();
            return Ok(Some(String::from_utf16_lossy(&w)));
        }
        Ok(None)
    }

    /// The bytes of one REG_BINARY value; None when the key or value isn't there.
    pub fn binary(&self, path: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
        let Ok(key) = self.path(path) else { return Ok(None) };
        let want: Vec<u16> = name.encode_utf16().collect();
        for v in self.value_offsets(key)? {
            let vk = self.cell(v)?;
            if compare(&self.value_name(vk)?, &want) != Ordering::Equal || rd32(vk, 0x0C)? != 3 {
                continue;
            }
            let size = rd32(vk, 4)?;
            if size & 0x8000_0000 != 0 {
                let len = (size & 0x7FFF_FFFF) as usize;
                return Ok(Some(vk.get(8..8 + len.min(4)).ok_or("hive: bad inline value")?.to_vec()));
            }
            let data = self.cell(rd32(vk, 8)?)?.get(..size as usize).ok_or("hive: value data past its cell")?;
            return Ok(Some(data.to_vec()));
        }
        Ok(None)
    }

    /// Adds a cell to the new bin; returns its offset.
    fn alloc(&mut self, body: &[u8]) -> u32 {
        if self.new_bin.is_none() {
            let mut header = Vec::with_capacity(32);
            header.extend_from_slice(b"hbin");
            header.extend_from_slice(&(self.bins_size as u32).to_le_bytes());
            header.extend_from_slice(&[0u8; 24]);
            self.new_bin = Some(self.data.len());
            self.data.extend_from_slice(&header);
        }
        let size = (body.len() + 4).div_ceil(8) * 8;
        let off = (self.data.len() - BASE) as u32;
        self.data.extend_from_slice(&(-(size as i32)).to_le_bytes());
        self.data.extend_from_slice(body);
        self.data.resize(self.data.len() + size - 4 - body.len(), 0);
        off
    }

    /// Marks an allocated cell free; only a real allocated cell inside the hive (a guest's hive can name anything).
    fn free(&mut self, off: u32) {
        if self.cell(off).is_err() {
            return;
        }
        let at = BASE + off as usize;
        if let Ok(size) = rd32(&self.data, at) {
            wr32(&mut self.data, at, (size as i32).unsigned_abs());
        }
    }

    fn set32(&mut self, cell: u32, field: usize, v: u32) {
        wr32(&mut self.data, BASE + cell as usize + 4 + field, v);
    }

    fn new_value(&mut self, name: &str, data: &Data) -> u32 {
        let bytes = data.bytes();
        let (size, offset) = if bytes.len() <= 4 {
            let mut inline = [0u8; 4];
            inline[..bytes.len()].copy_from_slice(&bytes);
            (0x8000_0000 | bytes.len() as u32, u32::from_le_bytes(inline))
        } else {
            (bytes.len() as u32, self.alloc(&bytes))
        };
        let mut vk = Vec::with_capacity(0x14 + name.len());
        vk.extend_from_slice(b"vk");
        vk.extend_from_slice(&(name.len() as u16).to_le_bytes());
        vk.extend_from_slice(&size.to_le_bytes());
        vk.extend_from_slice(&offset.to_le_bytes());
        vk.extend_from_slice(&data.kind().to_le_bytes());
        vk.extend_from_slice(&1u16.to_le_bytes());
        vk.extend_from_slice(&0u16.to_le_bytes());
        vk.extend_from_slice(name.as_bytes());
        self.alloc(&vk)
    }

    /// Frees a key's values (their cells and data) and its value list.
    fn free_values(&mut self, nk: u32) -> Result<(), String> {
        let offsets = self.value_offsets(nk)?;
        for v in &offsets {
            let vk = self.cell(*v)?;
            if vk.len() >= 0x14 && rd32(vk, 4)? & 0x8000_0000 == 0 && rd32(vk, 4)? > 0 {
                let data = rd32(vk, 8)?;
                self.free(data);
            }
            self.free(*v);
        }
        if !offsets.is_empty() {
            let list = rd32(self.nk(nk)?, 0x28)?;
            self.free(list);
        }
        Ok(())
    }

    /// Gives `key` (an ASCII name) under `parent` exactly these values, creating the key when it isn't there. Its
    /// other values go.
    pub fn set_key(&mut self, parent: &str, key: &str, values: &[(&str, Data)]) -> Result<(), String> {
        if !key.is_ascii() || key.is_empty() || key.contains('\\') || values.iter().any(|(n, _)| !n.is_ascii()) {
            return Err("only plain ASCII names are written".into());
        }
        let parent_nk = self.path(parent)?;
        let value_cells: Vec<u32> = values.iter().map(|(n, d)| self.new_value(n, d)).collect();
        let list_body: Vec<u8> = value_cells.iter().flat_map(|v| v.to_le_bytes()).collect();
        let value_list = self.alloc(&list_body);
        let max_name = values.iter().map(|(n, _)| n.len() as u32 * 2).max().unwrap_or(0);
        let max_data = values.iter().map(|(_, d)| d.bytes().len() as u32).max().unwrap_or(0);

        if let Some(existing) = self.child(parent_nk, key)? {
            self.free_values(existing)?;
            self.set32(existing, 0x24, value_cells.len() as u32);
            self.set32(existing, 0x28, value_list);
            self.set32(existing, 0x3C, max_name);
            self.set32(existing, 0x40, max_data);
            return Ok(());
        }

        // The new key shares its parent's security descriptor.
        let security = rd32(self.nk(parent_nk)?, 0x2C)?;
        let sk = self.cell(security)?;
        if sk.len() < 0x14 || &sk[0..2] != b"sk" {
            return Err("hive: the parent key has no security cell".into());
        }
        let refs = rd32(sk, 0x0C)?;
        self.set32(security, 0x0C, refs.saturating_add(1));
        let mut nk = vec![0u8; 0x4C];
        nk[0..2].copy_from_slice(b"nk");
        nk[2..4].copy_from_slice(&0x20u16.to_le_bytes());
        nk[0x04..0x0C].copy_from_slice(&now_filetime().to_le_bytes());
        nk[0x10..0x14].copy_from_slice(&parent_nk.to_le_bytes());
        nk[0x1C..0x20].copy_from_slice(&u32::MAX.to_le_bytes());
        nk[0x20..0x24].copy_from_slice(&u32::MAX.to_le_bytes());
        nk[0x24..0x28].copy_from_slice(&(value_cells.len() as u32).to_le_bytes());
        nk[0x28..0x2C].copy_from_slice(&value_list.to_le_bytes());
        nk[0x2C..0x30].copy_from_slice(&security.to_le_bytes());
        nk[0x30..0x34].copy_from_slice(&u32::MAX.to_le_bytes());
        nk[0x3C..0x40].copy_from_slice(&max_name.to_le_bytes());
        nk[0x40..0x44].copy_from_slice(&max_data.to_le_bytes());
        nk[0x48..0x4A].copy_from_slice(&(key.len() as u16).to_le_bytes());
        nk.extend_from_slice(key.as_bytes());
        let new_nk = self.alloc(&nk);
        self.insert_subkey(parent_nk, new_nk, key)?;
        let p = self.nk(parent_nk)?;
        let (count, max_len) = (rd32(p, 0x14)?, rd32(p, 0x34)?);
        self.set32(parent_nk, 0x14, count.saturating_add(1));
        let longest = (max_len & 0xFFFF).max(key.len() as u32 * 2);
        self.set32(parent_nk, 0x34, (max_len & !0xFFFF) | longest);
        Ok(())
    }

    /// Sets one value of the existing key at `path` (`Some`) or removes it (`None`); the key's other values stay.
    /// Returns whether anything changed.
    pub fn set_value(&mut self, path: &str, name: &str, data: Option<Data>) -> Result<bool, String> {
        if !name.is_ascii() || name.is_empty() {
            return Err("only plain ASCII names are written".into());
        }
        let nk = self.path(path)?;
        let want: Vec<u16> = name.encode_utf16().collect();
        let mut offsets = self.value_offsets(nk)?;
        let mut found = None;
        for (i, v) in offsets.iter().enumerate() {
            let vk = self.cell(*v)?;
            if vk.len() < 0x14 || &vk[0..2] != b"vk" {
                return Err("hive: bad value".into());
            }
            if compare(&self.value_name(vk)?, &want) == Ordering::Equal {
                found = Some(i);
                break;
            }
        }
        if let (Some(i), Some(d)) = (found, data.as_ref()) {
            let vk = self.cell(offsets[i])?;
            let size = rd32(vk, 4)?;
            if rd32(vk, 0x0C)? == d.kind() && size & 0x8000_0000 != 0 && d.bytes().len() <= 4 {
                let mut inline = [0u8; 4];
                inline[..d.bytes().len()].copy_from_slice(&d.bytes());
                if size & 0x7FFF_FFFF == d.bytes().len() as u32 && rd32(vk, 8)? == u32::from_le_bytes(inline) {
                    return Ok(false);
                }
            }
        }
        if found.is_none() && data.is_none() {
            return Ok(false);
        }
        let old_list = (!offsets.is_empty()).then(|| rd32(self.nk(nk).ok()?, 0x28).ok()).flatten();
        if let Some(i) = found {
            let old = offsets.remove(i);
            let vk = self.cell(old)?;
            let size = rd32(vk, 4)?;
            if size & 0x8000_0000 == 0 && size > 0 {
                let d = rd32(vk, 8)?;
                self.free(d);
            }
            self.free(old);
        }
        if let Some(d) = &data {
            let cell = self.new_value(name, d);
            let c = self.nk(nk)?;
            let (max_name, max_data) = (rd32(c, 0x3C)?, rd32(c, 0x40)?);
            self.set32(nk, 0x3C, max_name.max(name.len() as u32 * 2));
            self.set32(nk, 0x40, max_data.max(d.bytes().len() as u32));
            offsets.push(cell);
        }
        let list = if offsets.is_empty() { u32::MAX } else { self.alloc(&offsets.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()) };
        if let Some(l) = old_list {
            self.free(l);
        }
        self.set32(nk, 0x24, offsets.len() as u32);
        self.set32(nk, 0x28, list);
        Ok(true)
    }

    /// Puts `new_nk` into `parent`'s subkey list at its sorted place (Windows finds keys by binary search).
    fn insert_subkey(&mut self, parent: u32, new_nk: u32, name: &str) -> Result<(), String> {
        let want: Vec<u16> = name.encode_utf16().collect();
        if rd32(self.nk(parent)?, 0x14)? == 0 {
            let list = self.leaf(b"lh", &[(new_nk, want.clone())]);
            self.set32(parent, 0x1C, list);
            return Ok(());
        }
        let list = rd32(self.nk(parent)?, 0x1C)?;
        let c = self.cell(list)?;
        let kind: [u8; 2] = c[0..2].try_into().unwrap();
        if &kind == b"ri" {
            let count = rd16(c, 2)? as usize;
            let subs: Vec<u32> = (0..count).map(|i| rd32(c, 4 + i * 4)).collect::<Result<_, _>>()?;
            // The first leaf whose last key sorts after the new one, or the last leaf.
            let mut chosen = count.checked_sub(1).ok_or("hive: empty index list")?;
            for (i, s) in subs.iter().enumerate() {
                let keys = self.list(*s, 1)?;
                if let Some(last) = keys.last() {
                    if compare(&want, &self.key_name(*last)?) == Ordering::Less {
                        chosen = i;
                        break;
                    }
                }
            }
            let new_leaf = self.grown_leaf(subs[chosen], new_nk, &want)?;
            wr32(&mut self.data, BASE + list as usize + 4 + 4 + chosen * 4, new_leaf);
            self.free(subs[chosen]);
        } else {
            let new_list = self.grown_leaf(list, new_nk, &want)?;
            self.set32(parent, 0x1C, new_list);
            self.free(list);
        }
        Ok(())
    }

    /// A copy of a leaf list (lf, lh or li) with one more key at its sorted place.
    fn grown_leaf(&mut self, leaf: u32, new_nk: u32, want: &[u16]) -> Result<u32, String> {
        let kind: [u8; 2] = self.cell(leaf)?[0..2].try_into().unwrap();
        let mut keys: Vec<(u32, Vec<u16>)> = self.list(leaf, 1)?.into_iter().map(|k| self.key_name(k).map(|n| (k, n))).collect::<Result<_, _>>()?;
        let at = keys.iter().position(|(_, n)| compare(want, n) == Ordering::Less).unwrap_or(keys.len());
        keys.insert(at, (new_nk, want.to_vec()));
        Ok(self.leaf(&kind, &keys))
    }

    fn leaf(&mut self, kind: &[u8; 2], keys: &[(u32, Vec<u16>)]) -> u32 {
        let mut body = Vec::with_capacity(4 + keys.len() * 8);
        body.extend_from_slice(kind);
        body.extend_from_slice(&(keys.len() as u16).to_le_bytes());
        for (off, name) in keys {
            body.extend_from_slice(&off.to_le_bytes());
            match kind {
                b"lh" => body.extend_from_slice(&name.iter().fold(0u32, |h, &c| h.wrapping_mul(37).wrapping_add(upcase(c) as u32)).to_le_bytes()),
                b"lf" => {
                    let mut hint = [0u8; 4];
                    for (i, c) in name.iter().take(4).enumerate() {
                        hint[i] = *c as u8;
                    }
                    body.extend_from_slice(&hint);
                }
                _ => {}
            }
        }
        self.alloc(&body)
    }

    /// The whole hive file: the new bin appended, the header's size, sequence numbers and checksum updated.
    pub fn into_bytes(mut self) -> Vec<u8> {
        if let Some(start) = self.new_bin {
            let used = self.data.len() - start;
            let total = used.div_ceil(HBIN) * HBIN;
            wr32(&mut self.data, start + 8, total as u32);
            self.data[start + 20..start + 28].copy_from_slice(&now_filetime().to_le_bytes());
            let rest = total - used;
            if rest > 0 {
                self.data.extend_from_slice(&(rest as i32).to_le_bytes());
                self.data.resize(start + total, 0);
            }
            self.bins_size += total;
        }
        let seq = rd32(&self.data, 4).unwrap_or(0).max(rd32(&self.data, 8).unwrap_or(0)).wrapping_add(1);
        wr32(&mut self.data, 4, seq);
        wr32(&mut self.data, 8, seq);
        self.data[0x0C..0x14].copy_from_slice(&now_filetime().to_le_bytes());
        wr32(&mut self.data, 0x28, self.bins_size as u32);
        let sum = checksum(&self.data[..BASE]);
        wr32(&mut self.data, 0x1FC, sum);
        self.data
    }
}

fn upcase(c: u16) -> u16 {
    match char::from_u32(c as u32) {
        Some(ch) => {
            let mut up = ch.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) if (u as u32) <= 0xFFFF => u as u16,
                _ => c,
            }
        }
        None => c,
    }
}

/// Key names compare as Windows does: without case.
fn compare(a: &[u16], b: &[u16]) -> Ordering {
    a.iter().map(|&c| upcase(c)).cmp(b.iter().map(|&c| upcase(c)))
}

fn now_filetime() -> u64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() / 100).unwrap_or(0) as u64;
    unix + 116_444_736_000_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    // The hash itself is checked against real logs Windows wrote (live::hive_real_system_hive_opens).
    #[test]
    fn marvin32_depends_on_every_byte_and_the_length() {
        let a = marvin32(b"abcdefg", MARVIN_SEED);
        assert_ne!(a, marvin32(b"abcdefh", MARVIN_SEED));
        assert_ne!(a, marvin32(b"abcdef", MARVIN_SEED));
        assert_ne!(marvin32(b"", MARVIN_SEED), marvin32(b"\0", MARVIN_SEED));
    }

    #[test]
    fn names_compare_without_case() {
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(compare(&w("GpuVMAgent"), &w("gpuvmagent")), Ordering::Equal);
        assert_eq!(compare(&w("gpio"), &w("GpuVMAgent")), Ordering::Less);
        assert_eq!(compare(&w("HDAudBus"), &w("GpuVMAgent")), Ordering::Greater);
    }

    // A hive as Windows saves one: a root key with its security cell in one bin.
    fn synthetic_hive() -> Vec<u8> {
        let mut d = vec![0u8; BASE + HBIN];
        d[0..4].copy_from_slice(b"regf");
        for (at, v) in [(4, 1u32), (8, 1), (0x14, 1), (0x18, 5), (0x1C, 0), (0x20, 1), (0x24, 0x40), (0x28, HBIN as u32)] {
            wr32(&mut d, at, v);
        }
        d[BASE..BASE + 4].copy_from_slice(b"hbin");
        wr32(&mut d, BASE + 8, HBIN as u32);
        let cell = |d: &mut Vec<u8>, off: usize, size: usize, body: &[u8]| {
            wr32(d, BASE + off, (-(size as i32)) as u32);
            d[BASE + off + 4..BASE + off + 4 + body.len()].copy_from_slice(body);
        };
        let mut sk = vec![0u8; 0x18];
        sk[0..2].copy_from_slice(b"sk");
        sk[4..8].copy_from_slice(&0x20u32.to_le_bytes());
        sk[8..12].copy_from_slice(&0x20u32.to_le_bytes());
        sk[0x0C..0x10].copy_from_slice(&1u32.to_le_bytes());
        sk[0x10..0x14].copy_from_slice(&4u32.to_le_bytes());
        cell(&mut d, 0x20, 0x20, &sk);
        let mut nk = vec![0u8; 0x4C + 4];
        nk[0..2].copy_from_slice(b"nk");
        nk[2..4].copy_from_slice(&0x2Cu16.to_le_bytes());
        nk[0x1C..0x20].copy_from_slice(&u32::MAX.to_le_bytes());
        nk[0x20..0x24].copy_from_slice(&u32::MAX.to_le_bytes());
        nk[0x28..0x2C].copy_from_slice(&u32::MAX.to_le_bytes());
        nk[0x2C..0x30].copy_from_slice(&0x20u32.to_le_bytes());
        nk[0x30..0x34].copy_from_slice(&u32::MAX.to_le_bytes());
        nk[0x48..0x4A].copy_from_slice(&4u16.to_le_bytes());
        nk[0x4C..0x50].copy_from_slice(b"ROOT");
        cell(&mut d, 0x40, 0x58, &nk);
        let free_at = 0x40 + 0x58;
        wr32(&mut d, BASE + free_at, (HBIN - free_at) as u32);
        let sum = checksum(&d[..BASE]);
        wr32(&mut d, 0x1FC, sum);
        d
    }

    // Every bin starts where the one before ended and its cells fill it exactly, as Windows checks at load.
    fn assert_bins_whole(d: &[u8]) {
        let bins = rd32(d, 0x28).unwrap() as usize;
        assert_eq!(d.len(), BASE + bins);
        let mut at = 0;
        while at < bins {
            assert_eq!(&d[BASE + at..BASE + at + 4], b"hbin", "bin at {at:#x}");
            assert_eq!(rd32(d, BASE + at + 4).unwrap() as usize, at);
            let size = rd32(d, BASE + at + 8).unwrap() as usize;
            assert!(size >= HBIN && size % HBIN == 0, "bin size {size:#x}");
            let mut c = at + 32;
            while c < at + size {
                let cs = (rd32(d, BASE + c).unwrap() as i32).unsigned_abs() as usize;
                assert!(cs >= 8 && cs % 8 == 0, "cell at {c:#x} of {cs:#x}");
                c += cs;
            }
            assert_eq!(c, at + size, "cells fill the bin at {at:#x}");
            at += size;
        }
        assert_eq!(checksum(&d[..BASE]), rd32(d, 0x1FC).unwrap());
    }

    #[test]
    fn two_keys_set_in_a_new_bin_survive_into_bytes() {
        let mut h = Hive::open(synthetic_hive(), &[]).unwrap();
        h.set_key("", "Objects", &[("Description", Data::String("boot store"))]).unwrap();
        h.set_key("Objects", "Elements", &[("Element", Data::Binary(&[0])), ("Policy", Data::Binary(&1u64.to_le_bytes()))]).unwrap();
        let bytes = h.into_bytes();
        assert_bins_whole(&bytes);
        let again = Hive::open(bytes, &[]).unwrap();
        assert_eq!(again.string("Objects", "Description").unwrap().as_deref(), Some("boot store"));
        assert_eq!(again.binary(r"Objects\Elements", "Element").unwrap(), Some(vec![0]));
        assert_eq!(again.binary(r"Objects\Elements", "Policy").unwrap(), Some(1u64.to_le_bytes().to_vec()));

        // A second change adds another bin: an existing key's values are replaced and a sibling is sorted in.
        let mut twice = again;
        twice.set_key("Objects", "Elements", &[("Element", Data::Dword(7))]).unwrap();
        twice.set_key("Objects", "Alpha", &[("Big", Data::Binary(&[9u8; 5000]))]).unwrap();
        let bytes = twice.into_bytes();
        assert_bins_whole(&bytes);
        let last = Hive::open(bytes, &[]).unwrap();
        assert_eq!(last.dword(r"Objects\Elements", "Element").unwrap(), Some(7));
        assert_eq!(last.binary(r"Objects\Elements", "Policy").unwrap(), None, "values not named go");
        assert_eq!(last.binary(r"Objects\Alpha", "Big").unwrap().map(|v| v.len()), Some(5000));
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let names: Vec<Vec<u16>> = last.subkeys(last.path("Objects").unwrap()).unwrap().into_iter().map(|k| last.key_name(k).unwrap()).collect();
        assert_eq!(names, vec![w("Alpha"), w("Elements")], "subkeys stay sorted");
    }

    #[test]
    fn one_value_changes_and_goes_while_the_others_stay() {
        let mut h = Hive::open(synthetic_hive(), &[]).unwrap();
        h.set_key("", "GraphicsDrivers", &[("TdrDelay", Data::Dword(8)), ("Name", Data::String("keep me"))]).unwrap();
        assert!(h.set_value("GraphicsDrivers", "GpuVirtualizationFlags", Some(Data::Dword(0))).unwrap());
        assert!(!h.set_value("GraphicsDrivers", "GpuVirtualizationFlags", Some(Data::Dword(0))).unwrap(), "the same value is no change");
        let bytes = h.into_bytes();
        assert_bins_whole(&bytes);
        let mut again = Hive::open(bytes, &[]).unwrap();
        assert_eq!(again.dword("GraphicsDrivers", "GpuVirtualizationFlags").unwrap(), Some(0));
        assert_eq!(again.dword("GraphicsDrivers", "TdrDelay").unwrap(), Some(8));
        assert_eq!(again.string("GraphicsDrivers", "Name").unwrap().as_deref(), Some("keep me"));

        assert!(again.set_value("GraphicsDrivers", "GpuVirtualizationFlags", Some(Data::Dword(3))).unwrap());
        assert!(again.set_value("GraphicsDrivers", "TdrDelay", None).unwrap());
        assert!(!again.set_value("GraphicsDrivers", "Missing", None).unwrap());
        let bytes = again.into_bytes();
        assert_bins_whole(&bytes);
        let mut last = Hive::open(bytes, &[]).unwrap();
        assert_eq!(last.dword("GraphicsDrivers", "GpuVirtualizationFlags").unwrap(), Some(3));
        assert_eq!(last.dword("GraphicsDrivers", "TdrDelay").unwrap(), None);
        assert_eq!(last.string("GraphicsDrivers", "Name").unwrap().as_deref(), Some("keep me"));

        assert!(last.set_value("GraphicsDrivers", "GpuVirtualizationFlags", None).unwrap());
        assert!(last.set_value("GraphicsDrivers", "Name", None).unwrap());
        let bytes = last.into_bytes();
        assert_bins_whole(&bytes);
        let empty = Hive::open(bytes, &[]).unwrap();
        assert_eq!(empty.value_offsets(empty.path("GraphicsDrivers").unwrap()).unwrap().len(), 0);
        assert!(Hive::open(synthetic_hive(), &[]).unwrap().set_value("Nowhere", "X", Some(Data::Dword(1))).is_err());
    }

    // The root key gets a subkey list made of `leaves` leaf lists of `per_leaf` keys each (all naming the root itself),
    // under one index list; `same` makes every index entry the same leaf.
    fn hive_with_index(leaves: usize, per_leaf: usize, same: bool) -> Hive {
        let mut h = Hive::open(synthetic_hive(), &[]).unwrap();
        let root = h.root().unwrap();
        let mut leaf = Vec::with_capacity(4 + per_leaf * 8);
        leaf.extend_from_slice(b"lf");
        leaf.extend_from_slice(&(per_leaf as u16).to_le_bytes());
        for _ in 0..per_leaf {
            leaf.extend_from_slice(&root.to_le_bytes());
            leaf.extend_from_slice(b"ROOT");
        }
        let first = h.alloc(&leaf);
        let offsets: Vec<u32> = (0..leaves).map(|i| if same || i == 0 { first } else { h.alloc(&leaf) }).collect();
        let mut ri = Vec::new();
        ri.extend_from_slice(b"ri");
        ri.extend_from_slice(&(leaves as u16).to_le_bytes());
        for o in &offsets {
            ri.extend_from_slice(&o.to_le_bytes());
        }
        let list = h.alloc(&ri);
        h.set32(root, 0x14, (leaves * per_leaf) as u32);
        h.set32(root, 0x1C, list);
        h
    }

    #[test]
    fn index_lists_cant_multiply_keys_into_billions() {
        let fine = hive_with_index(3, 10, false);
        assert_eq!(fine.subkeys(fine.root().unwrap()).unwrap().len(), 30);
        // 65535 entries naming one 65535-key leaf would be 4.3e9 offsets: refused at the first repeat.
        let repeated = hive_with_index(65535, 65535, true);
        assert!(repeated.subkeys(repeated.root().unwrap()).unwrap_err().contains("twice"));
        let many = hive_with_index(17, 65535, false);
        assert!(many.subkeys(many.root().unwrap()).unwrap_err().contains("too many subkeys"));
        assert!(many.child(many.root().unwrap(), "x").is_err(), "lookups fail instead of eating memory");
    }

    #[test]
    fn garbage_is_refused_without_panicking() {
        assert!(Hive::open(vec![0u8; 100], &[]).is_err());
        let mut fake = vec![0u8; BASE + HBIN];
        fake[0..4].copy_from_slice(b"regf");
        assert!(Hive::open(fake.clone(), &[]).is_err());
        let mut seed = 0x1234_5678u32;
        for _ in 0..200 {
            let mut f = fake.clone();
            for b in f.iter_mut().skip(4) {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                *b = (seed >> 16) as u8;
            }
            let _ = Hive::open(f, &[Some(vec![1u8; 2048])]);
        }
    }
}

#[cfg(test)]
mod live {
    use super::*;

    fn reg(args: &[&str]) -> bool {
        std::process::Command::new("reg.exe").args(args).output().map(|o| o.status.success()).unwrap_or(false)
    }

    // Needs an elevated shell (reg save / reg load); run with `cargo test -- --ignored hive`.
    // A hive saved by Windows gets a key with ~300 siblings (as Services has), and Windows' own registry then reads it.
    #[test]
    #[ignore]
    fn hive_key_written_here_is_read_by_windows() {
        let tag = format!("GpuVMHiveTest{}", std::process::id());
        let src = format!(r"HKCU\Software\{tag}");
        assert!(reg(&["add", &format!(r"{src}\Services"), "/f"]));
        for i in 0..300 {
            assert!(reg(&["add", &format!(r"{src}\Services\svc{i:03}"), "/f"]));
        }
        let dir = std::path::PathBuf::from(r"C:\ProgramData\GpuVM").join(&tag);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hive");
        assert!(reg(&["save", &src, &file.to_string_lossy(), "/y"]));
        assert!(reg(&["delete", &src, "/f"]));
        let mut hive = Hive::open(std::fs::read(&file).unwrap(), &[]).unwrap();
        hive.set_key("Services", "GpuVMAgent", &[
            ("Type", Data::Dword(0x10)),
            ("Start", Data::Dword(2)),
            ("ImagePath", Data::ExpandString(r#""C:\Program Files\GpuVM Agent\gpuvm-agent.exe" service"#)),
            ("FailureActions", Data::Binary(&super::super::offline::failure_actions())),
        ]).unwrap();
        let bytes = hive.into_bytes();
        let again = Hive::open(bytes.clone(), &[]).unwrap();
        assert_eq!(again.dword(r"Services\GpuVMAgent", "Start").unwrap(), Some(2));
        // Written a second time: the values are replaced, the key isn't added twice.
        let mut twice = Hive::open(bytes, &[]).unwrap();
        twice.set_key("Services", "GpuVMAgent", &[("Start", Data::Dword(3)), ("ImagePath", Data::ExpandString("x.exe"))]).unwrap();
        twice.set_value(r"Services\GpuVMAgent", "Extra", Some(Data::Dword(5))).unwrap();
        std::fs::write(&file, twice.into_bytes()).unwrap();
        let mount = format!(r"HKLM\{tag}");
        assert!(reg(&["load", &mount, &file.to_string_lossy()]), "reg load; run it from PowerShell: under Git Bash Windows refuses it");
        let found = std::process::Command::new("reg.exe").args(["query", &format!(r"{mount}\Services\GpuVMAgent")]).output().unwrap();
        let text = String::from_utf8_lossy(&found.stdout).to_string();
        let neighbors = std::process::Command::new("reg.exe").args(["query", &format!(r"{mount}\Services\svc150")]).output().unwrap().status.success();
        reg(&["unload", &mount]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("0x3") && text.contains("x.exe") && text.contains("Extra") && !text.contains("FailureActions"), "{text}");
        assert!(neighbors, "the other keys are still found");
    }

    // GPUVM_TEST_HIVE = a SYSTEM hive copied (with its .LOG1/.LOG2) from a machine that was shut down.
    #[test]
    #[ignore]
    fn hive_real_system_hive_opens() {
        let Ok(path) = std::env::var("GPUVM_TEST_HIVE") else { panic!("set GPUVM_TEST_HIVE") };
        let log = |ext: &str| std::fs::read(format!("{path}.{ext}")).ok();
        let hive = Hive::open(std::fs::read(&path).unwrap(), &[log("LOG1"), log("LOG2")]).unwrap();
        let current = hive.dword("Select", "Current").unwrap().expect("Select\\Current");
        assert!(hive.string(&format!(r"ControlSet{current:03}\Services\EventLog"), "ImagePath").unwrap().is_some());
        eprintln!("replayed {} log entries; control set {current}", hive.replayed);
    }
}
