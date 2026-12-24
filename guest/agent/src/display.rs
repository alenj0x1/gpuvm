//! GpuVM's virtual display must be the only desktop display, or the agent's windows land on the GPU-P guest's extra Microsoft Basic Display.
use crate::util::{wide, wstr};
use serde_json::{json, Value};
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{HANDLE, HWND, POINTL, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::*;
use std::sync::atomic::{AtomicBool, Ordering};

const MIN_W: u32 = 1280;
const MIN_H: u32 = 800;

fn is_vdd(adapter: &str) -> bool {
    let a = adapter.to_ascii_lowercase();
    a.contains("virtual display") || a.contains("iddsample") || a.contains("mttvdd")
}

struct Dev {
    name: String,
    adapter: String,
    attached: bool,
}

/// The display devices Windows lists, attached to the desktop or not.
pub fn display_devices() -> impl Iterator<Item = DISPLAY_DEVICEW> {
    (0..).map_while(|i| {
        let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: a structure that says its size and outlives the call; no name asks for the adapters.
        unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut dd, 0) }.as_bool().then_some(dd)
    })
}

fn devices() -> Vec<Dev> {
    display_devices()
        .take(32)
        .map(|dd| Dev { name: wstr(&dd.DeviceName), adapter: wstr(&dd.DeviceString), attached: (dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP).0 != 0 })
        .collect()
}

fn mode(dev: &str, which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let w = wide(dev);
    let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: a NUL-terminated name and a structure that says its size, with no room for a driver's own data after it.
    unsafe { EnumDisplaySettingsW(PCWSTR(w.as_ptr()), which, &mut dm) }.as_bool().then_some(dm)
}

pub fn current(dev: &str) -> Option<DEVMODEW> {
    mode(dev, ENUM_CURRENT_SETTINGS)
}

/// Every mode a display offers.
fn modes(dev: &str) -> impl Iterator<Item = DEVMODEW> + '_ {
    (0..4096).map_while(|m| mode(dev, ENUM_DISPLAY_SETTINGS_MODE(m)))
}

/// Where on the desktop a display's current mode puts it.
pub fn position(dm: &DEVMODEW) -> POINTL {
    // SAFETY: a display's mode has the display's members of the union, and any value is a valid position.
    unsafe { dm.Anonymous1.Anonymous2 }.dmPosition
}

fn at_origin(dev: &str) -> bool {
    current(dev).is_some_and(|c| position(&c) == POINTL { x: 0, y: 0 })
}

fn find_mode(dev: &str, w: u32, h: u32) -> Option<DEVMODEW> {
    let mut best: Option<DEVMODEW> = None;
    for dm in modes(dev) {
        if dm.dmPelsWidth != w || dm.dmPelsHeight != h || dm.dmDisplayFrequency > 60 {
            continue;
        }
        if best.as_ref().map_or(true, |b| dm.dmDisplayFrequency > b.dmDisplayFrequency) {
            best = Some(dm);
        }
    }
    best
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub w: u32,
    pub h: u32,
    pub hz: u32,
}

impl Mode {
    pub fn text(&self) -> String {
        format!("{}x{}@{}", self.w, self.h, self.hz)
    }
}

pub fn parse_mode(s: &str) -> Option<Mode> {
    let (size, hz) = s.trim().split_once('@')?;
    let (w, h) = size.split_once('x')?;
    let all_digits = |t: &str| !t.is_empty() && t.len() <= 5 && t.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(w) || !all_digits(h) || !all_digits(hz) {
        return None;
    }
    let m = Mode { w: w.parse().ok()?, h: h.parse().ok()?, hz: hz.parse().ok()? };
    ((1280..=7680).contains(&m.w) && (720..=4320).contains(&m.h) && (24..=500).contains(&m.hz)).then_some(m)
}

pub fn stream_mode() -> Option<Mode> {
    crate::util::reg_hklm(r"SOFTWARE\GpuVM\Agent", "StreamMode").and_then(|s| parse_mode(&s))
}

