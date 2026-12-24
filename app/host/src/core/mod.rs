// What the module's commands share: where GpuVM keeps things, JSON files, profiles and facts about this PC.

pub mod acl;
pub mod broker;
pub mod dism;
pub mod download;
pub mod filelock;
pub mod games;
pub mod gpu_share;
pub mod guest;
pub mod json;
pub mod lowprio;
pub mod paths;
pub mod plain;
pub mod power;
pub mod procs;
pub mod profile;
pub mod safefile;
pub mod secure;
pub mod state;
pub mod sunshine;
pub mod sys;
pub mod time;
pub mod trust;
pub mod vault;
pub mod volume;
pub mod zip;

// PowerShell's [math]::Round: halves go to the even neighbour.
pub fn round(x: f64, digits: i32) -> f64 {
    let m = 10f64.powi(digits);
    let y = x * m;
    let r = if (y - y.trunc()).abs() == 0.5 { 2.0 * (y / 2.0).round() } else { y.round() };
    r / m
}

pub fn gb(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_halves_to_even_like_powershell() {
        assert_eq!(round(2.5, 0), 2.0);
        assert_eq!(round(3.5, 0), 4.0);
        assert_eq!(round(1.25, 1), 1.2);
        assert_eq!(round(15.84, 1), 15.8);
        assert_eq!(round(gb(8 << 30), 1), 8.0);
    }
}
