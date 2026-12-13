//! TinyMouse - a minimal global mouse button remapper for Windows 11.
//!
//! It reads `config.ini` from the folder that contains the executable, installs
//! a `WH_MOUSE_LL` hook for the current desktop session and stays silent until
//! the process is terminated. There is no window, console, tray icon, network
//! access, telemetry or persistent state.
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

const ERROR_ALREADY_EXISTS: u32 = 183;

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

#[link(name = "user32")]
extern "system" {
    fn SetWindowsHookExW(id_hook: i32, proc: Option<HookProc>, module: HINSTANCE, thread_id: u32) -> HHOOK;
    fn CallNextHookEx(hook: HHOOK, code: i32, wparam: usize, lparam: isize) -> isize;
    fn UnhookWindowsHookEx(hook: HHOOK) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, filter_min: u32, filter_max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: *mut c_void, filter_min: u32, filter_max: u32, remove: u32) -> i32;
    fn PostThreadMessageW(thread_id: u32, message: u32, wparam: usize, lparam: isize) -> i32;
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn GetModuleHandleW(name: *const u16) -> HMODULE;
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

fn config_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    Some(dir.join("config.ini"))
}

fn load_mapping() -> Mapping {
    let Some(path) = config_path() else {
        return [Target::Pass; 5];
    };
    let Ok(bytes) = fs::read(path) else {
        return [Target::Pass; 5];
    };
    // Accept UTF-8 (with or without BOM) and tolerate legacy ANSI files.
    let text = String::from_utf8_lossy(&bytes);
    parse_config(text.strip_prefix('\u{feff}').unwrap_or(&text))
}

fn parse_config(text: &str) -> Mapping {
    let mut mapping: Mapping = [Target::Pass; 5];
    let mut in_remapping = false;

    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_remapping = section.eq_ignore_ascii_case("Remapping");
            continue;
        }

        if !in_remapping {
            continue;
        }

        let Some((source, target)) = line.split_once('=') else {
            continue;
        };
        let Some(source) = Button::parse(source.trim()) else {
            continue;
        };
        let target = target.trim();

        if target.eq_ignore_ascii_case("Disabled") || target.eq_ignore_ascii_case("None") {
            mapping[source.index()] = Target::Disabled;
        } else if let Some(button) = Button::parse(target) {
            // A self-mapping is a no-op; storing it would only add work.
            mapping[source.index()] = if button == source {
                Target::Pass
            } else {
                Target::Button(button)
            };
        }
        // Unknown target names are ignored, leaving any previous valid value.
    }

    mapping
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
    mapping: Mapping,
    /// Number of physical sources currently mapped to each target button.
    /// Only the 0 -> 1 transition produces a synthetic button-down, and only
    /// the 1 -> 0 transition produces a synthetic button-up.
    held: [u8; 5],
    /// Whether the down event of each physical source was consumed.
    source_down: [bool; 5],
}

impl Mapper {
    const fn empty() -> Self {
        Mapper {
            mapping: [Target::Pass; 5],
            held: [0; 5],
            source_down: [false; 5],
        }
    }

    fn new(mapping: Mapping) -> Self {
        Mapper {
            mapping,
            ..Mapper::empty()
        }
    }

