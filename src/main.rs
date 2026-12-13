//! TinyMouse - a minimal global mouse button remapper for Windows 11.
//!
//! It reads `config.ini` from the folder that contains the executable, installs
//! a `WH_MOUSE_LL` hook for the current desktop session and stays silent until
//! the process is terminated. There is no window, console, tray icon, network
//! access, telemetry or persistent state.
//!
//! TinyMouse relaunches itself through the UAC consent prompt when it is not
//! already elevated, so the hook also covers windows owned by administrators.
//! `startup-add.vbs` registers a highest-privileges logon task, which starts the
//! process elevated without a UAC prompt at logon.
//!
//! The hook only handles the five mouse buttons. Everything else (movement,
//! wheel, unconfigured buttons) is passed through untouched. Synthetic events
//! generated with `SendInput` carry `LLMHF_INJECTED` and are never remapped
//! again, which prevents recursion and duplicate clicks.
//!
//! A mapped or disabled physical event is always swallowed, so the original
//! action can never leak to Windows or the target application. The low-level
//! hook callback does not call `SendInput` itself: it updates a small state
//! machine and queues the replacement event to a dedicated sender thread, then
//! returns immediately. This is the pattern Microsoft recommends for low-level
//! hooks and avoids hook timeouts (which silently drop the hook and let the
//! original input through).
//!
//! A button can be neutralized completely with `ButtonName=Disabled`, in which
//! case both its down and up events are consumed without generating anything.
//!
//! Limitations of low-level hooks:
//! * Windows does not deliver input to a non-elevated hook while an elevated
//!   (administrator) window has focus. Run TinyMouse elevated if those windows
//!   must be covered.
//! * Some games and protected environments use raw input, DirectInput or
//!   anti-cheat protection; raw input cannot be blocked from user mode. Windows
//!   still records the physical button state for raw input even when the
//!   low-level hook swallows the legacy mouse message. Only a kernel filter
//!   driver can intercept that path.
//! * The secure desktop (UAC prompts, lock screen) and other sessions are not
//!   affected.
//! * Low-level hooks time out if a callback takes too long. This callback only
//!   performs constant-time state work and a queue hand-off.

#![windows_subsystem = "windows"]

use std::ffi::{c_void, OsStr};
use std::fs;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Win32 definitions (kept local, so the project has zero crate dependencies).
// ---------------------------------------------------------------------------

type HHOOK = *mut c_void;
type HMODULE = *mut c_void;
type HINSTANCE = *mut c_void;
type HANDLE = *mut c_void;

const WH_MOUSE_LL: i32 = 14;

const LLMHF_INJECTED: u32 = 0x0000_0001;
const LLMHF_LOWER_IL_INJECTED: u32 = 0x0000_0002;

const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_XBUTTONDOWN: u32 = 0x020B;
const WM_XBUTTONUP: u32 = 0x020C;
const WM_QUIT: u32 = 0x0012;

const PM_NOREMOVE: u32 = 0x0000;
const EVENT_MODIFY_STATE: u32 = 0x0002;
const INFINITE: u32 = 0xFFFF_FFFF;

const INPUT_MOUSE: u32 = 0;
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
const MOUSEEVENTF_XDOWN: u32 = 0x0080;
const MOUSEEVENTF_XUP: u32 = 0x0100;

const XBUTTON1: u32 = 0x0001;
const XBUTTON2: u32 = 0x0002;

const WM_INPUT: u32 = 0x00FF;
const RIDEV_INPUTSINK: u32 = 0x0000_0100;
const RID_INPUT: u32 = 0x1000_0003;
const RIDI_DEVICENAME: u32 = 0x2000_0007;
const RIM_TYPEMOUSE: u32 = 0;

const RI_MOUSE_LEFT_BUTTON_DOWN: u16 = 0x0001;
const RI_MOUSE_LEFT_BUTTON_UP: u16 = 0x0002;
const RI_MOUSE_RIGHT_BUTTON_DOWN: u16 = 0x0004;
const RI_MOUSE_RIGHT_BUTTON_UP: u16 = 0x0008;
const RI_MOUSE_MIDDLE_BUTTON_DOWN: u16 = 0x0010;
const RI_MOUSE_MIDDLE_BUTTON_UP: u16 = 0x0020;
const RI_MOUSE_BUTTON_4_DOWN: u16 = 0x0040;
const RI_MOUSE_BUTTON_4_UP: u16 = 0x0080;
const RI_MOUSE_BUTTON_5_DOWN: u16 = 0x0100;
const RI_MOUSE_BUTTON_5_UP: u16 = 0x0200;

const ERROR_ALREADY_EXISTS: u32 = 183;

const SW_SHOWNORMAL: i32 = 1;
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_ELEVATION: u32 = 20;

#[repr(C)]
struct TokenElevation {
    token_is_elevated: u32,
}

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MsllHookStruct {
    pt: Point,
    mouse_data: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
}

#[repr(C)]
struct MouseInput {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
}

#[repr(C)]
struct Input {
    kind: u32,
    mouse: MouseInput,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
    private: u32,
}

type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;
type WndProc = unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize;
type HRAWINPUT = *mut c_void;

#[repr(C)]
struct RawInputDevice {
    usage_page: u16,
    usage: u16,
    flags: u32,
    target: *mut c_void,
}

#[repr(C)]
struct RawInputHeader {
    dw_type: u32,
    dw_size: u32,
    h_device: HANDLE,
    w_param: usize,
}

#[repr(C)]
struct RawMouse {
    us_flags: u16,
    _padding: u16,
    us_button_flags: u16,
    us_button_data: u16,
    ul_raw_buttons: u32,
    l_last_x: i32,
    l_last_y: i32,
    ul_extra_information: u32,
}

