//! Controllers for the machines. The viewer's sandbox gets none from Windows, so the app reads them (XInput) and hands
//! them to each open viewer over its pipe: every machine has the connected controllers, and only the one whose picture
//! is in front gets their input and drives their rumble.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;
use windows_sys::Win32::UI::Input::XboxController::{XInputGetState, XInputSetState, XINPUT_STATE, XINPUT_VIBRATION};

pub const SLOTS: usize = 4;
const PLAYING: Duration = Duration::from_millis(4);
const WAITING: Duration = Duration::from_millis(50);
const NO_VIEWER: Duration = Duration::from_millis(250);
/// Asking Windows for an empty slot is slow, so those are asked now and then.
const LOOK_FOR_NEW: Duration = Duration::from_secs(1);
/// Checks in a row that must find a hidden controller before saying so: a program that is just handing it over
/// takes a moment.
const HIDDEN_CHECKS: u32 = 3;
/// A viewer that doesn't take what it is sent is left alone this long, so it can't hold back the others.
const STUCK_PAUSE: Duration = Duration::from_secs(1);
/// A game that ends without stopping the motors can't leave them on (the limit Moonlight gives them too).
const RUMBLE_LASTS: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub buttons: u16,
    pub triggers: (u8, u8),
    pub left: (i16, i16),
    pub right: (i16, i16),
}

pub type Pads = [Option<Pad>; SLOTS];
pub type Rumble = [(u16, u16); SLOTS];

/// What a viewer last asked of each controller's motors, and when.
#[derive(Clone, Copy, Default)]
pub struct Motors([Option<((u16, u16), Instant)>; SLOTS]);

impl Motors {
    pub fn ask(&mut self, slot: usize, motors: (u16, u16), at: Instant) {
        self.0[slot] = Some((motors, at));
    }

    pub fn at(&self, now: Instant) -> Rumble {
        self.0.map(|asked| asked.filter(|(_, at)| now.duration_since(*at) < RUMBLE_LASTS).map(|(motors, _)| motors).unwrap_or_default())
    }
}

/// How a viewer took a message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Taken {
    Yes,
    /// Another message is going out: the next round.
    Later,
    /// It isn't reading.
    No,
}

/// What a viewer has been told so far.
#[derive(Default)]
struct Told {
    pads: Pads,
    pause: Option<Instant>,
}

impl Told {
    /// Sends what changed. Only what it took counts as told: the rest goes out later, as it is by then.
    fn tell(&mut self, want: &Pads, now: Instant, mut send: impl FnMut(&Value) -> Taken) {
        if self.pause.is_some_and(|until| now < until) {
            return;
        }
        self.pause = None;
        for (slot, msg) in changes(&self.pads, want) {
            match send(&msg) {
                Taken::Yes => self.pads[slot] = want[slot],
                Taken::Later => return,
                Taken::No => {
                    self.pause = Some(now + STUCK_PAUSE);
                    return;
                }
            }
        }
    }
}

/// What a viewer should have: the controllers as they are if its picture is in front, at rest if not.
fn wanted(read: &Pads, front: bool) -> Pads {
    read.map(|pad| pad.map(|p| if front { p } else { Pad::default() }))
}

fn message(slot: usize, pad: Option<Pad>) -> Value {
    match pad {
        Some(p) => json!({ "type": "gamepad", "slot": slot, "on": true, "buttons": p.buttons, "lt": p.triggers.0, "rt": p.triggers.1,
            "lx": p.left.0, "ly": p.left.1, "rx": p.right.0, "ry": p.right.1 }),
        None => json!({ "type": "gamepad", "slot": slot, "on": false }),
    }
}

fn changes(sent: &Pads, want: &Pads) -> Vec<(usize, Value)> {
    (0..SLOTS).filter(|&i| sent[i] != want[i]).map(|i| (i, message(i, want[i]))).collect()
}

/// A viewer's `rumble`: the slot and its two motors.
pub fn rumble_of(msg: &Value) -> Option<(usize, (u16, u16))> {
    let motor = |key: &str| msg[key].as_u64().and_then(|v| u16::try_from(v).ok());
    let slot = msg["slot"].as_u64().filter(|&s| s < SLOTS as u64)? as usize;
    Some((slot, (motor("low")?, motor("high")?)))
}

fn read(slot: usize) -> Option<Pad> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: valid out pointer.
    if unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
        return None;
    }
    let g = state.Gamepad;
    Some(Pad { buttons: g.wButtons, triggers: (g.bLeftTrigger, g.bRightTrigger), left: (g.sThumbLX, g.sThumbLY), right: (g.sThumbRX, g.sThumbRY) })
}