pub static STREAM_PENDING: AtomicBool = AtomicBool::new(true);

pub fn stream_info() -> Value {
    let cur = devices().into_iter().find(|d| is_vdd(&d.adapter)).and_then(|d| current(&d.name)).map(|c| format!("{}x{}@{}", c.dmPelsWidth, c.dmPelsHeight, c.dmDisplayFrequency));
    json!({"wanted": stream_mode().map(|m| m.text()), "current": cur})
}

fn find_mode_hz(dev: &str, w: u32, h: u32, hz: u32) -> Option<DEVMODEW> {
    let mut best: Option<DEVMODEW> = None;
    for dm in modes(dev) {
        if dm.dmPelsWidth != w || dm.dmPelsHeight != h {
            continue;
        }
        let d = |x: &DEVMODEW| x.dmDisplayFrequency.abs_diff(hz);
        if best.as_ref().map_or(true, |b| d(&dm) < d(b)) {
            best = Some(dm);
        }
    }
    best
}

fn offered(dev: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for dm in modes(dev) {
        let s = format!("{}x{}", dm.dmPelsWidth, dm.dmPelsHeight);
        if !v.contains(&s) {
            v.push(s);
        }
    }
    v
}

/// The active display paths and the modes they name by index, with Windows' answer to the question.
struct ActivePaths {
    answer: WIN32_ERROR,
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

/// Fails when Windows can't even say how many there are.
fn active_paths() -> Result<ActivePaths, WIN32_ERROR> {
    let (mut np, mut nm) = (0u32, 0u32);
    // SAFETY: writes two numbers, which outlive the call.
    let sizes = unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) };
    if sizes.is_err() {
        return Err(sizes);
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    // SAFETY: two buffers with room for the counts given; Windows leaves in them how many it wrote.
    let answer = unsafe { QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) };
    paths.truncate(np as usize);
    modes.truncate(nm as usize);
    Ok(ActivePaths { answer, paths, modes })
}

/// The name (\\.\DISPLAY1) of the desktop a path shows, or Windows' error.
fn source_name(p: &DISPLAYCONFIG_PATH_INFO) -> Result<String, i32> {
    let mut req = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    req.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    req.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    req.header.adapterId = p.sourceInfo.adapterId;
    req.header.id = p.sourceInfo.id;
    // SAFETY: the structure this question fills, whole, which says its size in its header.
    let r = unsafe { DisplayConfigGetDeviceInfo((&raw mut req).cast()) };
    if r == 0 { Ok(wstr(&req.viewGdiDeviceName)) } else { Err(r) }
}

fn only_this_source(gdi_name: &str) -> Result<Vec<String>, String> {
    let ActivePaths { answer, paths, modes } = active_paths().map_err(|e| format!("display config sizes: {}", windows::core::Error::from(e)))?;
    answer.ok().map_err(|e| format!("display config: {e}"))?;
    let names: Vec<String> = paths.iter().map(|p| source_name(p).unwrap_or_default()).collect();
    let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(gdi_name)) else { return Err(format!("{gdi_name} has no active path")) };
    let mut keep = paths[i];
    let mut kept_modes = Vec::new();
    // SAFETY: every member of these unions is a number; without virtual modes, which weren't asked for, it is the index.
    let (src_idx, tgt_idx) = unsafe { (keep.sourceInfo.Anonymous.modeInfoIdx, keep.targetInfo.Anonymous.modeInfoIdx) };
    if (src_idx as usize) < modes.len() {
        let mut m = modes[src_idx as usize];
        if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            m.Anonymous.sourceMode.position = POINTL { x: 0, y: 0 };
        }
        keep.sourceInfo.Anonymous.modeInfoIdx = kept_modes.len() as u32;
        kept_modes.push(m);
    }
    if (tgt_idx as usize) < modes.len() {
        keep.targetInfo.Anonymous.modeInfoIdx = kept_modes.len() as u32;
        kept_modes.push(modes[tgt_idx as usize]);
    }
    // SAFETY: two slices passed with their lengths; the path's indexes are of the modes kept with it.
    let r = unsafe { SetDisplayConfig(Some(&[keep]), Some(&kept_modes), SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES) };
    if r != 0 {
        return Err(format!("Windows refused the display layout ({r})"));
    }
    Ok(names.into_iter().enumerate().filter(|(j, _)| *j != i).map(|(_, n)| n).collect())
}

