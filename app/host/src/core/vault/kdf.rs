//! From the person's password to the BitLocker passphrase, and the header file that holds what the derivation needs
//! (never the password, the key or anything that checks a guess).

use serde_json::{json, Value};
use zeroize::Zeroizing;

pub const HEADER_FORMAT: &str = "gpuvm-vault";
pub const HEADER_VERSION: u64 = 1;
pub const ENCODING: &str = "gv1-hex";
const SALT_LEN: usize = 16;
const KEY_LEN: usize = 32;
pub const MAX_PASSWORD_BYTES: usize = 1024;

/// Argon2id costs, stored per vault so they can grow later. The defaults (256 MiB, 16 passes, 4 lanes) aim at about
/// 1 s with 4 threads on an i5-12400 (8 passes took 0.5-0.6 s under a light load; labs/083).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl KdfParams {
    pub const DEFAULT: KdfParams = KdfParams { memory_kib: 256 * 1024, iterations: 16, parallelism: 4 };

    // Bounds a header must stay within: a damaged or planted header can't make an unlock take minutes or gigabytes.
    fn valid(&self) -> bool {
        (64 * 1024..=2 * 1024 * 1024).contains(&self.memory_kib) && (1..=64).contains(&self.iterations) && (1..=16).contains(&self.parallelism)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    pub params: KdfParams,
    pub salt: [u8; SALT_LEN],
}

impl Header {
    pub fn new() -> Header {
        Header { params: KdfParams::DEFAULT, salt: crate::wire::random() }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "format": HEADER_FORMAT,
            "version": HEADER_VERSION,
            "kdf": { "name": "argon2id", "version": 19, "memoryKiB": self.params.memory_kib, "iterations": self.params.iterations, "parallelism": self.params.parallelism, "salt": hex(&self.salt) },
            "encoding": ENCODING,
        })
    }

    pub fn from_json(v: &Value) -> Result<Header, String> {
        if v["format"].as_str() != Some(HEADER_FORMAT) {
            return Err("not a GpuVM vault header".into());
        }
        match v["version"].as_u64() {
            Some(HEADER_VERSION) => {}
            Some(n) => return Err(format!("vault header version {n} is newer than this GpuVM")),
            None => return Err("vault header without a version".into()),
        }
        if v["encoding"].as_str() != Some(ENCODING) {
            return Err("unknown passphrase encoding".into());
        }
        let k = &v["kdf"];
        if k["name"].as_str() != Some("argon2id") || k["version"].as_u64() != Some(19) {
            return Err("unknown key derivation".into());
        }
        let n = |key: &str| k[key].as_u64().filter(|&x| x <= u32::MAX as u64).map(|x| x as u32).ok_or_else(|| format!("vault header: bad {key}"));
        let params = KdfParams { memory_kib: n("memoryKiB")?, iterations: n("iterations")?, parallelism: n("parallelism")? };
        if !params.valid() {
            return Err("vault header: key derivation costs out of range".into());
        }
        let salt = unhex(k["salt"].as_str().unwrap_or_default()).filter(|s| s.len() == SALT_LEN).ok_or("vault header: bad salt")?;
        Ok(Header { params, salt: salt.try_into().unwrap() })
    }

    pub fn parse(bytes: &[u8]) -> Result<Header, String> {
        if bytes.len() > 4096 {
            return Err("vault header too large".into());
        }
        let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("vault header: {e}"))?;
        Header::from_json(&v)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(&self.to_json()).unwrap()
    }
}

/// Argon2id(password, salt) as the BitLocker passphrase.
pub fn passphrase(password: &str, header: &Header) -> Result<Zeroizing<String>, String> {
    use argon2::{Algorithm, Argon2, Params, Version};
    if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
        return Err("The password must have between 1 and 1024 bytes.".into());
    }
    let p = header.params;
    let params = Params::new(p.memory_kib, p.iterations, p.parallelism, Some(KEY_LEN)).map_err(|e| format!("key derivation: {e}"))?;
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(password.as_bytes(), &header.salt, key.as_mut()).map_err(|e| format!("key derivation: {e}"))?;
    Ok(encode(&key))
}

/// "Gv1-" and 64 hex digits (68 characters): within BitLocker's 8-256 and always upper, lower, digit and symbol, so a
/// password-complexity policy never refuses it.
pub fn encode(key: &[u8; KEY_LEN]) -> Zeroizing<String> {
    let mut s = Zeroizing::new(String::with_capacity(4 + 2 * KEY_LEN));
    s.push_str("Gv1-");
    for b in key {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((b & 15) as u32, 16).unwrap());
    }
    s
}

