//! TinyMouse Setup - instalador, desinstalador y reinstalador ligero.
//!
//! La interfaz es Win32 nativa (sin frameworks externos) y sigue las páginas
//! declaradas en `installer-config.ini` o, si TinyMouse ya está instalado, en
//! `uninstaller-config.ini`. Ambas configuraciones y el paquete `payload.7z` se
//! incrustan al compilar. Las páginas pueden extraer el paquete en
//! `install-location` o borrar una carpeta, con una barra de progreso por
//! archivo.
//!
//! El manifiesto PE que genera `build.rs` pide elevación si
//! `admin-permissions-required=True`; además se comprueba el token real al
//! arrancar y, si no está elevado, el proceso termina sin mostrar nada.

#![windows_subsystem = "windows"]

mod config;
mod extract;

use std::ffi::{c_void, OsStr};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use config::{CheckboxAction, ControlAction, InstallerConfig, PageOperation};
use extract::PAYLOAD;

const INSTALLER_CONFIG_NAME: &str = "installer-config.ini";
const UNINSTALLER_CONFIG_NAME: &str = "uninstaller-config.ini";
const INSTALLER_CONFIG_TEXT: &str = include_str!("../installer-config.ini");
const UNINSTALLER_CONFIG_TEXT: &str = include_str!("../uninstaller-config.ini");

// ---------------------------------------------------------------------------
// Win32 definitions
// ---------------------------------------------------------------------------

type HWND = *mut c_void;
type HINSTANCE = *mut c_void;
type HICON = *mut c_void;
type HCURSOR = *mut c_void;
type HFONT = *mut c_void;
type HBRUSH = *mut c_void;
type HDC = *mut c_void;
type HMENU = *mut c_void;
type HGDIOBJ = *mut c_void;
type HANDLE = *mut c_void;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;

const WM_CREATE: u32 = 0x0001;
const WM_DESTROY: u32 = 0x0002;
const WM_CLOSE: u32 = 0x0010;
const WM_TIMER: u32 = 0x0113;
const WM_SETFONT: u32 = 0x0030;
const WM_SETICON: u32 = 0x0080;
const WM_NCDESTROY: u32 = 0x0082;
const WM_COMMAND: u32 = 0x0111;
const WM_CTLCOLORBTN: u32 = 0x0135;
const WM_CTLCOLORSTATIC: u32 = 0x0138;

const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_UNCHECKED: usize = 0;
const BST_CHECKED: usize = 1;
const BN_CLICKED: u32 = 0;

const WS_OVERLAPPED: u32 = 0;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_MINIMIZEBOX: u32 = 0x0002_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;

const SS_LEFT: u32 = 0x0000;
const SS_NOPREFIX: u32 = 0x0080;
const BS_DEFPUSHBUTTON: u32 = 0x0001;
const BS_AUTOCHECKBOX: u32 = 0x0003;
const PBS_SMOOTH: u32 = 0x0001;

const PBM_SETPOS: u32 = 0x0402;
const PBM_SETRANGE32: u32 = 0x0406;

const SW_HIDE: i32 = 0;
const SW_SHOWNORMAL: i32 = 1;
const SW_SHOW: i32 = 5;

const ICON_SMALL: usize = 0;
const ICON_BIG: usize = 1;

const GWLP_USERDATA: i32 = -21;
const COLOR_WINDOW: i32 = 5;
const TRANSPARENT: i32 = 1;
const LOGPIXELSX: i32 = 88;
const SPI_GETWORKAREA: u32 = 0x0030;
const IDC_ARROW: usize = 32512;

const ICC_STANDARD_CLASSES: u32 = 0x4000;
const ICC_PROGRESS_CLASS: u32 = 0x0020;

const MB_OK: u32 = 0x0000_0000;
const MB_ICONERROR: u32 = 0x0000_0010;
const MB_ICONWARNING: u32 = 0x0000_0030;

const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_ELEVATION: u32 = 20;

const COLOR_TEXT: u32 = 0x0014_1414;
const COLOR_MUTED: u32 = 0x005A_5A5A;
const COLOR_WHITE: u32 = 0x00FF_FFFF;

const ID_TITLE: i32 = 100;
const ID_BODY: i32 = 101;
const ID_PROGRESS: i32 = 102;
const ID_STATUS: i32 = 103;
const ID_NEXT: i32 = 104;
const ID_CLOSE: i32 = 105;
const ID_BACK: i32 = 106;
const ID_CHECKBOX_BASE: i32 = 200;
const ID_PAGE_BUTTON_BASE: i32 = 300;

const WM_APP: u32 = 0x8000;
const WM_APP_START: u32 = WM_APP + 1;
const WM_APP_PROGRESS: u32 = WM_APP + 2;
const WM_APP_DONE: u32 = WM_APP + 3;
const WM_APP_ERROR: u32 = WM_APP + 4;
const WM_APP_QUIT: u32 = WM_APP + 5;
/// Timer used for `time.sleep(N)` in `when ...` rules.
const TIMER_DELAYED_ACTION: usize = 1;
/// Timer used for a standalone `time.sleep(N)` line inside a page.
const TIMER_PAGE_START: usize = 2;

