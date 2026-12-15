//! Read Linux gamepads without taking exclusive access from Xenia.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use evdev::{AbsInfo, AbsoluteAxisCode, Device, EventSummary, KeyCode, SynchronizationCode};

use super::Shutdown;
use super::input::{
    BTN_A, BTN_B, BTN_BACK, BTN_DPAD_DOWN, BTN_DPAD_LEFT, BTN_DPAD_RIGHT, BTN_DPAD_UP,
    BTN_LEFT_SHOULDER, BTN_RIGHT_SHOULDER, BTN_START, BTN_X, BTN_Y, ControllerEvent,
    ControllerProcessor, RawSample,
};

const POLL_INTERVAL: Duration = Duration::from_millis(8);
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(1);
const PAD_COUNT: usize = 4;

pub(super) fn start(tx: Sender<ControllerEvent>, combo: Arc<AtomicU16>) -> Shutdown {
    let stopped = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stopped);
    std::thread::Builder::new()
        .name("xenia360-evdev".into())
        .spawn(move || {
            let mut pads: [Option<Gamepad>; PAD_COUNT] = std::array::from_fn(|_| None);
            let filter = DeviceFilter::from_env();
            let mut skipped = HashSet::new();
            let start = Instant::now();
            let mut next_scan = start;

            while !flag.load(Ordering::Relaxed) {
                let now = Instant::now();
                if now >= next_scan {
                    discover(&mut pads, &filter, &mut skipped);
                    next_scan = now + DISCOVERY_INTERVAL;
                }

                let now_ms = now.duration_since(start).as_millis() as u64;
                let mask = combo.load(Ordering::Relaxed);
                for (slot, pad) in pads.iter_mut().enumerate() {
                    let Some(gamepad) = pad else { continue };
                    let slot = slot as u32;
                    gamepad.processor.set_combo(mask);
                    if gamepad.poll(&tx, slot, now_ms).is_err() {
                        if tx.send(ControllerEvent::Disconnected(slot)).is_err() {
                            return;
                        }
                        *pad = None;
                    }
                }

                let delay = if pads.iter().any(Option::is_some) {
                    POLL_INTERVAL
                } else {
                    DISCOVERY_INTERVAL
                };
                std::thread::sleep(delay);
            }
        })
        .expect("failed to spawn evdev thread");
    Shutdown(stopped)
}

fn discover(
    pads: &mut [Option<Gamepad>; PAD_COUNT],
    filter: &DeviceFilter,
    skipped: &mut HashSet<PathBuf>,
) {
    let Ok(entries) = fs::read_dir("/dev/input") else {
        return;
    };
    // Forget filtered devices that went away, so a re-plugged one is judged again.
    skipped.retain(|path| path.exists());
    for entry in entries.flatten() {
        let Some(slot) = pads.iter().position(Option::is_none) else {
            break;
        };
        if !entry.file_name().as_encoded_bytes().starts_with(b"event") {
            continue;
        }
        let path = entry.path();
        if skipped.contains(&path) || pads.iter().flatten().any(|pad| pad.path == path) {
            continue;
        }
        if let Ok(Some(gamepad)) = Gamepad::open(path.clone()) {
            let id = gamepad.device.input_id();
            let name = gamepad.device.name().unwrap_or("Gamepad");
            if !filter.allows(id.vendor(), id.product()) {
                eprintln!(
                    "xenia360: controller ignored (Steam/SDL device filter): {name} {:04x}:{:04x}",
                    id.vendor(),
                    id.product()
                );
                skipped.insert(path);
                continue;
            }
            eprintln!("xenia360: controller connected: {name}");
            pads[slot] = Some(gamepad);
        }
    }
}

/// Which devices to read, following the variables SDL honours. Steam sets them
/// for everything it launches: with Steam Input on it allows its own virtual
/// pads and ignores the real devices they stand in for, so a press is not read
/// from both.
#[derive(Debug, Default, PartialEq, Eq)]
struct DeviceFilter {
    allow_steam_virtual: bool,
    ignore: Vec<(u16, u16)>,
    except: Vec<(u16, u16)>,
}

const PRODUCT_STEAM_VIRTUAL_GAMEPAD: u16 = 0x11ff;