fn set_rumble(slot: usize, (low, high): (u16, u16)) {
    let motors = XINPUT_VIBRATION { wLeftMotorSpeed: low, wRightMotorSpeed: high };
    // SAFETY: valid pointer; an empty slot only answers with an error.
    unsafe { XInputSetState(slot as u32, &motors) };
}

/// A controller is plugged in, but another program keeps it from everyone else (HidHide does this): Windows lists it
/// and refuses to open it.
fn hidden_controller() -> bool {
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS};
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    // The interface XInput opens (XUSB).
    const XUSB: GUID = GUID::from_u128(0xec87f1e3_c13b_4100_b5f7_8b84d54260cb);
    let mut len = 0u32;
    // SAFETY: valid pointers; no device filter.
    if unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, &XUSB, std::ptr::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS || len <= 1 {
        return false;
    }
    let mut paths = vec![0u16; len as usize];
    // SAFETY: the buffer holds `len` characters.
    if unsafe { CM_Get_Device_Interface_ListW(&XUSB, std::ptr::null(), paths.as_mut_ptr(), len, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS {
        return false;
    }
    paths.split(|&c| c == 0).filter(|p| !p.is_empty()).any(|path| {
        let path: Vec<u16> = path.iter().copied().chain([0]).collect();
        // SAFETY: a zero-ended path; the handle is closed below.
        let device = unsafe { CreateFileW(path.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
        if device == INVALID_HANDLE_VALUE {
            // SAFETY: no preconditions.
            return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
        }
        // SAFETY: opened above.
        unsafe { CloseHandle(device) };
        false
    })
}

/// Says "hidden" once per opening of a machine, after enough checks in a row.
#[derive(Default)]
struct HiddenNotice {
    checks: u32,
    told: HashSet<u32>,
}

impl HiddenNotice {
    fn check(&mut self, viewer: u32, hidden: bool) -> bool {
        self.checks = if hidden { self.checks + 1 } else { 0 };
        self.checks >= HIDDEN_CHECKS && self.told.insert(viewer)
    }
}

static STARTED: std::sync::Once = std::sync::Once::new();
/// True once the app is ending: the motors stay off.
static ENDING: Mutex<bool> = Mutex::new(false);

/// The motors keep what they were last told, also after the program that told them ends.
pub fn stop() {
    if STARTED.is_completed() {
        let mut ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
        *ending = true;
        (0..SLOTS).for_each(|slot| set_rumble(slot, (0, 0)));
    }
}

/// One thread for the app's life, started with the first viewer.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    STARTED.call_once(|| {
        std::thread::spawn(move || run(&app));
    });
}