#[repr(C)]
struct RawInput {
    header: RawInputHeader,
    mouse: RawMouse,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<WndProc>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[link(name = "user32")]
extern "system" {
    fn SetWindowsHookExW(id_hook: i32, proc: Option<HookProc>, module: HINSTANCE, thread_id: u32) -> HHOOK;
    fn CallNextHookEx(hook: HHOOK, code: i32, wparam: usize, lparam: isize) -> isize;
    fn UnhookWindowsHookEx(hook: HHOOK) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, filter_min: u32, filter_max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: *mut c_void, filter_min: u32, filter_max: u32, remove: u32) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostThreadMessageW(thread_id: u32, message: u32, wparam: usize, lparam: isize) -> i32;
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn GetModuleHandleW(name: *const u16) -> HMODULE;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn RegisterClassW(wnd_class: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: HINSTANCE,
        param: *mut c_void,
    ) -> *mut c_void;
    fn GetMessageTime() -> i32;
    fn RegisterRawInputDevices(devices: *const RawInputDevice, count: u32, size: u32) -> i32;
    fn GetRawInputData(
        raw_input: HRAWINPUT,
        command: u32,
        data: *mut c_void,
        size: *mut u32,
        header_size: u32,
    ) -> u32;
    fn GetRawInputDeviceInfoW(
        device: HANDLE,
        command: u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> u32;
}


#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> HANDLE;
    fn CreateEventW(attributes: *const c_void, manual_reset: i32, initial_state: i32, name: *const u16) -> HANDLE;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> HANDLE;
    fn SetEvent(event: HANDLE) -> i32;
    fn WaitForSingleObject(handle: HANDLE, milliseconds: u32) -> u32;
    fn GetCurrentThreadId() -> u32;
    fn GetLastError() -> u32;
    fn GetCurrentProcess() -> HANDLE;
    fn CloseHandle(handle: HANDLE) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: HANDLE, desired_access: u32, token: *mut HANDLE) -> i32;
    fn GetTokenInformation(
        token: HANDLE,
        information_class: u32,
        information: *mut c_void,
        information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: *mut c_void,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show_cmd: i32,
    ) -> HINSTANCE;
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    LButton,
    RButton,
    MButton,
    XButton1,
    XButton2,
}

impl Button {
    const ALL: [Button; 5] = [
        Button::LButton,
        Button::RButton,
        Button::MButton,
        Button::XButton1,
        Button::XButton2,
    ];

    fn parse(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("LButton") {
            Some(Button::LButton)
        } else if name.eq_ignore_ascii_case("RButton") {
            Some(Button::RButton)
        } else if name.eq_ignore_ascii_case("MButton") {
            Some(Button::MButton)
        } else if name.eq_ignore_ascii_case("XButton1") {
            Some(Button::XButton1)
        } else if name.eq_ignore_ascii_case("XButton2") {
            Some(Button::XButton2)
        } else {
            None
        }
    }

    fn index(self) -> usize {
        match self {
            Button::LButton => 0,
            Button::RButton => 1,
            Button::MButton => 2,
            Button::XButton1 => 3,
            Button::XButton2 => 4,
        }
    }

    fn input_flags(self, down: bool) -> (u32, u32) {
        match self {
            Button::LButton => {
                if down {
                    (MOUSEEVENTF_LEFTDOWN, 0)
                } else {
                    (MOUSEEVENTF_LEFTUP, 0)
                }
            }
            Button::RButton => {
                if down {
                    (MOUSEEVENTF_RIGHTDOWN, 0)
                } else {
                    (MOUSEEVENTF_RIGHTUP, 0)
                }
            }
            Button::MButton => {
                if down {
                    (MOUSEEVENTF_MIDDLEDOWN, 0)
                } else {
                    (MOUSEEVENTF_MIDDLEUP, 0)
                }
            }
            Button::XButton1 => {
                if down {
                    (MOUSEEVENTF_XDOWN, XBUTTON1)
                } else {
                    (MOUSEEVENTF_XUP, XBUTTON1)
                }
            }
            Button::XButton2 => {
                if down {
                    (MOUSEEVENTF_XDOWN, XBUTTON2)
                } else {
                    (MOUSEEVENTF_XUP, XBUTTON2)
                }
            }
        }
    }
}

/// What to do with a physical button event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// Not configured: leave the event untouched.
    Pass,
    /// Consume the event without generating anything.
    Disabled,
    /// Replace the button with another one.
    Button(Button),
}

type Mapping = [Target; 5];
type PartialMapping = [Option<Target>; 5];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceKind {
    Mouse,
    Touchpad,
    /// The device could not be identified. Only the global section applies.
    Unknown,
}

impl DeviceKind {
    fn index(self) -> usize {
        match self {
            DeviceKind::Mouse => 0,
            DeviceKind::Touchpad => 1,
            DeviceKind::Unknown => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DeviceConfig {
    /// `[Remapping]`: applies to every device.
    global: Mapping,
    /// `[Mouse]`: overrides the global section for mice.
    mouse: Mapping,
    /// `[Touchpad]`: overrides the global section for touchpads.
    touchpad: Mapping,
    /// Substrings used to identify a touchpad from its raw input device name.
    touchpad_patterns: Vec<String>,
}

impl DeviceConfig {
    fn is_empty(&self) -> bool {
        self.global.iter().all(|target| *target == Target::Pass)
            && self.mouse.iter().all(|target| *target == Target::Pass)
            && self.touchpad.iter().all(|target| *target == Target::Pass)
    }
}

fn config_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    Some(dir.join("config.ini"))
}

fn load_config() -> DeviceConfig {
    let empty = DeviceConfig {
        global: [Target::Pass; 5],
        mouse: [Target::Pass; 5],
        touchpad: [Target::Pass; 5],
        touchpad_patterns: default_touchpad_patterns(),
    };
    let Some(path) = config_path() else {
        return empty;
    };
    let Ok(bytes) = fs::read(path) else {
        return empty;
    };
    // Accept UTF-8 (with or without BOM) and tolerate legacy ANSI files.
    let text = String::from_utf8_lossy(&bytes);
    parse_config(text.strip_prefix('\u{feff}').unwrap_or(&text))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Global,
    Mouse,
    Touchpad,
    Devices,
    Other,
}

struct ParsedConfig {
    global: PartialMapping,
    mouse: PartialMapping,
    touchpad: PartialMapping,
    touchpad_patterns: Option<Vec<String>>,
}

impl ParsedConfig {
    const fn empty() -> Self {
        Self {
            global: [None; 5],
            mouse: [None; 5],
            touchpad: [None; 5],
            touchpad_patterns: None,
        }
    }
}

fn parse_config(text: &str) -> DeviceConfig {
    let mut parsed = ParsedConfig::empty();
    let mut section = Section::Other;

    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].trim();
            section = if name.eq_ignore_ascii_case("Remapping") {
                Section::Global
            } else if name.eq_ignore_ascii_case("Mouse") {
                Section::Mouse
            } else if name.eq_ignore_ascii_case("Touchpad") {
                Section::Touchpad
            } else if name.eq_ignore_ascii_case("Devices") {
                Section::Devices
            } else {
                Section::Other
            };
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        if section == Section::Devices {
            if key.eq_ignore_ascii_case("TouchpadMatch") {
                // Comma-separated: `;` and `#` already start a comment, so they
                // cannot separate entries here.
                let patterns: Vec<String> = value
                    .split(',')
                    .map(|pattern| pattern.trim().to_ascii_lowercase())
                    .filter(|pattern| !pattern.is_empty())
                    .collect();
                if !patterns.is_empty() {
                    parsed.touchpad_patterns = Some(patterns);
                }
            }
            continue;
        }

        let Some(source) = Button::parse(key) else {
            continue;
        };
        let target = if value.eq_ignore_ascii_case("Disabled")
            || value.eq_ignore_ascii_case("None")
        {
            Some(Target::Disabled)
        } else if let Some(button) = Button::parse(value) {
            // A self-mapping means "leave this button alone". In a device
            // section it explicitly overrides an inherited global mapping.
            Some(if button == source {
                Target::Pass
            } else {
                Target::Button(button)
            })
        } else {
            None
        };
        let Some(target) = target else {
            continue;
        };

        match section {
            Section::Global => parsed.global[source.index()] = Some(target),
            Section::Mouse => parsed.mouse[source.index()] = Some(target),
            Section::Touchpad => parsed.touchpad[source.index()] = Some(target),
            Section::Devices | Section::Other => {}
        }
    }