fn change(dev: &str, dm: &DEVMODEW) -> i32 {
    let w = wide(dev);
    // SAFETY: a NUL-terminated name and one of the modes Windows listed (`mode`), both outliving the call.
    unsafe { ChangeDisplaySettingsExW(PCWSTR(w.as_ptr()), Some(dm), Some(HWND::default()), CDS_TYPE(0), None) }.0
}

pub static LAST_ENSURE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn diag() -> Value {
    use windows::Win32::System::StationsAndDesktops::*;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    let devs: Vec<Value> = display_devices()
        .take(16)
        .map(|dd| json!({"name": wstr(&dd.DeviceName), "adapter": wstr(&dd.DeviceString), "flags": format!("{:#x}", dd.StateFlags.0)}))
        .collect();
    let qdc = match active_paths() {
        Err(r) => json!({"sizes": r.0}),
        Ok(a) => {
            let names: Vec<String> = a.paths.iter().map(|p| source_name(p).unwrap_or_else(|r| format!("err {r}"))).collect();
            json!({"query": a.answer.0, "paths": a.paths.len(), "modes": a.modes.len(), "sources": names})
        }
    };
    // SAFETY: plain values; both answers belong to the process and the thread, and are never closed.
    let (ws, dk) = unsafe { (GetProcessWindowStation(), GetThreadDesktop(GetCurrentThreadId())) };
    let name = |h: Option<HANDLE>| h.and_then(crate::win::object_name).unwrap_or("?".into());
    let station = format!("{}\\{}", name(ws.ok().map(|w| HANDLE(w.0))), name(dk.ok().map(|d| HANDLE(d.0))));
    json!({"devices": devs, "ccd": qdc, "desktop": station, "lastEnsure": LAST_ENSURE.lock().unwrap().clone()})
}

/// Nothing inside the guest brings a missing display path back; turning the VM off and on does.
pub fn no_display() -> Option<&'static str> {
    let (mut np, mut nm) = (0u32, 0u32);
    // SAFETY: writes two numbers, which outlive the call.
    let r = unsafe { GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &mut np, &mut nm) };
    (r.is_ok() && np == 0).then_some("Windows gives this machine no display path at all; turning the VM off and on again (not a restart) brings it back")
}

pub fn settled() -> bool {
    let devs = devices();
    let Some(vdd) = devs.iter().find(|d| is_vdd(&d.adapter)) else { return true };
    let alone = devs.iter().all(|d| d.name == vdd.name || !d.attached);
    alone && at_origin(&vdd.name)
}

pub fn ensure() -> Result<Option<Value>, String> {
    let r = ensure_inner();
    let text = match &r {
        Ok(Some(v)) => format!("{} changed: {v}", crate::util::iso_now()),
        Ok(None) => format!("{} nothing to change", crate::util::iso_now()),
        Err(e) => format!("{} error: {e}", crate::util::iso_now()),
    };
    *LAST_ENSURE.lock().unwrap() = text;
    r
}