#[repr(C)]
struct WndClassExW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: Option<WndProc>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: HICON,
    h_cursor: HCURSOR,
    hbr_background: HBRUSH,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: HICON,
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    time: u32,
    pt: Point,
    private: u32,
}

#[repr(C)]
struct CreateStructW {
    lp_create_params: *mut c_void,
    h_instance: HINSTANCE,
    h_menu: HMENU,
    hwnd_parent: HWND,
    cy: i32,
    cx: i32,
    y: i32,
    x: i32,
    style: i32,
    lpsz_name: *const u16,
    lpsz_class: *const u16,
    dw_ex_style: u32,
}

#[repr(C)]
struct InitCommonControlsEx {
    size: u32,
    icc: u32,
}

#[repr(C)]
struct TokenElevation {
    token_is_elevated: u32,
}

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

#[link(name = "user32")]
extern "system" {
    fn LoadIconW(hinstance: HINSTANCE, name: *const u16) -> HICON;
    fn LoadCursorW(hinstance: HINSTANCE, name: *const u16) -> HCURSOR;
    fn RegisterClassExW(wnd_class: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: HWND,
        menu: HMENU,
        instance: HINSTANCE,
        param: *mut c_void,
    ) -> HWND;
    fn ShowWindow(hwnd: HWND, command: i32) -> i32;
    fn UpdateWindow(hwnd: HWND) -> i32;
    fn DestroyWindow(hwnd: HWND) -> i32;
    fn DefWindowProcW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn GetMessageW(msg: *mut Msg, hwnd: HWND, filter_min: u32, filter_max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> LRESULT;
    fn IsDialogMessageW(hwnd: HWND, msg: *mut Msg) -> i32;
    fn SetTimer(
        hwnd: HWND,
        id_event: usize,
        elapse: u32,
        timer_func: Option<unsafe extern "system" fn(HWND, u32, usize, u32)>,
    ) -> usize;
    fn KillTimer(hwnd: HWND, id_event: usize) -> i32;
    fn PostMessageW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> i32;
    fn SendMessageW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn PostQuitMessage(exit_code: i32);
    fn SetWindowTextW(hwnd: HWND, text: *const u16) -> i32;
    fn SetWindowLongPtrW(hwnd: HWND, index: i32, value: isize) -> isize;
    fn GetWindowLongPtrW(hwnd: HWND, index: i32) -> isize;
    fn SetFocus(hwnd: HWND) -> HWND;
    fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
    fn GetClientRect(hwnd: HWND, rect: *mut Rect) -> i32;
    fn MoveWindow(hwnd: HWND, x: i32, y: i32, width: i32, height: i32, repaint: i32) -> i32;
    fn AdjustWindowRectEx(rect: *mut Rect, style: u32, menu: i32, ex_style: u32) -> i32;
    fn SystemParametersInfoW(action: u32, param: u32, data: *mut c_void, flags: u32) -> i32;
    fn MessageBoxW(hwnd: HWND, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn GetDC(hwnd: HWND) -> HDC;
    fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
    fn GetDeviceCaps(hdc: HDC, index: i32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike_out: u32,
        char_set: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face_name: *const u16,
    ) -> HFONT;
    fn DeleteObject(object: HGDIOBJ) -> i32;
    fn CreateSolidBrush(color: u32) -> HBRUSH;
    fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    fn SetTextColor(hdc: HDC, color: u32) -> u32;
}

#[link(name = "comctl32")]
extern "system" {
    fn InitCommonControlsEx(controls: *const InitCommonControlsEx) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: HWND,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show_cmd: i32,
    ) -> HINSTANCE;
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

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
    fn GetCurrentProcess() -> HANDLE;
    fn CloseHandle(handle: HANDLE) -> i32;
}

// ---------------------------------------------------------------------------
// Utilidades
// ---------------------------------------------------------------------------

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn set_text(hwnd: HWND, text: &str) {
    let text = wide(text);
    SetWindowTextW(hwnd, text.as_ptr());
}

unsafe fn show_window(hwnd: HWND, visible: bool) {
    ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
}

unsafe fn show_message(owner: HWND, title: &str, text: &str, kind: u32) {
    let text = wide(text);
    let title = wide(title);
    MessageBoxW(owner, text.as_ptr(), title.as_ptr(), kind);
}

fn embedded_config(name: &str) -> Option<&'static str> {
    if name.eq_ignore_ascii_case(INSTALLER_CONFIG_NAME) {
        Some(INSTALLER_CONFIG_TEXT)
    } else if name.eq_ignore_ascii_case(UNINSTALLER_CONFIG_NAME) {
        Some(UNINSTALLER_CONFIG_TEXT)
    } else {
        None
    }
}