    let global: Mapping = std::array::from_fn(|i| parsed.global[i].unwrap_or(Target::Pass));
    let mouse: Mapping =
        std::array::from_fn(|i| parsed.mouse[i].or(parsed.global[i]).unwrap_or(Target::Pass));
    let touchpad: Mapping =
        std::array::from_fn(|i| parsed.touchpad[i].or(parsed.global[i]).unwrap_or(Target::Pass));
    let touchpad_patterns = parsed
        .touchpad_patterns
        .unwrap_or_else(default_touchpad_patterns);

    DeviceConfig {
        global,
        mouse,
        touchpad,
        touchpad_patterns,
    }
}

fn default_touchpad_patterns() -> Vec<String> {
    [
        "touchpad",
        "touch pad",
        "trackpad",
        "track pad",
        "syna",
        "synaptics",
        "elan",
        "alps",
        "cirque",
        "goodix",
        "focaltech",
        // Common touchpad vendor USB IDs. The raw input device name contains
        // the HID interface path, not always a human-readable product name.
        "vid_04f3", // ELAN
        "vid_06cb", // Synaptics
        "vid_044e", // Alps
        "vid_0488", // Cirque
        "vid_27c6", // Goodix
        "vid_2808", // FocalTech
        "vid_04b4", // Cypress
    ]
    .iter()
    .map(|pattern| (*pattern).to_string())
    .collect()
}

fn strip_comment(line: &str) -> &str {
    match line.find([';', '#']) {
        Some(index) => &line[..index],
        None => line,
    }
}