fn ensure_inner() -> Result<Option<Value>, String> {
    // only in the agent user's own session (security review): never rearrange the person's displays
    if !crate::token::is_agent_process() {
        return Ok(None);
    }
    let devs = devices();
    let Some(vdd) = devs.iter().find(|d| is_vdd(&d.adapter)) else { return Ok(None) };
    let mut did = serde_json::Map::new();
    // Before the hello, so Sunshine doesn't restart under the first session; never fights a mode a viewer set later.
    if vdd.attached && STREAM_PENDING.swap(false, Ordering::SeqCst) {
        if let (Some(sm), Some(cur)) = (stream_mode(), current(&vdd.name)) {
            let now = Mode { w: cur.dmPelsWidth, h: cur.dmPelsHeight, hz: cur.dmDisplayFrequency };
            if now != sm {
                match find_mode_hz(&vdd.name, sm.w, sm.h, sm.hz) {
                    Some(mut m) => {
                        m.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
                        // dynamic, like the size below: never saved in the registry
                        let r = change(&vdd.name, &m);
                        did.insert("streamMode".into(), json!({"from": now.text(), "to": format!("{}x{}@{}", m.dmPelsWidth, m.dmPelsHeight, m.dmDisplayFrequency), "wanted": sm.text(), "code": r}));
                    }
                    None => {
                        did.insert("streamMode".into(), json!({"wanted": sm.text(), "error": "not offered", "offered": offered(&vdd.name)}));
                    }
                }
            }
        }
    }
    if let Some(cur) = current(&vdd.name) {
        // A change every few seconds would make Sunshine re-test its encoders each time.
        if vdd.attached && (cur.dmPelsWidth < 1280 || cur.dmPelsHeight < 720) {
            if let Some(sm) = stream_mode() {
                if let Some(mut m) = find_mode_hz(&vdd.name, sm.w, sm.h, sm.hz) {
                    m.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
                    let r = change(&vdd.name, &m);
                    did.insert("mode".into(), json!({"from": [cur.dmPelsWidth, cur.dmPelsHeight], "to": [m.dmPelsWidth, m.dmPelsHeight], "hz": m.dmDisplayFrequency, "code": r}));
                    return finish(&devs, vdd, did);
                }
            }
            // The virtual display doesn't offer every size (no 1280x720).
            let sizes = [(MIN_W, MIN_H), (1366, 768), (1280, 720), (1440, 900), (1600, 900), (1680, 1050), (1920, 1080)];
            match sizes.iter().find_map(|&(w, h)| find_mode(&vdd.name, w, h).map(|m| (w, h, m))) {
                Some((w, h, mut m)) => {
                    m.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
                    // dynamic: not saved in the registry, so nothing outlives the agent's session
                    let r = change(&vdd.name, &m);
                    did.insert("mode".into(), json!({"from": [cur.dmPelsWidth, cur.dmPelsHeight], "to": [w, h], "code": r}));
                }
                None => {
                    did.insert("mode".into(), json!({"from": [cur.dmPelsWidth, cur.dmPelsHeight], "error": "no usable size offered", "offered": offered(&vdd.name)}));
                }
            }
        }
    }
    finish(&devs, vdd, did)
}

fn finish(devs: &[Dev], vdd: &Dev, mut did: serde_json::Map<String, Value>) -> Result<Option<Value>, String> {
    let others: Vec<&Dev> = devs.iter().filter(|d| d.name != vdd.name && d.attached).collect();
    if vdd.attached && at_origin(&vdd.name) && others.is_empty() {
        return Ok((!did.is_empty()).then(|| Value::Object(did)));
    }
    // SetDisplayConfig WITHOUT SDC_SAVE_TO_DATABASE: never written to the machine's display database.
    let off = only_this_source(&vdd.name)?;
    did.insert("turnedOff".into(), json!(off.iter().map(|d| format!("{d}")).collect::<Vec<_>>()));
    Ok(Some(Value::Object(did)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mode_accepts_only_sane_modes() {
        assert_eq!(parse_mode("1920x1080@60"), Some(Mode { w: 1920, h: 1080, hz: 60 }));
        assert_eq!(parse_mode(" 2560x1440@180 "), Some(Mode { w: 2560, h: 1440, hz: 180 }));
        for bad in ["", "1920x1080", "1920x1080@", "800x600@60", "1920x1080@1000", "1920x1080@60x", "-1920x1080@60", "1920 x1080@60", "99999999x1080@60", "1920x1080@+60"] {
            assert_eq!(parse_mode(bad), None, "{bad}");
        }
    }
}