/// Loads the embedded configuration. Global rules
/// `if <ruta> exists: goto <config>` switch to another embedded configuration
/// (for example the uninstaller when TinyMouse is already installed).
fn load_config() -> Result<InstallerConfig, String> {
    let mut name = INSTALLER_CONFIG_NAME.to_string();
    let mut visited: Vec<String> = Vec::new();
    for _ in 0..8 {
        if visited.iter().any(|other| other.eq_ignore_ascii_case(&name)) {
            return Err(format!("Ciclo en las condiciones if exists (goto {name})."));
        }
        visited.push(name.clone());
        let Some(text) = embedded_config(&name) else {
            return Err(format!(
                "No hay ninguna configuración incrustada llamada '{name}'."
            ));
        };
        let config = InstallerConfig::parse(text)
            .map_err(|message| format!("Error en {name}:\n\n{message}"))?;
        let next = config.goto_if_exists.iter().find_map(|rule| {
            let expanded = config::resolve_path(&rule.path).ok()?;
            Path::new(&expanded)
                .exists()
                .then(|| rule.config.clone())
        });
        match next {
            Some(target) => name = target,
            None => return Ok(config),
        }
    }
    Err("Demasiadas redirecciones en las condiciones if exists.".to_string())
}

/// True when the current process token is elevated.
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

/// Quotes one argument for a Windows command line.
fn quote_arg(arg: &str) -> String {
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat('\\').take(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat('\\').take(backslashes));
                quoted.push(ch);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat('\\').take(backslashes * 2));
    quoted.push('"');
    quoted
}

fn resolve_action_path(raw: &str) -> Result<String, String> {
    config::resolve_path(raw)
}

/// Runs a configured checkbox action. `admin-run` starts `.vbs` scripts with
/// `wscript.exe ... --elevated` (the scripts skip their own UAC relaunch) and
/// any other file with the `runas` verb. `open` uses the default handler.
fn perform_action(action: &CheckboxAction) -> Result<(), String> {
    match action {
        CheckboxAction::AdminRun(raw) => {
            let path_text = resolve_action_path(raw)?;
            admin_run(Path::new(&path_text))
        }
        CheckboxAction::Open(raw) => {
            let path_text = resolve_action_path(raw)?;
            open_path(Path::new(&path_text))
        }
    }
}

fn admin_run(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("No se encontró '{}'.", path.display()));
    }
    let is_vbs = path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("vbs"));

    let (file, parameters, directory) = if is_vbs {
        let wscript_text = config::resolve_path(r"%SystemRoot%\System32\wscript.exe")
            .unwrap_or_else(|_| r"C:\Windows\System32\wscript.exe".to_string());
        let wscript = PathBuf::from(wscript_text);
        if !wscript.is_file() {
            return Err("No se encontró wscript.exe en System32.".to_string());
        }
        let path_text = path.to_string_lossy();
        // startup-add.vbs, startup-remove.vbs and close.vbs relaunch
        // themselves through UAC unless they receive --elevated. The installer
        // is already elevated, so pass the flag to avoid a second prompt.
        let arguments = format!("//B //Nologo {} --elevated", quote_arg(&path_text));
        (
            wscript,
            Some(arguments),
            path.parent().map(Path::to_path_buf),
        )
    } else {
        (path.to_path_buf(), None, path.parent().map(Path::to_path_buf))
    };

    unsafe {
        let operation = wide("runas");
        let file_wide = wide_os(file.as_os_str());
        let parameters_wide = parameters.as_deref().map(wide);
        let directory_wide = directory.as_deref().map(|dir| wide_os(dir.as_os_str()));
        let result = ShellExecuteW(
            ptr::null_mut(),
            operation.as_ptr(),
            file_wide.as_ptr(),
            parameters_wide.as_ref().map_or(ptr::null(), |value| value.as_ptr()),
            directory_wide.as_ref().map_or(ptr::null(), |value| value.as_ptr()),
            SW_HIDE,
        );
        if result as isize > 32 {
            Ok(())
        } else {
            Err(format!(
                "No se pudo ejecutar '{}' como administrador (código {}).",
                path.display(),
                result as isize
            ))
        }
    }
}

fn open_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("No se encontró '{}'.", path.display()));
    }
    unsafe {
        let operation = wide("open");
        let file_wide = wide_os(path.as_os_str());
        let result = ShellExecuteW(
            ptr::null_mut(),
            operation.as_ptr(),
            file_wide.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
        if result as isize > 32 {
            Ok(())
        } else {
            Err(format!(
                "No se pudo abrir '{}' (código {}).",
                path.display(),
                result as isize
            ))
        }
    }
}

fn progress_label(operation: Option<&PageOperation>, done: usize, total: usize) -> String {
    let verb = match operation {
        Some(PageOperation::Delete(_)) => "Eliminando archivos…",
        _ => "Extrayendo archivos…",
    };
    if total == 0 {
        verb.to_string()
    } else {
        format!("{verb} {done} de {total}")
    }
}

// ---------------------------------------------------------------------------
// Ventana y estado de la interfaz
// ---------------------------------------------------------------------------