// ---------------------------------------------------------------------------
// Remapping state machine
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Down(Button),
    Up(Button),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DownAction {
    Pass,
    Swallow,
    Emit(Button),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpAction {
    Pass,
    Swallow,
    Emit(Button),
}

struct Mapper {
    /// Effective mappings indexed by `DeviceKind::index()`.
    mappings: [Mapping; 3],
    /// Number of physical sources currently mapped to each target button.
    /// Only the 0 -> 1 transition produces a synthetic button-down, and only
    /// the 1 -> 0 transition produces a synthetic button-up.
    held: [u8; 5],
    /// Whether the down event of each physical source was consumed.
    source_down: [bool; 5],
    /// Mapping chosen when the source went down. The matching up reuses it so
    /// a device change between down and up cannot leave a synthetic button
    /// pressed or release the wrong target.
    source_action: [Target; 5],
}

impl Mapper {
    const fn empty() -> Self {
        Mapper {
            mappings: [[Target::Pass; 5]; 3],
            held: [0; 5],
            source_down: [false; 5],
            source_action: [Target::Pass; 5],
        }
    }

    #[cfg(test)]
    fn new(mapping: Mapping) -> Self {
        Self::with_device_mappings(mapping, mapping, mapping)
    }

    fn with_device_mappings(global: Mapping, mouse: Mapping, touchpad: Mapping) -> Self {
        Mapper {
            mappings: [mouse, touchpad, global],
            ..Mapper::empty()
        }
    }

    fn mapping_for(&self, device: DeviceKind) -> &Mapping {
        &self.mappings[device.index()]
    }

    fn down(&mut self, source: Button, device: DeviceKind) -> DownAction {
        let action = self.mapping_for(device)[source.index()];

        // An unconfigured button is not tracked: its up must also pass.
        if action == Target::Pass {
            return DownAction::Pass;
        }

        // A repeated down without an up (driver glitch) must not create a
        // second synthetic down, or one up would leave it stuck.
        if self.source_down[source.index()] {
            return DownAction::Swallow;
        }
        self.source_down[source.index()] = true;
        self.source_action[source.index()] = action;

        match action {
            Target::Pass => DownAction::Pass,
            Target::Disabled => DownAction::Swallow,
            Target::Button(target) => {
                let count = &mut self.held[target.index()];
                if *count == 0 {
                    *count = 1;
                    DownAction::Emit(target)
                } else {
                    *count = count.saturating_add(1);
                    DownAction::Swallow
                }
            }
        }
    }

    fn up(&mut self, source: Button) -> UpAction {
        // No recorded down (for example, TinyMouse was started while the
        // button was already held): never swallow an unmatched up.
        if !self.source_down[source.index()] {
            return UpAction::Pass;
        }
        self.source_down[source.index()] = false;
        let action = std::mem::replace(&mut self.source_action[source.index()], Target::Pass);

        match action {
            Target::Pass => UpAction::Pass,
            Target::Disabled => UpAction::Swallow,
            Target::Button(target) => {
                let count = &mut self.held[target.index()];
                if *count == 0 {
                    return UpAction::Swallow;
                }
                *count -= 1;
                if *count == 0 {
                    UpAction::Emit(target)
                } else {
                    UpAction::Swallow
                }
            }
        }
    }

    /// Releases every target that is still logically down. Used on shutdown so
    /// no application is left with a permanently pressed button.
    fn release_all(&mut self, mut release: impl FnMut(Button)) {
        for button in Button::ALL {
            let count = &mut self.held[button.index()];
            if *count != 0 {
                *count = 0;
                release(button);
            }
        }
        self.source_down = [false; 5];
        self.source_action = [Target::Pass; 5];
    }
}

static mut MAPPER: Mapper = Mapper::empty();

// ---------------------------------------------------------------------------
// Raw Input device identification
// ---------------------------------------------------------------------------
//
// WH_MOUSE_LL does not report which device generated an event. A hidden
// message-only window receives WM_INPUT in parallel and maps the raw device
// handle to a name. The name is classified as touchpad or mouse. The low-level
// hook then uses the most recent matching raw button event (or the last device)
// to choose the device-specific section.
//
// This is a best-effort user-mode bridge: a kernel filter driver would be
// required for a guaranteed per-device mapping. See docs/RAW-INPUT-DRIVER.md.

static TOUCHPAD_PATTERNS: OnceLock<Vec<String>> = OnceLock::new();

fn device_kind_from_name(name: &str, patterns: &[String]) -> DeviceKind {
    let lower = name.to_ascii_lowercase();
    if patterns.iter().any(|pattern| lower.contains(pattern)) {
        DeviceKind::Touchpad
    } else {
        DeviceKind::Mouse
    }
}

unsafe fn classify_raw_device(handle: usize) -> DeviceKind {
    let mut size = 0u32;
    let first = GetRawInputDeviceInfoW(
        handle as HANDLE,
        RIDI_DEVICENAME,
        ptr::null_mut(),
        &mut size,
    );
    if first == u32::MAX || size == 0 {
        return DeviceKind::Unknown;
    }

    let mut buffer = vec![0u16; size as usize];
    let mut size = size;
    let copied = GetRawInputDeviceInfoW(
        handle as HANDLE,
        RIDI_DEVICENAME,
        buffer.as_mut_ptr() as *mut c_void,
        &mut size,
    );
    if copied == u32::MAX || copied == 0 {
        return DeviceKind::Unknown;
    }

    let len = (copied as usize).min(buffer.len());
    let name = String::from_utf16_lossy(&buffer[..len]);
    let name = name.trim_end_matches('\0');

    match TOUCHPAD_PATTERNS.get() {
        Some(patterns) => device_kind_from_name(name, patterns),
        None => {
            let defaults = default_touchpad_patterns();
            device_kind_from_name(name, &defaults)
        }
    }
}

const DEVICE_CACHE_SIZE: usize = 16;

const RAW_BUTTON_FLAGS: [(u16, Button, bool); 10] = [
    (RI_MOUSE_LEFT_BUTTON_DOWN, Button::LButton, true),
    (RI_MOUSE_LEFT_BUTTON_UP, Button::LButton, false),
    (RI_MOUSE_RIGHT_BUTTON_DOWN, Button::RButton, true),
    (RI_MOUSE_RIGHT_BUTTON_UP, Button::RButton, false),
    (RI_MOUSE_MIDDLE_BUTTON_DOWN, Button::MButton, true),
    (RI_MOUSE_MIDDLE_BUTTON_UP, Button::MButton, false),
    (RI_MOUSE_BUTTON_4_DOWN, Button::XButton1, true),
    (RI_MOUSE_BUTTON_4_UP, Button::XButton1, false),
    (RI_MOUSE_BUTTON_5_DOWN, Button::XButton2, true),
    (RI_MOUSE_BUTTON_5_UP, Button::XButton2, false),
];

struct RawState {
    last_device: DeviceKind,
    last_button_device: [[DeviceKind; 2]; 5],
    last_button_time: [[u32; 2]; 5],
    cache: [(usize, DeviceKind); DEVICE_CACHE_SIZE],
    cache_len: usize,
    next_slot: usize,
}

impl RawState {
    const fn empty() -> Self {
        RawState {
            last_device: DeviceKind::Unknown,
            last_button_device: [[DeviceKind::Unknown; 2]; 5],
            last_button_time: [[0; 2]; 5],
            cache: [(0, DeviceKind::Unknown); DEVICE_CACHE_SIZE],
            cache_len: 0,
            next_slot: 0,
        }
    }

    fn device_for_handle(&mut self, handle: usize) -> DeviceKind {
        for entry in &self.cache[..self.cache_len] {
            if entry.0 == handle {
                return entry.1;
            }
        }

        let kind = unsafe { classify_raw_device(handle) };
        if self.cache_len < DEVICE_CACHE_SIZE {
            self.cache[self.cache_len] = (handle, kind);
            self.cache_len += 1;
        } else {
            self.cache[self.next_slot] = (handle, kind);
            self.next_slot = (self.next_slot + 1) % DEVICE_CACHE_SIZE;
        }
        kind
    }

    /// Record a raw input event. Movement-only events still update the last
    /// device, which is the fallback when the hook event arrives first.
    fn observe(&mut self, device: DeviceKind, button_flags: u16, time: u32) {
        self.last_device = device;
        for (flag, button, down) in RAW_BUTTON_FLAGS {
            if button_flags & flag != 0 {
                let slot = usize::from(down);
                self.last_button_device[button.index()][slot] = device;
                self.last_button_time[button.index()][slot] = time;
            }
        }
    }

    fn device_for(&self, button: Button, down: bool, hook_time: u32) -> DeviceKind {
        let slot = usize::from(down);
        let raw_device = self.last_button_device[button.index()][slot];
        let raw_time = self.last_button_time[button.index()][slot];

        if raw_device != DeviceKind::Unknown && hook_time.saturating_sub(raw_time) <= 100 {
            raw_device
        } else {
            self.last_device
        }
    }
}

static mut RAW_STATE: RawState = RawState::empty();

unsafe extern "system" fn raw_window_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    if msg == WM_INPUT {
        let mut input: RawInput = std::mem::zeroed();
        let mut size = size_of::<RawInput>() as u32;
        let copied = GetRawInputData(
            lparam as HRAWINPUT,
            RID_INPUT,
            &mut input as *mut _ as *mut c_void,
            &mut size,
            size_of::<RawInputHeader>() as u32,
        );

        if copied != u32::MAX
            && copied >= size_of::<RawInputHeader>() as u32
            && input.header.dw_type == RIM_TYPEMOUSE
        {
            let state = &mut *ptr::addr_of_mut!(RAW_STATE);
            let device = state.device_for_handle(input.header.h_device as usize);
            state.observe(device, input.mouse.us_button_flags, GetMessageTime() as u32);
        }
    }

    // DefWindowProc must run for WM_INPUT so the system can clean up.
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_raw_input_window() -> Option<*mut c_void> {
    let instance = GetModuleHandleW(ptr::null());
    let class_name = wide("TinyMouseRawInputWindow");
    let window_name = wide("TinyMouse Raw Input");

    let wnd_class = WndClassW {
        style: 0,
        lpfn_wnd_proc: Some(raw_window_proc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: instance,
        h_icon: ptr::null_mut(),
        h_cursor: ptr::null_mut(),
        hbr_background: ptr::null_mut(),
        lpsz_menu_name: ptr::null(),
        lpsz_class_name: class_name.as_ptr(),
    };
    if RegisterClassW(&wnd_class) == 0 {
        return None;
    }

    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        window_name.as_ptr(),
        0,
        0,
        0,
        0,
        0,
        (-3isize) as *mut c_void, // HWND_MESSAGE
        ptr::null_mut(),
        instance,
        ptr::null_mut(),
    );
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd)
    }
}