    fn down(&mut self, source: Button) -> DownAction {
        match self.mapping[source.index()] {
            Target::Pass => return DownAction::Pass,
            Target::Disabled => {
                self.source_down[source.index()] = true;
                return DownAction::Swallow;
            }
            Target::Button(target) => {
                // A repeated down without an up (driver glitch) must not create
                // a second synthetic down, or one up would leave it stuck.
                if self.source_down[source.index()] {
                    return DownAction::Swallow;
                }
                self.source_down[source.index()] = true;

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

        match self.mapping[source.index()] {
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
    }
}

static mut MAPPER: Mapper = Mapper::empty();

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
        Event::Down(source) => match mapper.down(source) {
            DownAction::Pass => pass(),
            DownAction::Swallow => swallow(),
            DownAction::Emit(target) => {
                // Never inject from the hook thread: queue and return now.
                enqueue(SendAction::Button(target, true));
                swallow()
            }
        },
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
    if std::env::args_os()
        .skip(1)
        .any(|argument| argument.as_os_str() == OsStr::new("--close"))
    {
        unsafe { signal_running_instance() };
        return;
    }

    // A second instance would remap every physical press twice, so only one
    // TinyMouse process per desktop session is allowed.
    let mutex_name = wide("Local\\TinyMouse.SingleInstance");
    let mutex = unsafe { CreateMutexW(ptr::null(), 0, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }

    let mapping = load_mapping();
    if mapping.iter().all(|target| *target == Target::Pass) {
        // No valid mapping: stay out of the way instead of keeping a useless
        // background process alive.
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

    unsafe {
        MAPPER = Mapper::new(mapping);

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

        // The hook is dispatched through this thread's message queue, so the
        // thread must pump messages even though it owns no window.
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {}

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
        parse_config("[Remapping]\nRButton=XButton1")[source.index()]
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
        assert_eq!(map[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(map[Button::MButton.index()], mapped(Button::RButton));
        assert_eq!(map[Button::XButton1.index()], mapped(Button::MButton));
    }

    #[test]
    fn parses_disabled_buttons() {
        let map = parse_config(
            "[Remapping]\n\
             MButton=Disabled\n\
             XButton2=None\n\
             RButton=disabled\n",
        );
        assert_eq!(map[Button::MButton.index()], Target::Disabled);
        assert_eq!(map[Button::XButton2.index()], Target::Disabled);
        assert_eq!(map[Button::RButton.index()], Target::Disabled);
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
        assert_eq!(map[Button::RButton.index()], mapped(Button::XButton1));
        assert_eq!(map[Button::LButton.index()], mapped(Button::XButton2));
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
        assert_eq!(map[Button::RButton.index()], Target::Pass);
        assert_eq!(map[Button::MButton.index()], Target::Pass);
        assert_eq!(map[Button::XButton1.index()], Target::Pass);
        assert_eq!(map[Button::XButton2.index()], Target::Pass);
        assert_eq!(map[Button::LButton.index()], mapped(Button::XButton1));
    }

    #[test]
    fn ignores_other_sections() {
        let map = parse_config("[Other]\nRButton=XButton1\n");
        assert!(map.iter().all(|target| *target == Target::Pass));
    }

    #[test]
    fn last_duplicate_wins() {
        let map = parse_config("[Remapping]\nRButton=XButton1\nRButton=MButton\n");
        assert_eq!(map[Button::RButton.index()], mapped(Button::MButton));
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
        assert_eq!(mapper.down(Button::RButton), DownAction::Emit(Button::XButton1));
        assert_eq!(mapper.down(Button::RButton), DownAction::Swallow);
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
        assert_eq!(mapper.down(Button::LButton), DownAction::Pass);
        assert_eq!(mapper.up(Button::LButton), UpAction::Pass);
        assert_eq!(mapper.down(Button::XButton2), DownAction::Pass);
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
        assert_eq!(mapper.down(Button::LButton), DownAction::Swallow);
        assert_eq!(mapper.down(Button::LButton), DownAction::Swallow);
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
        assert_eq!(mapper.down(Button::LButton), DownAction::Emit(Button::XButton1));
        assert_eq!(mapper.down(Button::RButton), DownAction::Swallow);
        assert_eq!(mapper.up(Button::LButton), UpAction::Swallow);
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
        assert_eq!(mapper.down(Button::RButton), DownAction::Emit(Button::XButton1));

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
        assert_eq!(mapper.down(Button::LButton), DownAction::Swallow);
        assert_eq!(mapper.down(Button::RButton), DownAction::Emit(Button::XButton1));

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
    }
}