struct WindowState {
    config: InstallerConfig,
    install_dir: PathBuf,
    hwnd: HWND,
    hinstance: HINSTANCE,
    dpi: u32,
    title_font: HFONT,
    body_font: HFONT,
    ui_font: HFONT,
    status_font: HFONT,
    white_brush: HBRUSH,
    title: HWND,
    body: HWND,
    progress: HWND,
    status: HWND,
    next: HWND,
    back: HWND,
    close: HWND,
    checkboxes: Vec<HWND>,
    buttons: Vec<HWND>,
    active_page: usize,
    installing: bool,
    progress_finished: bool,
    finishing: bool,
    pending_action: Option<ControlAction>,
    worker_error: Arc<Mutex<Option<String>>>,
}

impl WindowState {
    fn new(
        config: InstallerConfig,
        install_dir: PathBuf,
        dpi: u32,
        hinstance: HINSTANCE,
    ) -> Self {
        Self {
            config,
            install_dir,
            hwnd: ptr::null_mut(),
            hinstance,
            dpi,
            title_font: ptr::null_mut(),
            body_font: ptr::null_mut(),
            ui_font: ptr::null_mut(),
            status_font: ptr::null_mut(),
            white_brush: ptr::null_mut(),
            title: ptr::null_mut(),
            body: ptr::null_mut(),
            progress: ptr::null_mut(),
            status: ptr::null_mut(),
            next: ptr::null_mut(),
            back: ptr::null_mut(),
            close: ptr::null_mut(),
            checkboxes: Vec::new(),
            buttons: Vec::new(),
            active_page: 0,
            installing: false,
            progress_finished: false,
            finishing: false,
            pending_action: None,
            worker_error: Arc::new(Mutex::new(None)),
        }
    }

    fn scale(&self, value: i32) -> i32 {
        ((value as f32 * self.dpi as f32 / 96.0).round() as i32).max(1)
    }