unsafe fn register_raw_input(hwnd: *mut c_void) -> bool {
    let device = RawInputDevice {
        usage_page: 0x01,
        usage: 0x02,
        flags: RIDEV_INPUTSINK,
        target: hwnd,
    };
    RegisterRawInputDevices(&device, 1, size_of::<RawInputDevice>() as u32) != 0
}

/// Work handed from the time-critical hook callback to the sender thread.
enum SendAction {
    Button(Button, bool),
    Stop,
}

static SENDER: OnceLock<Sender<SendAction>> = OnceLock::new();

/// Queue without blocking on the input path. The unbounded channel never waits
/// for the worker; it only allocates a small node (button events are sparse).
fn enqueue(action: SendAction) {
    if let Some(sender) = SENDER.get() {
        let _ = sender.send(action);
    }
}

fn decode(message: u32, mouse_data: u32) -> Option<Event> {
    match message {
        WM_LBUTTONDOWN => Some(Event::Down(Button::LButton)),
        WM_LBUTTONUP => Some(Event::Up(Button::LButton)),
        WM_RBUTTONDOWN => Some(Event::Down(Button::RButton)),
        WM_RBUTTONUP => Some(Event::Up(Button::RButton)),
        WM_MBUTTONDOWN => Some(Event::Down(Button::MButton)),
        WM_MBUTTONUP => Some(Event::Up(Button::MButton)),
        WM_XBUTTONDOWN => match mouse_data >> 16 {
            XBUTTON1 => Some(Event::Down(Button::XButton1)),
            XBUTTON2 => Some(Event::Down(Button::XButton2)),
            _ => None,
        },
        WM_XBUTTONUP => match mouse_data >> 16 {
            XBUTTON1 => Some(Event::Up(Button::XButton1)),
            XBUTTON2 => Some(Event::Up(Button::XButton2)),
            _ => None,
        },
        _ => None,
    }
}

fn is_button_message(message: u32) -> bool {
    matches!(
        message,
        WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_XBUTTONDOWN
            | WM_XBUTTONUP
    )
}

// ---------------------------------------------------------------------------
// Hook
// ---------------------------------------------------------------------------

unsafe extern "system" fn mouse_proc(code: i32, wparam: usize, lparam: isize) -> isize {
    let pass = || CallNextHookEx(ptr::null_mut(), code, wparam, lparam);
    let swallow = || 1;

    if code < 0 {
        return pass();
    }

    // This hook is called for every mouse message, so reject movement, wheel
    // and other events before touching the hook structure.
    let message = wparam as u32;
    if !is_button_message(message) {
        return pass();
    }

    let info = &*(lparam as *const MsllHookStruct);

    // Synthetic input must flow through unchanged. This is what prevents
    // recursion, double remapping and duplicate clicks.
    if info.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0 {
        return pass();
    }

    let Some(event) = decode(message, info.mouse_data) else {
        return pass();
    };

    let mapper = &mut *ptr::addr_of_mut!(MAPPER);

    // Configured and disabled physical events are consumed here, before the
    // system forwards them to the rest of the hook chain or to any window. The
    // replacement, when there is one, is injected later by the sender thread.
    match event {
        Event::Down(source) => {
            let device = {
                let state = &*ptr::addr_of!(RAW_STATE);
                state.device_for(source, true, info.time)
            };
            match mapper.down(source, device) {
                DownAction::Pass => pass(),
                DownAction::Swallow => swallow(),
                DownAction::Emit(target) => {
                    // Never inject from the hook thread: queue and return now.
                    enqueue(SendAction::Button(target, true));
                    swallow()
                }
            }
        }
        Event::Up(source) => match mapper.up(source) {
            UpAction::Pass => pass(),
            UpAction::Swallow => swallow(),
            UpAction::Emit(target) => {
                enqueue(SendAction::Button(target, false));
                swallow()
            }
        },
    }
}

unsafe fn send_button(button: Button, down: bool) -> bool {
    let (flags, data) = button.input_flags(down);
    let input = Input {
        kind: INPUT_MOUSE,
        mouse: MouseInput {
            dx: 0,
            dy: 0,
            mouse_data: data,
            flags,
            time: 0,
            extra_info: 0,
        },
    };
    SendInput(1, &input, size_of::<Input>() as i32) == 1
}

/// Dedicated sender thread. `SendInput` is deliberately kept out of the hook
/// callback so the original event is consumed immediately.
fn sender_worker(receiver: Receiver<SendAction>) {
    while let Ok(action) = receiver.recv() {
        match action {
            SendAction::Button(button, down) => {
                let _ = unsafe { send_button(button, down) };
            }
            SendAction::Stop => break,
        }
    }
}

unsafe fn release_held_buttons() {
    let mapper = &mut *ptr::addr_of_mut!(MAPPER);
    mapper.release_all(|button| enqueue(SendAction::Button(button, false)));
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

/// True when the current process token is elevated. `IsUserAnAdmin` is not
/// enough: it also returns true for an administrator running with a filtered
/// (non-elevated) token.
fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }

        let mut elevation = TokenElevation {
            token_is_elevated: 0,
        };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TOKEN_ELEVATION,
            &mut elevation as *mut _ as *mut c_void,
            size_of::<TokenElevation>() as u32,
            &mut returned,
        );
        CloseHandle(token);

        ok != 0 && elevation.token_is_elevated != 0
    }
}

/// Relaunch the executable through the UAC consent prompt. The extra argument
/// marks the new process so a failed elevation cannot create a launch loop.
fn relaunch_elevated(argument: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };

    let operation = wide("runas");
    let file = wide_os(exe.as_os_str());
    let parameters = wide(argument);
    let directory = wide_os(dir.as_os_str());

    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            parameters.as_ptr(),
            directory.as_ptr(),
            SW_SHOWNORMAL,
        )
    };
    result as isize > 32
}

const EXIT_EVENT_NAME: &str = "Local\\TinyMouse.Exit";