impl DeviceFilter {
    fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        Self::from_values(
            var("SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD").as_deref(),
            var("SDL_GAMECONTROLLER_IGNORE_DEVICES").as_deref(),
            var("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT").as_deref(),
        )
    }

    fn from_values(allow: Option<&str>, ignore: Option<&str>, except: Option<&str>) -> Self {
        Self {
            allow_steam_virtual: allow.is_some_and(parse_bool),
            ignore: ignore.map(parse_vid_pid_list).unwrap_or_default(),
            except: except.map(parse_vid_pid_list).unwrap_or_default(),
        }
    }

    /// Same order of checks as SDL's `SDL_ShouldIgnoreGamepad`.
    fn allows(&self, vendor: u16, product: u16) -> bool {
        if vendor == VENDOR_VALVE && product == PRODUCT_STEAM_VIRTUAL_GAMEPAD {
            return self.allow_steam_virtual;
        }
        if !self.except.is_empty() {
            return self.except.contains(&(vendor, product));
        }
        !self.ignore.contains(&(vendor, product))
    }
}

/// SDL's string booleans: empty, "0" and "false" are false, anything else true.
fn parse_bool(value: &str) -> bool {
    let value = value.trim();
    !(value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false"))
}

/// Parses `0xAAAA/0xBBBB,0xCCCC/0xDDDD`, or `@path` naming a file that holds
/// such a list. Malformed entries are skipped.
fn parse_vid_pid_list(value: &str) -> Vec<(u16, u16)> {
    let from_file;
    let value = match value.trim().strip_prefix('@') {
        Some(path) => {
            from_file = fs::read_to_string(path).unwrap_or_default();
            from_file.as_str()
        }
        None => value,
    };
    let hex = |part: &str| {
        let part = part.trim();
        let digits = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")).unwrap_or(part);
        u16::from_str_radix(digits, 16).ok()
    };
    value
        .split([',', '\n'])
        .filter_map(|entry| {
            let (vendor, product) = entry.split_once('/')?;
            Some((hex(vendor)?, hex(product)?))
        })
        .collect()
}

struct Gamepad {
    path: PathBuf,
    device: Device,
    processor: ControllerProcessor,
    input: GamepadInput,
}

impl Gamepad {
    fn open(path: PathBuf) -> io::Result<Option<Self>> {
        let device = Device::from_fd(File::open(&path)?.into())?;
        if !device.supported_keys().is_some_and(|keys| {
            keys.contains(KeyCode::BTN_SOUTH) && keys.contains(KeyCode::BTN_EAST)
        }) {
            return Ok(None);
        }

        device.set_nonblocking(true)?;
        let mut input = GamepadInput {
            face_layout: FaceLayout::detect(&device, &path),
            ..GamepadInput::default()
        };
        for (axis, info) in device.get_absinfo()? {
            match axis {
                AbsoluteAxisCode::ABS_X => input.x_range = Some(info),
                AbsoluteAxisCode::ABS_Y => input.y_range = Some(info),
                _ => {}
            }
        }

        Ok(Some(Self {
            path,
            device,
            processor: ControllerProcessor::new(),
            input,
        }))
    }

    fn poll(&mut self, tx: &Sender<ControllerEvent>, slot: u32, now_ms: u64) -> io::Result<()> {
        let Self {
            device,
            processor,
            input,
            ..
        } = self;
        let mut dispatch = |sample| {
            for event in processor.poll(slot, &sample, now_ms) {
                let _ = tx.send(event);
            }
        };
        match device.fetch_events() {
            Ok(events) => {
                for event in events {
                    match event.destructure() {
                        EventSummary::Key(_, key, value) => input.set_key(key, value != 0),
                        EventSummary::AbsoluteAxis(_, axis, value) => input.set_axis(axis, value),
                        EventSummary::Synchronization(_, SynchronizationCode::SYN_REPORT, _) => {
                            // Dispatch each report so a tap within one poll is preserved.
                            dispatch(input.sample());
                        }
                        _ => {}
                    }
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
        // A held direction still needs repeat ticks when the gamepad sends no reports.
        dispatch(input.sample());
        Ok(())
    }
}

/// How a device names its four face buttons. Linux has two conventions, and
/// Nintendo hardware adds a third set of labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FaceLayout {
    /// Codes are positions with Xbox labels: south A, east B, west X, north Y.
    #[default]
    Positional,
    /// Codes are already the logical Xbox button: BTN_NORTH (BTN_X) is X and
    /// BTN_WEST (BTN_Y) is Y. The xpad driver does this, and so do virtual pads
    /// that imitate an Xbox 360 pad, such as Steam Input or InputPlumber. Whatever
    /// made the pad has already applied the user's Xbox or Nintendo layout.
    Letters,
    /// Codes are positions on a pad labelled the Nintendo way: east A, south B,
    /// north X, west Y.
    Nintendo,
}

const VENDOR_NINTENDO: u16 = 0x057e;
const VENDOR_VALVE: u16 = 0x28de;

impl FaceLayout {
    fn detect(device: &Device, path: &Path) -> Self {
        Self::classify(
            device.name().unwrap_or_default(),
            device.input_id().vendor(),
            uses_xpad_driver(path),
        )
    }

    fn classify(name: &str, vendor: u16, xpad: bool) -> Self {
        let name = name.to_ascii_lowercase();
        if xpad || vendor == VENDOR_VALVE || name.contains("x-box") || name.contains("xbox") {
            Self::Letters
        } else if vendor == VENDOR_NINTENDO {
            Self::Nintendo
        } else {
            Self::Positional
        }
    }
}

fn uses_xpad_driver(path: &Path) -> bool {
    path.file_name()
        .map(|name| {
            Path::new("/sys/class/input")
                .join(name)
                .join("device/device/driver")
        })
        .and_then(|driver| fs::read_link(driver).ok())
        .is_some_and(|driver| driver.ends_with("xpad"))
}

#[derive(Default)]
struct GamepadInput {
    face_layout: FaceLayout,
    stick_x: i16,
    stick_y: i16,
    x_range: Option<AbsInfo>,
    y_range: Option<AbsInfo>,
    buttons: u16,
    hat_x: u16,
    hat_y: u16,
}

impl GamepadInput {
    fn sample(&self) -> RawSample {
        RawSample {
            buttons: self.buttons | self.hat_x | self.hat_y,
            stick_x: self.stick_x,
            stick_y: self.stick_y,
            connected: true,
        }
    }

    fn set_key(&mut self, key: KeyCode, pressed: bool) {
        let bit = match key {
            KeyCode::BTN_SOUTH if self.face_layout == FaceLayout::Nintendo => BTN_B,
            KeyCode::BTN_EAST if self.face_layout == FaceLayout::Nintendo => BTN_A,
            KeyCode::BTN_NORTH if self.face_layout == FaceLayout::Nintendo => BTN_X,
            KeyCode::BTN_WEST if self.face_layout == FaceLayout::Nintendo => BTN_Y,
            KeyCode::BTN_SOUTH => BTN_A,
            KeyCode::BTN_EAST => BTN_B,
            KeyCode::BTN_NORTH if self.face_layout == FaceLayout::Letters => BTN_X,
            KeyCode::BTN_WEST if self.face_layout == FaceLayout::Letters => BTN_Y,
            KeyCode::BTN_WEST => BTN_X,
            KeyCode::BTN_NORTH => BTN_Y,
            KeyCode::BTN_TL => BTN_LEFT_SHOULDER,
            KeyCode::BTN_TR => BTN_RIGHT_SHOULDER,
            KeyCode::BTN_START => BTN_START,
            KeyCode::BTN_SELECT => BTN_BACK,
            KeyCode::BTN_DPAD_UP => BTN_DPAD_UP,
            KeyCode::BTN_DPAD_DOWN => BTN_DPAD_DOWN,
            KeyCode::BTN_DPAD_LEFT => BTN_DPAD_LEFT,
            KeyCode::BTN_DPAD_RIGHT => BTN_DPAD_RIGHT,
            _ => return,
        };
        if pressed {
            self.buttons |= bit;
        } else {
            self.buttons &= !bit;
        }
    }

    fn set_axis(&mut self, axis: AbsoluteAxisCode, value: i32) {
        match axis {
            AbsoluteAxisCode::ABS_X => self.stick_x = normalize(value, self.x_range.as_ref()),
            AbsoluteAxisCode::ABS_Y => self.stick_y = normalize(value, self.y_range.as_ref()),
            AbsoluteAxisCode::ABS_HAT0X => {
                self.hat_x = hat_direction(value, BTN_DPAD_LEFT, BTN_DPAD_RIGHT);
            }
            AbsoluteAxisCode::ABS_HAT0Y => {
                self.hat_y = hat_direction(value, BTN_DPAD_UP, BTN_DPAD_DOWN);
            }
            _ => {}
        }
    }
}

fn hat_direction(value: i32, negative: u16, positive: u16) -> u16 {
    match value.signum() {
        -1 => negative,
        1 => positive,
        _ => 0,
    }
}

fn normalize(value: i32, info: Option<&AbsInfo>) -> i16 {
    let Some(info) = info else { return 0 };
    let min = i64::from(info.minimum());
    let max = i64::from(info.maximum());
    if max <= min {
        return 0;
    }
    let offset = i64::from(value).clamp(min, max) - min;
    (offset * 65_535 / (max - min) + i64::from(i16::MIN)) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(layout: FaceLayout, key: KeyCode) -> u16 {
        let mut input = GamepadInput { face_layout: layout, ..GamepadInput::default() };
        input.set_key(key, true);
        input.sample().buttons
    }

    #[test]
    fn face_buttons_follow_the_device_layout() {
        use FaceLayout::*;
        // Positions with Xbox labels.
        assert_eq!(press(Positional, KeyCode::BTN_SOUTH), BTN_A);
        assert_eq!(press(Positional, KeyCode::BTN_EAST), BTN_B);
        assert_eq!(press(Positional, KeyCode::BTN_WEST), BTN_X);
        assert_eq!(press(Positional, KeyCode::BTN_NORTH), BTN_Y);
        // Logical Xbox codes.
        assert_eq!(press(Letters, KeyCode::BTN_SOUTH), BTN_A);
        assert_eq!(press(Letters, KeyCode::BTN_EAST), BTN_B);
        assert_eq!(press(Letters, KeyCode::BTN_NORTH), BTN_X);
        assert_eq!(press(Letters, KeyCode::BTN_WEST), BTN_Y);
        // Nintendo labels on positions.
        assert_eq!(press(Nintendo, KeyCode::BTN_EAST), BTN_A);
        assert_eq!(press(Nintendo, KeyCode::BTN_SOUTH), BTN_B);
        assert_eq!(press(Nintendo, KeyCode::BTN_NORTH), BTN_X);
        assert_eq!(press(Nintendo, KeyCode::BTN_WEST), BTN_Y);
    }

    #[test]
    fn classifies_known_devices() {
        use FaceLayout::*;
        // Steam Input's virtual pad.
        assert_eq!(FaceLayout::classify("Microsoft X-Box 360 pad 0", 0x28de, false), Letters);
        assert_eq!(FaceLayout::classify("Xbox Wireless Controller", 0x045e, true), Letters);
        assert_eq!(FaceLayout::classify("Nintendo Switch Pro Controller", 0x057e, false), Nintendo);
        assert_eq!(FaceLayout::classify("AYN Odin3 Gamepad", 0x2020, false), Positional);
        assert_eq!(FaceLayout::classify("Sony DualSense", 0x054c, false), Positional);
    }

    #[test]
    fn releasing_hat_does_not_release_dpad_button() {
        let mut input = GamepadInput::default();
        input.set_key(KeyCode::BTN_DPAD_UP, true);
        input.set_axis(AbsoluteAxisCode::ABS_HAT0Y, -1);
        input.set_axis(AbsoluteAxisCode::ABS_HAT0Y, 0);
        assert_eq!(input.sample().buttons, BTN_DPAD_UP);
    }

    #[test]
    fn parses_sdl_vid_pid_lists() {
        assert_eq!(
            parse_vid_pid_list("0x045e/0x0b13, 0X28DE/0x12F0,junk,0x1/,/0x2,0xzz/0x1"),
            vec![(0x045e, 0x0b13), (0x28de, 0x12f0)]
        );
        assert!(parse_vid_pid_list("").is_empty());
    }

    #[test]
    fn string_booleans_follow_sdl() {
        assert!(parse_bool("1"));
        assert!(parse_bool("true"));
        assert!(!parse_bool(""));
        assert!(!parse_bool("0"));
        assert!(!parse_bool("FALSE"));
    }

    #[test]
    fn filter_without_steam_ignores_only_its_virtual_pad() {
        let filter = DeviceFilter::from_values(None, None, None);
        assert!(!filter.allows(0x28de, 0x11ff));
        assert!(filter.allows(0x045e, 0x0b13));
        assert!(filter.allows(0x2020, 0x3001));
    }

    #[test]
    fn filter_under_steam_input_keeps_the_virtual_pads_only() {
        // What Steam sets for a shortcut with Steam Input on.
        let filter =
            DeviceFilter::from_values(Some("1"), Some("0x045e/0x0b13,0x28de/0x12f0"), None);
        assert!(filter.allows(0x28de, 0x11ff));
        assert!(!filter.allows(0x045e, 0x0b13));
        assert!(!filter.allows(0x28de, 0x12f0));
        assert!(filter.allows(0x2020, 0x3001));
    }

    #[test]
    fn filter_except_list_allows_only_listed_devices() {
        let filter = DeviceFilter::from_values(Some("1"), None, Some("0x045e/0x0b13"));
        assert!(filter.allows(0x045e, 0x0b13));
        assert!(!filter.allows(0x2020, 0x3001));
        // The virtual pad is decided by the allow flag, not the list.
        assert!(filter.allows(0x28de, 0x11ff));
        let filter = DeviceFilter::from_values(None, None, Some("0x28de/0x11ff"));
        assert!(!filter.allows(0x28de, 0x11ff));
    }
}