/// A recovery key as the person typed it (spaces or dashes anywhere) in BitLocker's form: eight dash-separated
/// blocks of six digits, each a multiple of 11 below 720896. None when it can't be one.
pub fn normalize_recovery_key(text: &str) -> Option<Zeroizing<String>> {
    let digits: Zeroizing<String> = Zeroizing::new(text.chars().filter(|c| !c.is_whitespace() && *c != '-').collect());
    if digits.len() != 48 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut out = Zeroizing::new(String::with_capacity(55));
    for (i, block) in digits.as_bytes().chunks(6).enumerate() {
        let n: u32 = std::str::from_utf8(block).ok()?.parse().ok()?;
        if !n.is_multiple_of(11) || n / 11 >= 65536 {
            return None;
        }
        if i > 0 {
            out.push('-');
        }
        out.push_str(std::str::from_utf8(block).ok()?);
    }
    Some(out)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) ||!s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cheap() -> Header {
        Header { params: KdfParams { memory_kib: 64 * 1024, iterations: 1, parallelism: 1 }, salt: [7; 16] }
    }

    #[test]
    fn argon2id_matches_the_rfc_9106_vector() {
        use argon2::{Algorithm, Argon2, AssociatedData, ParamsBuilder, Version};
        let params = ParamsBuilder::new().m_cost(32).t_cost(3).p_cost(4).output_len(32).data(AssociatedData::new(&[4u8; 12]).unwrap()).build().unwrap();
        let a = Argon2::new_with_secret(&[3u8; 8], Algorithm::Argon2id, Version::V0x13, params).unwrap();
        let mut out = [0u8; 32];
        a.hash_password_into(&[1u8; 32], &[2u8; 16], &mut out).unwrap();
        assert_eq!(hex(&out), "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659");
    }

    #[test]
    fn passphrase_is_stable_and_depends_on_password_and_salt() {
        let h = cheap();
        let a = passphrase("correct horse", &h).unwrap();
        assert_eq!(*a, *passphrase("correct horse", &h).unwrap());
        assert_ne!(*a, *passphrase("correct horsf", &h).unwrap());
        let other = Header { salt: [8; 16], ..h.clone() };
        assert_ne!(*a, *passphrase("correct horse", &other).unwrap());
        assert!(passphrase("", &h).is_err());
        assert!(passphrase(&"x".repeat(1025), &h).is_err());
    }

    #[test]
    fn passphrase_fits_bitlocker_and_any_complexity_policy() {
        let s = encode(&[0u8; 32]);
        assert_eq!(s.len(), 68);
        assert!((8..=256).contains(&s.len()));
        assert!(s.starts_with("Gv1-"));
        assert!(s.chars().any(|c| c.is_ascii_uppercase()) && s.chars().any(|c| c.is_ascii_lowercase()) && s.chars().any(|c| c.is_ascii_digit()) && s.contains('-'));
        let mut k = [0u8; 32];
        k[0] = 0xab;
        k[31] = 0x0f;
        let e = encode(&k);
        assert!(e.starts_with("Gv1-ab00") && e.ends_with("0f"));
    }

    #[test]
    fn header_round_trips() {
        let h = Header::new();
        assert_eq!(h.params, KdfParams::DEFAULT);
        assert_eq!(Header::parse(&h.to_bytes()).unwrap(), h);
        assert_ne!(Header::new().salt, h.salt);
    }

    #[test]
    fn malformed_headers_are_refused() {
        let good = cheap().to_json();
        let with = |f: &dyn Fn(&mut Value)| {
            let mut v = good.clone();
            f(&mut v);
            Header::from_json(&v)
        };
        assert!(with(&|_| {}).is_ok());
        assert!(with(&|v| v["format"] = json!("other")).is_err());
        assert!(with(&|v| v["version"] = json!(2)).unwrap_err().contains("newer"));
        assert!(with(&|v| { v.as_object_mut().unwrap().remove("version"); }).is_err());
        assert!(with(&|v| v["encoding"] = json!("raw")).is_err());
        assert!(with(&|v| v["kdf"]["name"] = json!("argon2i")).is_err());
        assert!(with(&|v| v["kdf"]["version"] = json!(16)).is_err());
        assert!(with(&|v| v["kdf"]["salt"] = json!("00")).is_err());
        assert!(with(&|v| v["kdf"]["salt"] = json!("zz".repeat(16))).is_err());
        assert!(with(&|v| v["kdf"]["memoryKiB"] = json!(8)).is_err());
        assert!(with(&|v| v["kdf"]["memoryKiB"] = json!(64u64 << 30)).is_err());
        assert!(with(&|v| v["kdf"]["iterations"] = json!(0)).is_err());
        assert!(with(&|v| v["kdf"]["iterations"] = json!(1000)).is_err());
        assert!(with(&|v| v["kdf"]["parallelism"] = json!(64)).is_err());
        assert!(with(&|v| v["kdf"]["parallelism"] = json!("4")).is_err());
        assert!(Header::parse(b"not json").is_err());
        assert!(Header::parse(&vec![b' '; 5000]).is_err());
    }

    #[test]
    fn recovery_keys_are_normalized_and_checked() {
        let key = "000011-000022-000033-000044-000055-000066-000077-720885";
        assert_eq!(normalize_recovery_key(key).unwrap().as_str(), key);
        let spaced = key.replace('-', " ");
        assert_eq!(normalize_recovery_key(&spaced).unwrap().as_str(), key);
        assert_eq!(normalize_recovery_key(&key.replace('-', "")).unwrap().as_str(), key);
        assert!(normalize_recovery_key(&key.replace("000011", "000012")).is_none());
        assert!(normalize_recovery_key(&key.replace("720885", "720896")).is_none());
        assert!(normalize_recovery_key(&key[..48]).is_none());
        assert!(normalize_recovery_key(&key.replace('0', "a")).is_none());
        assert!(normalize_recovery_key("").is_none());
    }

    // The cost of the default parameters on this PC: cargo test --release -- --ignored vault_kdf_timing --nocapture
    #[test]
    #[ignore]
    fn vault_kdf_timing() {
        let h = Header::new();
        let mut ms = Vec::new();
        for _ in 0..5 {
            let t = std::time::Instant::now();
            passphrase("correct horse battery staple", &h).unwrap();
            ms.push(t.elapsed().as_millis());
        }
        ms.sort();
        println!("argon2id m={} KiB t={} p={}: {ms:?} ms", h.params.memory_kib, h.params.iterations, h.params.parallelism);
    }
}