/// Used by close.vbs (`TinyMouse.exe --close`): wakes the running instance so
/// it can release held buttons and remove the hook before exiting.
unsafe fn signal_running_instance() {
    let name = wide(EXIT_EVENT_NAME);
    let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
    if !event.is_null() {
        SetEvent(event);
        // The handle closes when this short-lived helper process exits.
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().collect();

    if args
        .iter()
        .skip(1)
        .any(|argument| argument.as_os_str() == OsStr::new("--close"))
    {
        unsafe { signal_running_instance() };
        return;
    }

    // Read the config before asking for elevation. An empty or missing config
    // is a normal "nothing to do" exit and must not trigger a UAC prompt.
    let config = load_config();
    if config.is_empty() {
        return;
    }

    // A non-elevated low-level hook does not receive input aimed at elevated
    // windows. Relaunch once through UAC. The marker prevents a launch loop
    // when the user cancels the prompt or elevation fails.
    if !is_elevated() {
        let attempted = args
            .iter()
            .skip(1)
            .any(|argument| argument.as_os_str() == OsStr::new("--elevated"));
        if !attempted {
            let _ = relaunch_elevated("--elevated");
        }
        return;
    }

    // A second instance would remap every physical press twice, so only one
    // TinyMouse process per desktop session is allowed.
    let mutex_name = wide("Local\\TinyMouse.SingleInstance");
    let mutex = unsafe { CreateMutexW(ptr::null(), 0, mutex_name.as_ptr()) };
    if mutex.is_null() {
        // Without the guard a second instance could remap every press twice.
        return;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }

    // The sender thread is created before the hook so the callback can always
    // hand off work immediately.
    let (sender, receiver) = mpsc::channel();
    let worker = match std::thread::Builder::new()
        .name("tinymouse-send".into())
        .stack_size(128 * 1024)
        .spawn(move || sender_worker(receiver))
    {
        Ok(handle) => handle,
        Err(_) => return,
    };
    let _ = SENDER.set(sender);

    let _ = TOUCHPAD_PATTERNS.set(config.touchpad_patterns);

    unsafe {
        MAPPER = Mapper::with_device_mappings(config.global, config.mouse, config.touchpad);

        // Raw Input (WM_INPUT) is a separate path that user mode cannot block.
        // The hidden window only identifies the device; the hook still performs
        // the remapping. If a kernel filter driver is ever added, it must be
        // attached before this hook and configured through the interface
        // documented in docs/RAW-INPUT-DRIVER.md.
        let raw_window = create_raw_input_window();
        if let Some(hwnd) = raw_window {
            let _ = register_raw_input(hwnd);
        }

        let hook = SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(mouse_proc),
            GetModuleHandleW(ptr::null()),
            0,
        );
        if hook.is_null() {
            enqueue(SendAction::Stop);
            let _ = worker.join();
            return;
        }

        // Force the thread message queue into existence before advertising the
        // exit event, otherwise an immediate close signal could be lost.
        let mut msg: Msg = std::mem::zeroed();
        PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);

        let event_name = wide(EXIT_EVENT_NAME);
        let exit_event = CreateEventW(ptr::null(), 0, 0, event_name.as_ptr());
        if !exit_event.is_null() {
            let thread_id = GetCurrentThreadId();
            let handle = exit_event as usize;
            // Idle helper thread: it waits on the named event with zero CPU
            // usage and posts WM_QUIT to the hook thread when close.vbs runs.
            let _ = std::thread::Builder::new()
                .name("tinymouse-close".into())
                .stack_size(128 * 1024)
                .spawn(move || {
                    if WaitForSingleObject(handle as HANDLE, INFINITE) == 0 {
                        PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
                    }
                });
        }

        // The hook and the hidden Raw Input window are dispatched through this
        // thread's message queue, so the thread must pump and dispatch messages.
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }

        // Remove the hook first: no further events can reach the state machine.
        // Then let the sender thread drain pending events and release anything
        // still held, so no application is left with a pressed button.
        UnhookWindowsHookEx(hook);
        release_held_buttons();
        enqueue(SendAction::Stop);
        let _ = worker.join();
    }
}