    unsafe fn make_font(&self, points: i32, weight: i32) -> HFONT {
        let height = -((points as f32 * self.dpi as f32 / 72.0).round() as i32).max(1);
        let face = wide("Segoe UI");
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            face.as_ptr(),
        )
    }

    unsafe fn create_child(&self, class: &str, text: &str, style: u32, id: i32) -> HWND {
        let class = wide(class);
        let text = wide(text);
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | style,
            0,
            0,
            0,
            0,
            self.hwnd,
            id as isize as HMENU,
            self.hinstance,
            ptr::null_mut(),
        )
    }

    unsafe fn init_controls(&mut self) {
        self.title_font = self.make_font(20, 600);
        self.body_font = self.make_font(11, 400);
        self.ui_font = self.make_font(10, 400);
        self.status_font = self.make_font(9, 400);
        self.white_brush = CreateSolidBrush(COLOR_WHITE);

        self.title = self.create_child("STATIC", "", SS_LEFT | SS_NOPREFIX, ID_TITLE);
        self.body = self.create_child("STATIC", "", SS_LEFT | SS_NOPREFIX, ID_BODY);
        self.progress = self.create_child("msctls_progress32", "", PBS_SMOOTH, ID_PROGRESS);
        self.status = self.create_child("STATIC", "", SS_LEFT | SS_NOPREFIX, ID_STATUS);
        self.next = self.create_child(
            "BUTTON",
            "Siguiente",
            WS_TABSTOP | BS_DEFPUSHBUTTON,
            ID_NEXT,
        );
        self.back = self.create_child(
            "BUTTON",
            "Atrás",
            WS_TABSTOP | BS_DEFPUSHBUTTON,
            ID_BACK,
        );
        self.close = self.create_child(
            "BUTTON",
            "Cerrar",
            WS_TABSTOP | BS_DEFPUSHBUTTON,
            ID_CLOSE,
        );

        let checkbox_count = self
            .config
            .pages
            .iter()
            .map(|page| page.checkboxes.len())
            .max()
            .unwrap_or(0);
        self.checkboxes = Vec::with_capacity(checkbox_count);
        for index in 0..checkbox_count {
            let checkbox = self.create_child(
                "BUTTON",
                "",
                WS_TABSTOP | BS_AUTOCHECKBOX,
                ID_CHECKBOX_BASE + index as i32,
            );
            self.checkboxes.push(checkbox);
        }

        let button_count = self
            .config
            .pages
            .iter()
            .map(|page| page.buttons.len())
            .max()
            .unwrap_or(0);
        self.buttons = Vec::with_capacity(button_count);
        for index in 0..button_count {
            let button = self.create_child(
                "BUTTON",
                "",
                WS_TABSTOP | BS_DEFPUSHBUTTON,
                ID_PAGE_BUTTON_BASE + index as i32,
            );
            self.buttons.push(button);
        }

        let set_font = |control: HWND, font: HFONT| {
            if !control.is_null() && !font.is_null() {
                SendMessageW(control, WM_SETFONT, font as usize, 1);
            }
        };
        set_font(self.title, self.title_font);
        set_font(self.body, self.body_font);
        set_font(self.status, self.status_font);
        set_font(self.next, self.ui_font);
        set_font(self.back, self.ui_font);
        set_font(self.close, self.ui_font);
        for &checkbox in &self.checkboxes {
            set_font(checkbox, self.ui_font);
        }
        for &button in &self.buttons {
            set_font(button, self.ui_font);
        }

        self.show_page(0);
    }

    unsafe fn relayout(&self) {
        let mut client = Rect::default();
        GetClientRect(self.hwnd, &mut client);
        let width = client.right.max(1);
        let height = client.bottom.max(1);

        let margin = self.scale(32);
        let button_width = self.scale(108);
        let button_height = self.scale(34);
        let button_y = height - self.scale(30) - button_height;
        let content_width = (width - margin * 2).max(1);
        let page = &self.config.pages[self.active_page];
        // Las páginas de solo botones (el menú del desinstalador) pueden tener
        // un título largo que necesita dos líneas.
        let title_height = if page.text.is_none()
            && !page.progressbar
            && page.checkboxes.is_empty()
            && !page.buttons.is_empty()
        {
            self.scale(78)
        } else {
            self.scale(42)
        };

        MoveWindow(
            self.title,
            margin,
            self.scale(28),
            content_width,
            title_height,
            1,
        );
        MoveWindow(
            self.body,
            margin,
            self.scale(86),
            content_width,
            (button_y - self.scale(86) - self.scale(18)).max(self.scale(40)),
            1,
        );
        MoveWindow(
            self.progress,
            margin,
            self.scale(92),
            content_width,
            self.scale(22),
            1,
        );
        MoveWindow(
            self.status,
            margin,
            self.scale(124),
            content_width,
            self.scale(22),
            1,
        );
        for (index, &checkbox) in self.checkboxes.iter().enumerate() {
            MoveWindow(
                checkbox,
                margin,
                self.scale(94) + index as i32 * self.scale(36),
                content_width,
                self.scale(26),
                1,
            );
        }

        let custom_width = self.scale(220);
        let custom_height = self.scale(38);
        let custom_gap = self.scale(12);
        let custom_x = ((width - custom_width) / 2).max(margin);
        let custom_y = self.scale(124);
        for (index, &button) in self.buttons.iter().enumerate() {
            MoveWindow(
                button,
                custom_x,
                custom_y + index as i32 * (custom_height + custom_gap),
                custom_width,
                custom_height,
                1,
            );
        }

        let close_x = width - margin - button_width;
        let next_x = if page.close_button && page.next_button {
            close_x - self.scale(12) - button_width
        } else {
            close_x
        };
        MoveWindow(self.close, close_x, button_y, button_width, button_height, 1);
        MoveWindow(self.next, next_x, button_y, button_width, button_height, 1);
        MoveWindow(self.back, margin, button_y, button_width, button_height, 1);
    }

    unsafe fn show_page(&mut self, index: usize) {
        KillTimer(self.hwnd, TIMER_DELAYED_ACTION);
        KillTimer(self.hwnd, TIMER_PAGE_START);
        self.pending_action = None;
        self.active_page = index;
        self.installing = false;
        self.progress_finished = false;
        self.finishing = false;

        let page = &self.config.pages[index];
        set_text(self.title, page.title.as_deref().unwrap_or(""));
        show_window(self.title, true);

        if let Some(text) = page.text.as_deref() {
            set_text(self.body, text);
            show_window(self.body, true);
        } else {
            show_window(self.body, false);
        }

        show_window(self.progress, page.progressbar);
        show_window(self.status, page.progressbar);
        if page.progressbar {
            SendMessageW(self.progress, PBM_SETRANGE32, 0, 1);
            SendMessageW(self.progress, PBM_SETPOS, 0, 0);
            let label = match &page.operation {
                Some(PageOperation::Delete(_)) => "Preparando la eliminación…",
                Some(PageOperation::InstallPayload) => "Preparando la extracción…",
                None => "Preparando…",
            };
            set_text(self.status, label);
        }

        show_window(self.next, page.next_button);
        EnableWindow(self.next, 1);
        show_window(self.back, page.back_button);
        EnableWindow(self.back, 1);
        show_window(self.close, page.close_button);
        EnableWindow(self.close, 1);

        for (checkbox_index, &checkbox) in self.checkboxes.iter().enumerate() {
            if let Some(data) = page.checkboxes.get(checkbox_index) {
                set_text(checkbox, &data.label);
                SendMessageW(
                    checkbox,
                    BM_SETCHECK,
                    if data.checked { BST_CHECKED } else { BST_UNCHECKED },
                    0,
                );
                show_window(checkbox, true);
                EnableWindow(checkbox, 1);
            } else {
                show_window(checkbox, false);
            }
        }

        for (button_index, &button) in self.buttons.iter().enumerate() {
            if let Some(data) = page.buttons.get(button_index) {
                set_text(button, &data.label);
                show_window(button, true);
                EnableWindow(button, 1);
            } else {
                show_window(button, false);
            }
        }

        self.relayout();

        if page.close_button {
            SetFocus(self.close);
        } else if page.next_button {
            SetFocus(self.next);
        } else if page.back_button {
            SetFocus(self.back);
        } else if !page.buttons.is_empty() {
            if let Some(&button) = self.buttons.first() {
                SetFocus(button);
            }
        } else {
            SetFocus(self.hwnd);
        }

        let operation = page.operation.clone();
        let initial_delay = page.initial_delay;
        if operation.is_some() {
            match initial_delay {
                Some(delay) if !delay.is_zero() => {
                    let millis = delay.as_millis().min(u32::MAX as u128) as u32;
                    if SetTimer(self.hwnd, TIMER_PAGE_START, millis.max(1), None) == 0 {
                        PostMessageW(self.hwnd, WM_APP_START, 0, 0);
                    }
                }
                _ => {
                    PostMessageW(self.hwnd, WM_APP_START, 0, 0);
                }
            }
        }
    }

    unsafe fn start_operation(&mut self) {
        if self.installing || self.progress_finished {
            return;
        }
        let Some(operation) = self.config.pages[self.active_page].operation.clone() else {
            return;
        };
        self.installing = true;
        self.worker_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();

        let target = match operation {
            PageOperation::InstallPayload => None,
            PageOperation::Delete(raw) => match config::resolve_path(&raw) {
                Ok(resolved) => Some(PathBuf::from(resolved)),
                Err(message) => {
                    self.installing = false;
                    if let Ok(mut slot) = self.worker_error.lock() {
                        *slot = Some(message);
                    }
                    PostMessageW(self.hwnd, WM_APP_ERROR, 0, 0);
                    return;
                }
            },
        };
        let hwnd_address = self.hwnd as usize;
        let install_dir = self.install_dir.clone();
        let error_slot = Arc::clone(&self.worker_error);

        std::thread::spawn(move || {
            let hwnd = hwnd_address as HWND;
            let progress = |done: usize, total: usize| unsafe {
                PostMessageW(hwnd, WM_APP_PROGRESS, done, total as LPARAM);
            };
            let result = match target {
                Some(path) => extract::delete_path(&path, progress),
                None => extract::extract_payload(PAYLOAD, &install_dir, progress),
            };
            match result {
                Ok(_) => unsafe {
                    PostMessageW(hwnd, WM_APP_DONE, 0, 0);
                },
                Err(message) => {
                    if let Ok(mut slot) = error_slot.lock() {
                        *slot = Some(message);
                    }
                    unsafe {
                        PostMessageW(hwnd, WM_APP_ERROR, 0, 0);
                    }
                }
            }
        });
    }

    unsafe fn on_progress(&self, done: usize, total: usize) {
        let page = &self.config.pages[self.active_page];
        if !page.progressbar {
            return;
        }
        let high = total.max(1);
        SendMessageW(self.progress, PBM_SETRANGE32, 0, high as LPARAM);
        SendMessageW(
            self.progress,
            PBM_SETPOS,
            done.min(total) as WPARAM,
            0,
        );
        let label = progress_label(page.operation.as_ref(), done.min(total), total);
        set_text(self.status, &label);
    }

    unsafe fn run_control_action(&mut self, action: ControlAction) {
        match action {
            ControlAction::GoTo(number) => {
                self.finishing = false;
                EnableWindow(self.close, 1);
                if let Some(index) = self.config.page_index(number) {
                    self.show_page(index);
                }
            }
            ControlAction::Exit => {
                PostMessageW(self.hwnd, WM_APP_QUIT, 0, 0);
            }
            ControlAction::Delayed { delay, action } => {
                self.schedule_control_action(delay, *action);
            }
        }
    }

    /// Runs `action` after `delay` without blocking the message loop. Used by
    /// `when ...: time.sleep(N) ...` rules.
    unsafe fn schedule_control_action(&mut self, delay: Duration, action: ControlAction) {
        let millis = delay.as_millis().min(u32::MAX as u128) as u32;
        if millis == 0 {
            self.run_control_action(action);
            return;
        }
        KillTimer(self.hwnd, TIMER_DELAYED_ACTION);
        self.pending_action = Some(action);
        let timer = SetTimer(self.hwnd, TIMER_DELAYED_ACTION, millis.max(1), None);
        if timer == 0 {
            // Si no se pudo crear el temporizador, la acción no se pierde.
            if let Some(action) = self.pending_action.take() {
                self.run_control_action(action);
            }
        }
    }

    unsafe fn on_worker_done(&mut self) {
        if !self.installing {
            return;
        }
        self.installing = false;
        self.progress_finished = true;

        let action = self.config.pages[self.active_page]
            .on_progress_finish
            .clone();
        if let Some(action) = action {
            self.run_control_action(action);
        }
    }

    unsafe fn on_worker_error(&mut self) {
        self.installing = false;
        let message = self
            .worker_error
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .unwrap_or_else(|| "Error desconocido.".to_string());
        let task = match self.config.pages[self.active_page].operation {
            Some(PageOperation::Delete(_)) => "la desinstalación",
            _ => "la instalación",
        };
        let text = format!("No se pudo completar {task}.\n\n{message}");
        show_message(
            self.hwnd,
            "Instalador de TinyMouse",
            &text,
            MB_OK | MB_ICONERROR,
        );
        PostMessageW(self.hwnd, WM_APP_QUIT, 0, 0);
    }

    unsafe fn on_command(&mut self, id: i32, notification: u32) {
        if notification != BN_CLICKED {
            return;
        }
        if id == ID_NEXT {
            let action = self.config.pages[self.active_page].on_next_click.clone();
            if let Some(action) = action {
                self.run_control_action(action);
            }
        } else if id == ID_BACK {
            let action = self.config.pages[self.active_page].on_back_click.clone();
            if let Some(action) = action {
                self.run_control_action(action);
            }
        } else if id == ID_CLOSE {
            self.finish();
        } else if id >= ID_PAGE_BUTTON_BASE
            && id < ID_PAGE_BUTTON_BASE + self.buttons.len() as i32
        {
            let index = (id - ID_PAGE_BUTTON_BASE) as usize;
            let action = self.config.pages[self.active_page]
                .buttons
                .get(index)
                .and_then(|button| button.action.clone());
            if let Some(action) = action {
                self.run_control_action(action);
            }
        }
    }

    unsafe fn finish(&mut self) {
        if self.finishing {
            return;
        }
        self.finishing = true;
        EnableWindow(self.close, 0);

        let page = &self.config.pages[self.active_page];
        let mut actions = Vec::new();
        for (index, checkbox) in page.checkboxes.iter().enumerate() {
            if let Some(&hwnd) = self.checkboxes.get(index) {
                let checked = SendMessageW(hwnd, BM_GETCHECK, 0, 0) as usize == BST_CHECKED;
                if checked {
                    if let Some(action) = &checkbox.action {
                        actions.push(action.clone());
                    }
                }
            }
        }
        let close_action = page.on_close_click.clone();

        let mut errors = Vec::new();
        for action in &actions {
            if let Err(message) = perform_action(action) {
                errors.push(message);
            }
        }
        if !errors.is_empty() {
            let text = format!(
                "Algunas acciones no se pudieron completar:\n\n{}",
                errors.join("\n")
            );
            show_message(
                self.hwnd,
                "Instalador de TinyMouse",
                &text,
                MB_OK | MB_ICONWARNING,
            );
        }

        match close_action {
            Some(action) => self.run_control_action(action),
            None => {
                self.finishing = false;
                EnableWindow(self.close, 1);
            }
        }
    }
}