fn run(app: &AppHandle) {
    let mut pads: Pads = [None; SLOTS];
    let mut told: HashMap<u32, Told> = HashMap::new();
    let mut asked_slot = 0;
    let mut motors: Rumble = Rumble::default();
    let mut looked: Option<Instant> = None;
    let mut notice = HiddenNotice::default();
    loop {
        let targets = crate::viewer::pad_targets();
        let front = targets.iter().find(|t| t.front);
        let look = !targets.is_empty() && looked.is_none_or(|t| t.elapsed() >= LOOK_FOR_NEW);
        if look {
            looked = Some(Instant::now());
            asked_slot = (asked_slot + 1) % SLOTS;
        }
        // While one is in use, a single empty slot at a time, so its input is never late.
        let one_by_one = pads.iter().any(Option::is_some);
        for (slot, pad) in pads.iter_mut().enumerate() {
            if pad.is_some() || look && (!one_by_one || slot == asked_slot) {
                *pad = read(slot);
            }
        }
        if let (true, Some(t)) = (look, front) {
            let hidden = pads.iter().all(Option::is_none) && hidden_controller();
            if notice.check(t.pid, hidden) {
                eprintln!("gamepad: a controller is connected, but another program hides it (HidHide)");
                crate::status::flash(app, &t.vm, "pad-hidden");
            }
        }
        told.retain(|pid, _| targets.iter().any(|t| t.pid == *pid));
        notice.told.retain(|pid| targets.iter().any(|t| t.pid == *pid));
        for t in &targets {
            told.entry(t.pid).or_default().tell(&wanted(&pads, t.front), Instant::now(), |msg| t.send(msg));
        }
        let rumble = front.map(|t| t.rumble).unwrap_or_default();
        for slot in 0..SLOTS {
            let ask = if pads[slot].is_some() { rumble[slot] } else { (0, 0) };
            if motors[slot] != ask {
                let ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
                if !*ending {
                    set_rumble(slot, ask);
                }
                motors[slot] = ask;
            }
        }
        std::thread::sleep(match front {
            Some(_) if pads.iter().any(Option::is_some) => PLAYING,
            _ if targets.is_empty() => NO_VIEWER,
            _ => WAITING,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: Pad = Pad { buttons: 0x1000, triggers: (0, 255), left: (-32768, 32767), right: (1, -1) };

    #[test]
    fn only_the_picture_in_front_gets_the_input_and_the_others_keep_the_controller() {
        let read = [Some(HELD), None, None, None];
        assert_eq!(wanted(&read, true), read);
        assert_eq!(wanted(&read, false), [Some(Pad::default()), None, None, None]);
    }

    #[test]
    fn what_was_held_is_let_go_when_another_window_comes_to_the_front() {
        let read = [Some(HELD), None, None, None];
        let let_go = changes(&wanted(&read, true), &wanted(&read, false));
        assert_eq!(let_go, vec![(0, json!({ "type": "gamepad", "slot": 0, "on": true, "buttons": 0, "lt": 0, "rt": 0, "lx": 0, "ly": 0, "rx": 0, "ry": 0 }))]);
    }

    #[test]
    fn only_what_changed_is_sent() {
        let mut now = [Some(HELD), None, Some(HELD), None];
        assert!(changes(&now, &now).is_empty());
        let before = now;
        now[0] = None;
        now[1] = Some(HELD);
        assert_eq!(changes(&before, &now), vec![
            (0, json!({ "type": "gamepad", "slot": 0, "on": false })),
            (1, json!({ "type": "gamepad", "slot": 1, "on": true, "buttons": 4096, "lt": 0, "rt": 255, "lx": -32768, "ly": 32767, "rx": 1, "ry": -1 })),
        ]);
    }

    #[test]
    fn a_viewer_that_stops_reading_is_left_alone_and_told_the_latest_when_it_reads_again() {
        let start = Instant::now();
        let mut told = Told::default();
        told.tell(&[Some(HELD), None, None, None], start, |_| Taken::Yes);
        let rest = [Some(Pad::default()), None, None, None];
        let mut tries = 0;
        told.tell(&rest, start, |_| { tries += 1; Taken::No });
        told.tell(&rest, start + STUCK_PAUSE / 2, |_| { tries += 1; Taken::No });
        assert_eq!(tries, 1);
        let mut got = vec![];
        told.tell(&rest, start + STUCK_PAUSE, |msg| { got.push(msg.clone()); Taken::Yes });
        assert_eq!(got, vec![message(0, Some(Pad::default()))]);
        told.tell(&rest, start + STUCK_PAUSE, |_| panic!("nothing new"));
    }

    #[test]
    fn a_message_that_has_to_wait_goes_out_in_the_next_round() {
        let now = Instant::now();
        let mut told = Told::default();
        let want = [Some(HELD), Some(HELD), None, None];
        let mut answers = [Taken::Yes, Taken::Later].into_iter();
        told.tell(&want, now, |_| answers.next().unwrap());
        let mut got = vec![];
        told.tell(&want, now, |msg| { got.push(msg["slot"].clone()); Taken::Yes });
        assert_eq!(got, vec![json!(1)]);
    }

    #[test]
    fn a_rumble_nobody_ends_stops_by_itself() {
        let start = Instant::now();
        let mut motors = Motors::default();
        assert_eq!(motors.at(start), Rumble::default());
        motors.ask(2, (100, 200), start);
        assert_eq!(motors.at(start + RUMBLE_LASTS / 2)[2], (100, 200));
        assert_eq!(motors.at(start + RUMBLE_LASTS), Rumble::default());
    }

    #[test]
    fn a_rumble_out_of_range_is_refused() {
        assert_eq!(rumble_of(&json!({ "type": "rumble", "slot": 3, "low": 65535, "high": 0 })), Some((3, (65535, 0))));
        for bad in [json!({ "slot": 4, "low": 1, "high": 1 }), json!({ "slot": 0, "low": 65536, "high": 1 }), json!({ "slot": 0, "low": -1, "high": 1 }),
            json!({ "slot": 0, "low": 1.5, "high": 1 }), json!({ "slot": 0, "low": 1 }), json!({ "low": 1, "high": 1 }), json!({ "slot": "0", "low": 1, "high": 1 })] {
            assert_eq!(rumble_of(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_hidden_controller_is_said_once_per_opening_and_not_while_it_is_being_handed_over() {
        let mut n = HiddenNotice::default();
        assert!(!n.check(1, true));
        assert!(!n.check(1, true));
        assert!(!n.check(1, false));
        assert!(!n.check(1, true));
        assert!(!n.check(1, true));
        assert!(n.check(1, true));
        assert!(!n.check(1, true));
        assert!(n.check(2, true));
        assert!(!n.check(2, true));
        assert!(!n.check(1, true), "back to the first machine");
    }
}