// ---------------------------------------------------------------------------
// Tests (configuration and state machine; no hooks are installed)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(source: Button) -> Target {
        parse_config("[Remapping]\nRButton=XButton1").global[source.index()]
    }

    fn mapped(button: Button) -> Target {
        Target::Button(button)
    }

    #[test]
    fn parses_simple_mapping() {
        assert_eq!(mapping(Button::RButton), mapped(Button::XButton1));
        assert_eq!(mapping(Button::LButton), Target::Pass);
    }

    #[test]
    fn parses_multiple_mappings() {
        let map = parse_config(
            "[Remapping]\n\
             RButton=XButton1\n\
             MButton=RButton\n\
             XButton1=MButton\n",
        );
        assert_eq!(map.global[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(map.global[Button::MButton.index()], mapped(Button::RButton));
        assert_eq!(map.global[Button::XButton1.index()], mapped(Button::MButton));
    }

    #[test]
    fn parses_disabled_buttons() {
        let map = parse_config(
            "[Remapping]\n\
             MButton=Disabled\n\
             XButton2=None\n\
             RButton=disabled\n",
        );
        assert_eq!(map.global[Button::MButton.index()], Target::Disabled);
        assert_eq!(map.global[Button::XButton2.index()], Target::Disabled);
        assert_eq!(map.global[Button::RButton.index()], Target::Disabled);
    }

    #[test]
    fn ignores_comments_spaces_and_case() {
        let map = parse_config(
            "\u{feff}; comment\n\
             [ remapping ] ; section\n\
             # another comment\n\
             \tRButton = XButton1  ; trailing\n\
             LButton=XBUTTON2\n",
        );
        assert_eq!(map.global[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(map.global[Button::LButton.index()], mapped(Button::XButton2));
    }

    #[test]
    fn ignores_invalid_lines_and_self_mappings() {
        let map = parse_config(
            "[Remapping]\n\
             RButton=NotAButton\n\
             MButton=MButton\n\
             Foo=XButton1\n\
             this is not an assignment\n\
             XButton2=XButton2\n\
             LButton=XButton1\n",
        );
        assert_eq!(map.global[Button::RButton.index()], Target::Pass);
        assert_eq!(map.global[Button::MButton.index()], Target::Pass);
        assert_eq!(map.global[Button::XButton1.index()], Target::Pass);
        assert_eq!(map.global[Button::XButton2.index()], Target::Pass);
        assert_eq!(map.global[Button::LButton.index()], mapped(Button::XButton1));
    }

    #[test]
    fn ignores_other_sections() {
        let map = parse_config("[Other]\nRButton=XButton1\n");
        assert!(map.global.iter().all(|target| *target == Target::Pass));
    }

    #[test]
    fn last_duplicate_wins() {
        let map = parse_config("[Remapping]\nRButton=XButton1\nRButton=MButton\n");
        assert_eq!(map.global[Button::RButton.index()], mapped(Button::MButton));
    }

    #[test]
    fn mouse_and_touchpad_sections_override_global() {
        let config = parse_config(
            "[Remapping]\n\
             RButton=XButton1\n\
             MButton=Disabled\n\
             [Mouse]\n\
             RButton=MButton\n\
             [Touchpad]\n\
             XButton1=XButton2\n",
        );
        assert_eq!(config.global[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(config.mouse[Button::RButton.index()], mapped(Button::MButton));
        assert_eq!(config.mouse[Button::MButton.index()], Target::Disabled);
        assert_eq!(config.touchpad[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(
            config.touchpad[Button::XButton1.index()],
            mapped(Button::XButton2)
        );
    }

    #[test]
    fn device_self_mapping_cancels_global_mapping() {
        let config = parse_config(
            "[Remapping]\nRButton=XButton1\n\
             [Touchpad]\nRButton=RButton\n",
        );
        assert_eq!(config.mouse[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(config.touchpad[Button::RButton.index()], Target::Pass);
    }

    #[test]
    fn device_sections_are_case_insensitive() {
        let config = parse_config("[mouse]\nRButton=XButton1\n[TOUCHPAD]\nLButton=XButton2\n");
        assert_eq!(config.mouse[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(
            config.touchpad[Button::LButton.index()],
            mapped(Button::XButton2)
        );
    }

    #[test]
    fn parses_touchpad_match_patterns() {
        let config = parse_config("[Devices]\nTouchpadMatch= VID_1234 , Custom Pad \n");
        assert_eq!(config.touchpad_patterns, vec!["vid_1234", "custom pad"]);
        // Device identification alone does not enable remapping.
        assert!(config.is_empty());
    }

    #[test]
    fn empty_touchpad_match_keeps_defaults() {
        let config = parse_config("[Devices]\nTouchpadMatch=\n");
        assert!(config
            .touchpad_patterns
            .iter()
            .any(|pattern| pattern == "synaptics"));
    }

    #[test]
    fn classifies_touchpad_names() {
        let patterns = default_touchpad_patterns();
        assert_eq!(
            device_kind_from_name(r"\\?\HID#VID_04F3&PID_3140#8&1", &patterns),
            DeviceKind::Touchpad
        );
        assert_eq!(
            device_kind_from_name(r"\\?\HID#VID_046D&PID_C077", &patterns),
            DeviceKind::Mouse
        );
    }

    #[test]
    fn classifies_with_custom_patterns() {
        let patterns = vec!["my pad".to_string()];
        assert_eq!(
            device_kind_from_name("Acme MY PAD 2000", &patterns),
            DeviceKind::Touchpad
        );
        assert_eq!(
            device_kind_from_name("Logitech mouse", &patterns),
            DeviceKind::Mouse
        );
    }

    #[test]
    fn press_and_release_once() {
        let mut mapper = Mapper::new([
            Target::Pass,
            mapped(Button::XButton1),
            Target::Pass,
            Target::Pass,
            Target::Pass,
        ]);
        assert_eq!(mapper.down(Button::RButton, DeviceKind::Mouse), DownAction::Emit(Button::XButton1));
        assert_eq!(mapper.down(Button::RButton, DeviceKind::Mouse), DownAction::Swallow);
        assert_eq!(mapper.up(Button::RButton), UpAction::Emit(Button::XButton1));
        assert_eq!(mapper.up(Button::RButton), UpAction::Pass);
    }

    #[test]
    fn unconfigured_buttons_pass_through() {
        let mut mapper = Mapper::new([
            Target::Pass,
            mapped(Button::XButton1),
            Target::Pass,
            Target::Pass,
            Target::Pass,
        ]);
        assert_eq!(mapper.down(Button::LButton, DeviceKind::Mouse), DownAction::Pass);
        assert_eq!(mapper.up(Button::LButton), UpAction::Pass);
        assert_eq!(mapper.down(Button::XButton2, DeviceKind::Mouse), DownAction::Pass);
        assert_eq!(mapper.up(Button::XButton2), UpAction::Pass);
    }

    #[test]
    fn disabled_buttons_are_swallowed() {
        let mut mapper = Mapper::new([
            Target::Disabled,
            Target::Pass,
            Target::Pass,
            Target::Pass,
            Target::Pass,
        ]);
        assert_eq!(mapper.down(Button::LButton, DeviceKind::Mouse), DownAction::Swallow);
        assert_eq!(mapper.down(Button::LButton, DeviceKind::Mouse), DownAction::Swallow);
        assert_eq!(mapper.up(Button::LButton), UpAction::Swallow);
        assert_eq!(mapper.up(Button::LButton), UpAction::Pass);
    }

    #[test]
    fn two_sources_to_one_target_share_one_down() {
        let mut mapper = Mapper::new([
            mapped(Button::XButton1),
            mapped(Button::XButton1),
            Target::Pass,
            Target::Pass,
            Target::Pass,
        ]);
        assert_eq!(mapper.down(Button::LButton, DeviceKind::Mouse), DownAction::Emit(Button::XButton1));
        assert_eq!(mapper.down(Button::RButton, DeviceKind::Mouse), DownAction::Swallow);
        assert_eq!(mapper.up(Button::LButton), UpAction::Swallow);
        assert_eq!(mapper.up(Button::RButton), UpAction::Emit(Button::XButton1));
    }

    #[test]
    fn device_sections_choose_mapping_per_event() {
        // RButton (index 1) maps differently on each device; global passes.
        let mut mapper = Mapper::with_device_mappings(
            [Target::Pass; 5],
            [
                Target::Pass,
                mapped(Button::XButton1),
                Target::Pass,
                Target::Pass,
                Target::Pass,
            ],
            [
                Target::Pass,
                mapped(Button::MButton),
                Target::Pass,
                Target::Pass,
                Target::Pass,
            ],
        );

        assert_eq!(
            mapper.down(Button::RButton, DeviceKind::Touchpad),
            DownAction::Emit(Button::MButton)
        );
        assert_eq!(mapper.up(Button::RButton), UpAction::Emit(Button::MButton));
        assert_eq!(
            mapper.down(Button::RButton, DeviceKind::Mouse),
            DownAction::Emit(Button::XButton1)
        );
        assert_eq!(mapper.up(Button::RButton), UpAction::Emit(Button::XButton1));
    }

    #[test]
    fn device_switch_between_down_and_up_keeps_target() {
        let mut mapper = Mapper::with_device_mappings(
            [Target::Pass; 5],
            [
                Target::Pass,
                mapped(Button::XButton1),
                Target::Pass,
                Target::Pass,
                Target::Pass,
            ],
            [Target::Pass; 5],
        );

        // The down is classified as a mouse; the device cache changes before
        // the up. The up must still release the target chosen at down.
        assert_eq!(
            mapper.down(Button::RButton, DeviceKind::Mouse),
            DownAction::Emit(Button::XButton1)
        );
        assert_eq!(mapper.up(Button::RButton), UpAction::Emit(Button::XButton1));
    }

    #[test]
    fn unknown_device_uses_global_mapping() {
        let mut mapper = Mapper::with_device_mappings(
            [
                Target::Pass,
                mapped(Button::XButton2),
                Target::Pass,
                Target::Pass,
                Target::Pass,
            ],
            [Target::Pass; 5],
            [Target::Pass; 5],
        );

        assert_eq!(
            mapper.down(Button::RButton, DeviceKind::Unknown),
            DownAction::Emit(Button::XButton2)
        );
        assert_eq!(mapper.up(Button::RButton), UpAction::Emit(Button::XButton2));
    }

    #[test]
    fn touchpad_mapping_leaves_mouse_unconfigured() {
        let mut mapper = Mapper::with_device_mappings(
            [Target::Pass; 5],
            [Target::Pass; 5],
            [
                Target::Pass,
                mapped(Button::XButton1),
                Target::Pass,
                Target::Pass,
                Target::Pass,
            ],
        );

        assert_eq!(mapper.down(Button::RButton, DeviceKind::Mouse), DownAction::Pass);
        assert_eq!(mapper.up(Button::RButton), UpAction::Pass);
        assert_eq!(
            mapper.down(Button::RButton, DeviceKind::Touchpad),
            DownAction::Emit(Button::XButton1)
        );
        assert_eq!(mapper.up(Button::RButton), UpAction::Emit(Button::XButton1));
    }

    #[test]
    fn shutdown_releases_held_buttons() {
        let mut mapper = Mapper::new([
            Target::Pass,
            mapped(Button::XButton1),
            Target::Pass,
            Target::Pass,
            Target::Pass,
        ]);
        assert_eq!(mapper.down(Button::RButton, DeviceKind::Mouse), DownAction::Emit(Button::XButton1));

        let mut released = Vec::new();
        mapper.release_all(|button| released.push(button));

        assert_eq!(released, vec![Button::XButton1]);
        assert_eq!(mapper.up(Button::RButton), UpAction::Pass);
    }

    #[test]
    fn shutdown_ignores_disabled_and_passed_buttons() {
        let mut mapper = Mapper::new([
            Target::Disabled,
            mapped(Button::XButton1),
            Target::Pass,
            Target::Pass,
            Target::Pass,
        ]);
        assert_eq!(mapper.down(Button::LButton, DeviceKind::Mouse), DownAction::Swallow);
        assert_eq!(mapper.down(Button::RButton, DeviceKind::Mouse), DownAction::Emit(Button::XButton1));

        let mut released = Vec::new();
        mapper.release_all(|button| released.push(button));

        assert_eq!(released, vec![Button::XButton1]);
    }

    #[test]
    fn decodes_xbuttons_and_ignores_unknown_data() {
        assert_eq!(
            decode(WM_XBUTTONDOWN, 1 << 16),
            Some(Event::Down(Button::XButton1))
        );
        assert_eq!(
            decode(WM_XBUTTONUP, 2 << 16),
            Some(Event::Up(Button::XButton2))
        );
        assert_eq!(decode(WM_XBUTTONDOWN, 3 << 16), None);
        assert_eq!(decode(0x0200, 0), None);
    }

    #[test]
    fn synthetic_flags_are_correct() {
        assert_eq!(Button::LButton.input_flags(true), (MOUSEEVENTF_LEFTDOWN, 0));
        assert_eq!(Button::LButton.input_flags(false), (MOUSEEVENTF_LEFTUP, 0));
        assert_eq!(Button::RButton.input_flags(true), (MOUSEEVENTF_RIGHTDOWN, 0));
        assert_eq!(Button::RButton.input_flags(false), (MOUSEEVENTF_RIGHTUP, 0));
        assert_eq!(Button::MButton.input_flags(true), (MOUSEEVENTF_MIDDLEDOWN, 0));
        assert_eq!(Button::MButton.input_flags(false), (MOUSEEVENTF_MIDDLEUP, 0));
        assert_eq!(
            Button::XButton1.input_flags(true),
            (MOUSEEVENTF_XDOWN, XBUTTON1)
        );
        assert_eq!(
            Button::XButton1.input_flags(false),
            (MOUSEEVENTF_XUP, XBUTTON1)
        );
        assert_eq!(
            Button::XButton2.input_flags(true),
            (MOUSEEVENTF_XDOWN, XBUTTON2)
        );
        assert_eq!(
            Button::XButton2.input_flags(false),
            (MOUSEEVENTF_XUP, XBUTTON2)
        );
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn win32_layouts_match_x64_abi() {
        use std::mem::offset_of;

        assert_eq!(size_of::<Input>(), 40);
        assert_eq!(offset_of!(Input, mouse), 8);
        assert_eq!(offset_of!(MouseInput, mouse_data), 8);
        assert_eq!(offset_of!(MouseInput, flags), 12);
        assert_eq!(offset_of!(MouseInput, extra_info), 24);

        assert_eq!(size_of::<MsllHookStruct>(), 32);
        assert_eq!(offset_of!(MsllHookStruct, mouse_data), 8);
        assert_eq!(offset_of!(MsllHookStruct, flags), 12);
        assert_eq!(offset_of!(MsllHookStruct, extra_info), 24);

        assert_eq!(size_of::<Msg>(), 48);
        assert_eq!(offset_of!(Msg, wparam), 16);
        assert_eq!(offset_of!(Msg, lparam), 24);

        assert_eq!(size_of::<RawInputDevice>(), 16);
        assert_eq!(offset_of!(RawInputDevice, flags), 4);
        assert_eq!(offset_of!(RawInputDevice, target), 8);

        assert_eq!(size_of::<RawInputHeader>(), 24);
        assert_eq!(offset_of!(RawInputHeader, h_device), 8);
        assert_eq!(offset_of!(RawInputHeader, w_param), 16);

        assert_eq!(size_of::<RawMouse>(), 24);
        assert_eq!(offset_of!(RawMouse, us_button_flags), 4);
        assert_eq!(offset_of!(RawMouse, us_button_data), 6);
        assert_eq!(offset_of!(RawMouse, ul_raw_buttons), 8);
        assert_eq!(offset_of!(RawMouse, ul_extra_information), 20);

        assert_eq!(size_of::<RawInput>(), 48);
        assert_eq!(offset_of!(RawInput, mouse), 24);

        assert_eq!(size_of::<WndClassW>(), 72);
        assert_eq!(offset_of!(WndClassW, lpfn_wnd_proc), 8);
        assert_eq!(offset_of!(WndClassW, h_instance), 24);
        assert_eq!(offset_of!(WndClassW, lpsz_class_name), 64);
    }
}