impl Drop for WindowState {
    fn drop(&mut self) {
        unsafe {
            for font in [self.title_font, self.body_font, self.ui_font, self.status_font] {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
            if !self.white_brush.is_null() {
                DeleteObject(self.white_brush);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Procedimiento de ventana
// ---------------------------------------------------------------------------

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
        if !pointer.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(pointer));
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_APP_QUIT {
        DestroyWindow(hwnd);
        return 0;
    }

    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    let state = if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    };

    match msg {
        WM_CREATE => {
            let create = &*(lparam as *const CreateStructW);
            let state = &mut *(create.lp_create_params as *mut WindowState);
            state.hwnd = hwnd;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lp_create_params as isize);
            state.init_controls();
            0
        }
        WM_COMMAND => {
            if let Some(state) = state {
                let id = (wparam & 0xFFFF) as i32;
                let notification = ((wparam >> 16) & 0xFFFF) as u32;
                state.on_command(id, notification);
            }
            0
        }
        WM_APP_START => {
            if let Some(state) = state {
                state.start_operation();
            }
            0
        }
        WM_APP_PROGRESS => {
            if let Some(state) = state {
                let total = usize::try_from(lparam).unwrap_or(0);
                state.on_progress(wparam, total);
            }
            0
        }
        WM_APP_DONE => {
            if let Some(state) = state {
                state.on_worker_done();
            }
            0
        }
        WM_APP_ERROR => {
            if let Some(state) = state {
                state.on_worker_error();
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_DELAYED_ACTION {
                KillTimer(hwnd, TIMER_DELAYED_ACTION);
                if let Some(state) = state {
                    if let Some(action) = state.pending_action.take() {
                        state.run_control_action(action);
                    }
                }
                return 0;
            }
            if wparam == TIMER_PAGE_START {
                KillTimer(hwnd, TIMER_PAGE_START);
                if let Some(state) = state {
                    state.start_operation();
                }
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            if let Some(state) = state {
                if state.installing && !state.progress_finished {
                    // La extracción no se puede cancelar desde la primera página.
                    return 0;
                }
                if state.config.pages[state.active_page].close_button {
                    state.finish();
                    return 0;
                }
            }
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_CTLCOLORSTATIC => {
            if let Some(state) = state {
                let hdc = wparam as HDC;
                SetBkMode(hdc, TRANSPARENT);
                if lparam == state.status as isize {
                    SetTextColor(hdc, COLOR_MUTED);
                } else {
                    SetTextColor(hdc, COLOR_TEXT);
                }
                return state.white_brush as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CTLCOLORBTN => {
            if let Some(state) = state {
                let hdc = wparam as HDC;
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLOR_TEXT);
                return state.white_brush as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------------------------------------------------------------------------
// Punto de entrada
// ---------------------------------------------------------------------------

fn main() {
    let config = match load_config() {
        Ok(config) => config,
        Err(text) => {
            unsafe {
                show_message(
                    ptr::null_mut(),
                    "Instalador de TinyMouse",
                    &text,
                    MB_OK | MB_ICONERROR,
                );
            }
            return;
        }
    };

    // El manifiesto ya pide UAC cuando admin-permissions-required=True; esta
    // comprobación es la que ordena `if admin-permissions-granted=False: exit`.
    if (config.admin_required || config.exit_without_admin) && !is_elevated() {
        return;
    }

    let install_dir = match config.resolve_install_dir() {
        Ok(path) => path,
        Err(message) => {
            let text = format!("No se pudo resolver install-location:\n\n{message}");
            unsafe {
                show_message(
                    ptr::null_mut(),
                    "Instalador de TinyMouse",
                    &text,
                    MB_OK | MB_ICONERROR,
                );
            }
            return;
        }
    };

    unsafe {
        run(config, install_dir);
    }
}

unsafe fn run(config: InstallerConfig, install_dir: PathBuf) {
    let controls = InitCommonControlsEx {
        size: size_of::<InitCommonControlsEx>() as u32,
        icc: ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES,
    };
    InitCommonControlsEx(&controls);

    let hinstance = GetModuleHandleW(ptr::null());
    let class_name = wide("TinyMouseSetupWindow");
    let icon = LoadIconW(hinstance, 1usize as *const u16);
    let cursor = LoadCursorW(ptr::null_mut(), IDC_ARROW as *const u16);

    let wnd_class = WndClassExW {
        cb_size: size_of::<WndClassExW>() as u32,
        style: 0x0002 | 0x0001, // CS_HREDRAW | CS_VREDRAW
        lpfn_wnd_proc: Some(window_proc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: hinstance,
        h_icon: icon,
        h_cursor: cursor,
        hbr_background: (COLOR_WINDOW + 1) as isize as HBRUSH,
        lpsz_menu_name: ptr::null(),
        lpsz_class_name: class_name.as_ptr(),
        h_icon_sm: icon,
    };
    if RegisterClassExW(&wnd_class) == 0 {
        show_message(
            ptr::null_mut(),
            "Instalador de TinyMouse",
            "No se pudo registrar la ventana del instalador.",
            MB_OK | MB_ICONERROR,
        );
        return;
    }

    let dpi = {
        let screen_dc = GetDC(ptr::null_mut());
        let value = GetDeviceCaps(screen_dc, LOGPIXELSX);
        ReleaseDC(ptr::null_mut(), screen_dc);
        if value > 0 {
            value as u32
        } else {
            96
        }
    };
    let scale = |value: i32| -> i32 {
        ((value as f32 * dpi as f32 / 96.0).round() as i32).max(1)
    };
    let client_width = scale(560);
    let client_height = scale(360);

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut frame = Rect {
        left: 0,
        top: 0,
        right: client_width,
        bottom: client_height,
    };
    AdjustWindowRectEx(&mut frame, style, 0, 0);
    let window_width = frame.right - frame.left;
    let window_height = frame.bottom - frame.top;

    let mut work_area = Rect::default();
    SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        &mut work_area as *mut _ as *mut c_void,
        0,
    );
    let x = work_area.left + ((work_area.right - work_area.left - window_width) / 2).max(0);
    let y = work_area.top + ((work_area.bottom - work_area.top - window_height) / 2).max(0);

    let state = Box::into_raw(Box::new(WindowState::new(
        config, install_dir, dpi, hinstance,
    )));
    let title_bar = wide(&(*state).config.titlebar);
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        title_bar.as_ptr(),
        style,
        x,
        y,
        window_width,
        window_height,
        ptr::null_mut(),
        ptr::null_mut(),
        hinstance,
        state as *mut c_void,
    );
    if hwnd.is_null() {
        drop(Box::from_raw(state));
        show_message(
            ptr::null_mut(),
            "Instalador de TinyMouse",
            "No se pudo crear la ventana del instalador.",
            MB_OK | MB_ICONERROR,
        );
        return;
    }

    SendMessageW(hwnd, WM_SETICON, ICON_SMALL, icon as LPARAM);
    SendMessageW(hwnd, WM_SETICON, ICON_BIG, icon as LPARAM);
    ShowWindow(hwnd, SW_SHOWNORMAL);
    UpdateWindow(hwnd);
    // La operación de la primera página (extracción o borrado) se programa
    // desde `show_page`, respetando el `time.sleep(N)` de la página.

    let mut message: Msg = std::mem::zeroed();
    while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {
        if IsDialogMessageW(hwnd, &mut message) == 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_command_line_arguments() {
        assert_eq!(quote_arg(r"C:\Tiny Mouse\a.vbs"), r#""C:\Tiny Mouse\a.vbs""#);
        assert_eq!(quote_arg(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quote_arg("a\"b"), r#""a\"b""#);
    }
}
