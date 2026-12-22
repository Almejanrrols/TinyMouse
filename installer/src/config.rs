//! Parser for `installer-config.ini` and `uninstaller-config.ini`.
//!
//! The installer embeds both configurations at compile time, so the executable
//! is self-contained. The accepted language is deliberately small: global
//! settings, `if <ruta> exists: goto <config>` redirections, `[PAGE N]`
//! sections, quoted titles/texts, the `%PROGRESSBAR%`, `%NEXTBUTTON%`,
//! `%BACKBUTTON%`, `%CLOSEBUTTON%`, `%CHECKBOX%` and `%BUTTON%` widgets, page operations
//! (`install-payload`, `delete=<ruta>`), page-level `time.sleep(N)` and
//! `when ...` rules that navigate between pages or exit, optionally after a
//! delay (`time.sleep(N)`).

use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallerConfig {
    pub admin_required: bool,
    /// `if admin-permissions-granted=False: exit`
    pub exit_without_admin: bool,
    /// Used by `build.rs` to embed the executable icon; not needed at runtime.
    #[allow(dead_code)]
    pub installer_icon: Option<String>,
    pub titlebar: String,
    pub install_location: String,
    /// `if <ruta> exists: goto <archivo.ini>` rules, evaluated in order.
    pub goto_if_exists: Vec<ExistsRule>,
    pub pages: Vec<Page>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistsRule {
    /// Path to test; it may contain `%VAR%` placeholders.
    pub path: String,
    /// Name of the embedded configuration to use when `path` exists.
    pub config: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub number: u32,
    pub title: Option<String>,
    pub text: Option<String>,
    pub progressbar: bool,
    pub next_button: bool,
    pub back_button: bool,
    pub close_button: bool,
    pub checkboxes: Vec<Checkbox>,
    /// `%BUTTON% text="Etiqueta"`: custom buttons for this page.
    pub buttons: Vec<PageButton>,
    /// Standalone `time.sleep(N)` line: wait before starting the operation.
    pub initial_delay: Option<Duration>,
    /// `install-payload` or `delete=<ruta>`.
    pub operation: Option<PageOperation>,
    pub on_progress_finish: Option<ControlAction>,
    pub on_next_click: Option<ControlAction>,
    pub on_back_click: Option<ControlAction>,
    pub on_close_click: Option<ControlAction>,
}

impl Page {
    fn new(number: u32) -> Self {
        Self {
            number,
            title: None,
            text: None,
            progressbar: false,
            next_button: false,
            back_button: false,
            close_button: false,
            checkboxes: Vec::new(),
            buttons: Vec::new(),
            initial_delay: None,
            operation: None,
            on_progress_finish: None,
            on_next_click: None,
            on_back_click: None,
            on_close_click: None,
        }
    }
}

/// Widget that the next generic `when button-clicked = True: ...` rule targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClickTarget {
    Custom(usize),
    Next,
    Back,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageButton {
    pub label: String,
    pub action: Option<ControlAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageOperation {
    /// `install-payload`: extracts the embedded payload into `install-location`.
    InstallPayload,
    /// `delete=<ruta>`: removes the folder before continuing.
    Delete(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkbox {
    pub label: String,
    pub checked: bool,
    pub action: Option<CheckboxAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckboxAction {
    /// `admin-run <path>`: runs the target elevated.
    AdminRun(String),
    /// `open <path>`: opens a file or folder with its default handler.
    Open(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlAction {
    GoTo(u32),
    Exit,
    /// `time.sleep(N) <acción>`: waits `delay` before running `action`.
    Delayed {
        delay: Duration,
        action: Box<ControlAction>,
    },
}

impl ControlAction {
    /// Page that the action will navigate to, if any.
    fn target_page(&self) -> Option<u32> {
        match self {
            ControlAction::GoTo(number) => Some(*number),
            ControlAction::Delayed { action, .. } => action.target_page(),
            ControlAction::Exit => None,
        }
    }
}

impl InstallerConfig {
    /// Parses the configuration file. Errors include the 1-based line number.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut config = InstallerConfig {
            admin_required: false,
            exit_without_admin: false,
            installer_icon: None,
            titlebar: String::new(),
            install_location: String::new(),
            goto_if_exists: Vec::new(),
            pages: Vec::new(),
        };
        let mut current: Option<Page> = None;
        let mut pending_checkbox: Option<usize> = None;
        let mut pending_click: Option<ClickTarget> = None;

        for (index, raw) in text.lines().enumerate() {
            let line_no = index + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }

            if line.starts_with('[') {
                if !line.ends_with(']') {
                    return Err(error(line_no, "cabecera de sección sin cerrar"));
                }
                let name = line[1..line.len() - 1].trim();
                let number = parse_page_number(name)
                    .ok_or_else(|| error(line_no, "solo se admite [PAGE N] como sección"))?;
                if let Some(mut page) = current.take() {
                    finish_page(&mut page, line_no)?;
                    config.pages.push(page);
                }
                pending_checkbox = None;
                pending_click = None;
                current = Some(Page::new(number));
                continue;
            }

            let Some(page) = current.as_mut() else {
                parse_global_line(&mut config, line, line_no)?;
                continue;
            };

            let upper = line.to_ascii_uppercase();

            if upper.starts_with("%BUTTON%") {
                if let Some(ClickTarget::Custom(index)) = pending_click {
                    let label = page
                        .buttons
                        .get(index)
                        .map(|button| button.label.clone())
                        .unwrap_or_default();
                    return Err(error(
                        line_no,
                        &format!("el botón '{label}' no tiene su línea de acción"),
                    ));
                }
                if pending_checkbox.is_some() {
                    return Err(error(
                        line_no,
                        "la casilla anterior no tiene su línea de acción",
                    ));
                }
                let rest = line["%BUTTON%".len()..].trim();
                let label = parse_button_label(rest)
                    .map_err(|message| error(line_no, &format!("botón: {message}")))?;
                page.buttons.push(PageButton {
                    label,
                    action: None,
                });
                pending_click = Some(ClickTarget::Custom(page.buttons.len() - 1));
                continue;
            }

            if let Some((delay, rest)) = parse_sleep_prefix(line)
                .map_err(|message| error(line_no, &message))?
            {
                if !rest.trim().is_empty() {
                    return Err(error(
                        line_no,
                        "time.sleep en una página debe ir solo; usa una regla when para retrasar una acción",
                    ));
                }
                if page.initial_delay.is_some() {
                    return Err(error(line_no, "time.sleep duplicado en la página"));
                }
                page.initial_delay = if delay.is_zero() { None } else { Some(delay) };
                continue;
            }

            if let Some(rest) = strip_keyword(line, "install-payload") {
                let rest = rest.trim();
                if !rest.is_empty() {
                    if rest.eq_ignore_ascii_case("%PROGRESSBAR%") {
                        page.progressbar = true;
                    } else {
                        return Err(error(
                            line_no,
                            "se esperaba 'install-payload %PROGRESSBAR%'",
                        ));
                    }
                }
                set_page_operation(page, PageOperation::InstallPayload, line_no)?;
                continue;
            }

            if upper.starts_with("%CHECKBOX%") {
                if pending_checkbox.is_some() {
                    return Err(error(
                        line_no,
                        "la casilla anterior no tiene su línea de acción",
                    ));
                }
                let rest = line["%CHECKBOX%".len()..].trim();
                let label = parse_quoted_string(rest)
                    .map_err(|message| error(line_no, &format!("casilla: {message}")))?;
                page.checkboxes.push(Checkbox {
                    label,
                    checked: false,
                    action: None,
                });
                pending_checkbox = Some(page.checkboxes.len() - 1);
                continue;
            }

            if line.starts_with('"') {
                let (label, rest) = parse_quoted_prefix(line)
                    .map_err(|message| error(line_no, &format!("casilla: {message}")))?;
                let Some(rest) = rest.trim_start().strip_prefix('=') else {
                    return Err(error(line_no, "falta '=' después de la casilla"));
                };
                let rest = rest.trim_start();
                let Some(gap) = rest.find(char::is_whitespace) else {
                    return Err(error(
                        line_no,
                        "falta la acción de la casilla (admin-run u open)",
                    ));
                };
                let (checked, action_text) = rest.split_at(gap);
                let checked = parse_bool(checked)
                    .ok_or_else(|| error(line_no, "se esperaba True o False para la casilla"))?;
                let action = parse_checkbox_action(action_text.trim())
                    .map_err(|message| error(line_no, &message))?;

                let Some(checkbox_index) = pending_checkbox.take() else {
                    return Err(error(line_no, "línea de casilla sin %CHECKBOX% previo"));
                };
                let checkbox = page
                    .checkboxes
                    .get_mut(checkbox_index)
                    .ok_or_else(|| error(line_no, "casilla desconocida"))?;
                if !checkbox.label.eq_ignore_ascii_case(&label) {
                    return Err(error(
                        line_no,
                        &format!(
                            "la casilla '{}' no coincide con '{}'",
                            label, checkbox.label
                        ),
                    ));
                }
                if checkbox.action.is_some() {
                    return Err(error(line_no, "casilla duplicada"));
                }
                checkbox.checked = checked;
                checkbox.action = Some(action);
                continue;
            }

            if line.eq_ignore_ascii_case("%PROGRESSBAR%") {
                page.progressbar = true;
                continue;
            }
            if line.eq_ignore_ascii_case("%NEXTBUTTON%") {
                if let Some(ClickTarget::Custom(index)) = pending_click {
                    let label = page
                        .buttons
                        .get(index)
                        .map(|button| button.label.clone())
                        .unwrap_or_default();
                    return Err(error(
                        line_no,
                        &format!("el botón '{label}' no tiene su línea de acción"),
                    ));
                }
                page.next_button = true;
                pending_click = Some(ClickTarget::Next);
                continue;
            }
            if line.eq_ignore_ascii_case("%BACKBUTTON%") {
                if let Some(ClickTarget::Custom(index)) = pending_click {
                    let label = page
                        .buttons
                        .get(index)
                        .map(|button| button.label.clone())
                        .unwrap_or_default();
                    return Err(error(
                        line_no,
                        &format!("el botón '{label}' no tiene su línea de acción"),
                    ));
                }
                page.back_button = true;
                pending_click = Some(ClickTarget::Back);
                continue;
            }
            if line.eq_ignore_ascii_case("%CLOSEBUTTON%") {
                if let Some(ClickTarget::Custom(index)) = pending_click {
                    let label = page
                        .buttons
                        .get(index)
                        .map(|button| button.label.clone())
                        .unwrap_or_default();
                    return Err(error(
                        line_no,
                        &format!("el botón '{label}' no tiene su línea de acción"),
                    ));
                }
                page.close_button = true;
                pending_click = Some(ClickTarget::Close);
                continue;
            }
            if line
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("when "))
            {
                let rest = &line[5..];
                parse_when(page, rest, line_no, &mut pending_click)?;
                continue;
            }

            if let Some((key, value)) = line.split_once('=') {
                match key.trim().to_ascii_lowercase().as_str() {
                    "title" => {
                        page.title = Some(parse_quoted_string(value.trim()).map_err(|message| {
                            error(line_no, &format!("title: {message}"))
                        })?);
                    }
                    "text" => {
                        // The supplied installer-config.ini omits the closing quote of
                        // PAGE 2's text. Treat an unterminated text="..." as the rest
                        // of the line instead of rejecting the whole installer.
                        page.text = Some(parse_text_value(value).map_err(|message| {
                            error(line_no, &format!("text: {message}"))
                        })?);
                    }
                    "delete" => {
                        let target = unquote(value).map_err(|message| error(line_no, &message))?;
                        if target.is_empty() {
                            return Err(error(line_no, "delete está vacío"));
                        }
                        set_page_operation(page, PageOperation::Delete(target), line_no)?;
                    }
                    _ => return Err(error(line_no, "propiedad de página desconocida")),
                }
                continue;
            }

            return Err(error(line_no, "línea no reconocida en la página"));
        }

        if let Some(mut page) = current.take() {
            let line_no = text.lines().count().max(1);
            finish_page(&mut page, line_no)?;
            config.pages.push(page);
        }

        config.validate()?;
        Ok(config)
    }

    pub fn page_index(&self, number: u32) -> Option<usize> {
        self.pages.iter().position(|page| page.number == number)
    }

    /// Resolves the configured destination using environment variables. `%USER%`
    /// is accepted as the user's profile folder (`%USERPROFILE%`).
    pub fn resolve_install_dir(&self) -> Result<PathBuf, String> {
        let expanded = resolve_path(&self.install_location)?;
        if expanded.trim().is_empty() {
            return Err("install-location está vacío".to_string());
        }
        let path = PathBuf::from(expanded);
        if !path.is_absolute() {
            return Err(format!(
                "install-location debe ser una ruta absoluta: {}",
                path.display()
            ));
        }
        Ok(path)
    }

    fn validate(&self) -> Result<(), String> {
        if self.titlebar.trim().is_empty() {
            return Err("falta titlebar en installer-config.ini".to_string());
        }
        if self.install_location.trim().is_empty() {
            return Err("falta install-location en installer-config.ini".to_string());
        }
        if self.pages.is_empty() {
            return Err("installer-config.ini no contiene ninguna página".to_string());
        }
        for (index, page) in self.pages.iter().enumerate() {
            if self.pages[..index]
                .iter()
                .any(|other| other.number == page.number)
            {
                return Err(format!("[PAGE {}] está duplicada", page.number));
            }
            let actions = [
                page.on_progress_finish.as_ref(),
                page.on_next_click.as_ref(),
                page.on_back_click.as_ref(),
                page.on_close_click.as_ref(),
            ]
            .into_iter()
            .flatten()
            .chain(page.buttons.iter().filter_map(|button| button.action.as_ref()));
            for action in actions {
                if let Some(target) = action.target_page() {
                    if self.page_index(target).is_none() {
                        return Err(format!(
                            "[PAGE {}] apunta a [PAGE {}], que no existe",
                            page.number, target
                        ));
                    }
                }
            }
            for checkbox in &page.checkboxes {
                if checkbox.action.is_none() {
                    return Err(format!(
                        "[PAGE {}]: la casilla '{}' no tiene acción",
                        page.number, checkbox.label
                    ));
                }
            }
            for button in &page.buttons {
                if button.action.is_none() {
                    return Err(format!(
                        "[PAGE {}]: el botón '{}' no tiene acción",
                        page.number, button.label
                    ));
                }
            }
        }
        Ok(())
    }
}

fn finish_page(page: &mut Page, line_no: usize) -> Result<(), String> {
    if let Some(checkbox) = page.checkboxes.iter().rev().find(|c| c.action.is_none()) {
        return Err(error(
            line_no,
            &format!("la casilla '{}' no tiene línea de acción", checkbox.label),
        ));
    }
    if let Some(button) = page.buttons.iter().find(|button| button.action.is_none()) {
        return Err(error(
            line_no,
            &format!("el botón '{}' no tiene línea de acción", button.label),
        ));
    }
    // Un %CLOSEBUTTON% sin regla explícita cierra el instalador.
    if page.close_button && page.on_close_click.is_none() {
        page.on_close_click = Some(ControlAction::Exit);
    }
    Ok(())
}

fn set_page_operation(
    page: &mut Page,
    operation: PageOperation,
    line_no: usize,
) -> Result<(), String> {
    if page.operation.is_some() {
        return Err(error(
            line_no,
            "la página ya tiene una operación (install-payload o delete)",
        ));
    }
    page.operation = Some(operation);
    Ok(())
}

/// Returns the text after `keyword` when `text` starts with that keyword
/// (case-insensitive) followed by whitespace or the end of the line.
fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let prefix = text.get(..keyword.len())?;
    if !prefix.eq_ignore_ascii_case(keyword) {
        return None;
    }
    let rest = &text[keyword.len()..];
    if rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace) {
        Some(rest)
    } else {
        None
    }
}

fn parse_button_label(rest: &str) -> Result<String, String> {
    let rest = rest.trim();
    let is_text_key = rest
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("text"));
    if is_text_key {
        let after = rest[4..].trim_start();
        let Some(value) = after.strip_prefix('=') else {
            return Err("se esperaba text=\"Etiqueta\"".to_string());
        };
        return parse_quoted_string(value.trim());
    }
    parse_quoted_string(rest)
}

fn parse_global_line(
    config: &mut InstallerConfig,
    line: &str,
    line_no: usize,
) -> Result<(), String> {
    if line
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("if "))
    {
        let rest = &line[3..];
        let Some((condition, consequence)) = rest.split_once(':') else {
            return Err(error(line_no, "falta ':' en la condición if"));
        };
        let condition = condition.trim();
        let consequence = consequence.trim();
        if let Some((name, value)) = condition.split_once('=') {
            if !name.trim().eq_ignore_ascii_case("admin-permissions-granted") {
                return Err(error(line_no, "condición if no soportada"));
            }
            let granted = parse_bool(value.trim())
                .ok_or_else(|| error(line_no, "se esperaba True o False en la condición if"))?;
            if !consequence.eq_ignore_ascii_case("exit") {
                return Err(error(line_no, "solo se admite 'exit' como consecuencia"));
            }
            if !granted {
                config.exit_without_admin = true;
            }
            return Ok(());
        }

        // `if %USER%\AppData\Local\TinyMouse\ exists: goto uninstaller-config.ini`
        const SUFFIX: &str = " exists";
        let path = condition
            .get(condition.len().saturating_sub(SUFFIX.len())..)
            .filter(|tail| tail.eq_ignore_ascii_case(SUFFIX))
            .and_then(|_| condition.get(..condition.len() - SUFFIX.len()))
            .map(str::trim);
        let Some(path) = path else {
            return Err(error(line_no, "condición if no soportada"));
        };
        if path.is_empty() {
            return Err(error(line_no, "falta la ruta en la condición if exists"));
        }
        let Some(target) = strip_keyword(consequence, "goto") else {
            return Err(error(
                line_no,
                "se esperaba 'goto archivo.ini' en la condición if exists",
            ));
        };
        let target = unquote(target.trim()).map_err(|message| error(line_no, &message))?;
        if target.is_empty() {
            return Err(error(line_no, "falta el archivo en goto"));
        }
        config.goto_if_exists.push(ExistsRule {
            path: path.to_string(),
            config: target,
        });
        return Ok(());
    }

    let Some((key, value)) = line.split_once('=') else {
        return Err(error(line_no, "se esperaba clave=valor"));
    };
    let value = value.trim();
    match key.trim().to_ascii_lowercase().as_str() {
        // `admin-permissions-requited` es la grafía usada por
        // uninstaller-config.ini; se acepta como alias.
        "admin-permissions-required" | "admin-permissions-requited" => {
            config.admin_required = parse_bool(value)
                .ok_or_else(|| error(line_no, "se esperaba True o False"))?;
        }
        "installer-icon" => {
            config.installer_icon = Some(unquote(value).map_err(|m| error(line_no, &m))?);
        }
        "titlebar" => {
            config.titlebar = unquote(value).map_err(|m| error(line_no, &m))?;
        }
        "install-location" => {
            config.install_location = unquote(value).map_err(|m| error(line_no, &m))?;
        }
        _ => return Err(error(line_no, "propiedad global desconocida")),
    }
    Ok(())
}

fn parse_when(
    page: &mut Page,
    rest: &str,
    line_no: usize,
    pending_click: &mut Option<ClickTarget>,
) -> Result<(), String> {
    let Some((condition, consequence)) = rest.split_once(':') else {
        return Err(error(line_no, "falta ':' en la regla when"));
    };
    let Some((event, value)) = condition.split_once('=') else {
        return Err(error(line_no, "falta '=' en la regla when"));
    };
    let enabled = parse_bool(value.trim())
        .ok_or_else(|| error(line_no, "se esperaba True o False en la regla when"))?;
    let action = parse_control_action(consequence.trim())
        .map_err(|message| error(line_no, &format!("when: {message}")))?;
    if !enabled {
        return Ok(());
    }
    let event = event.trim().to_ascii_lowercase();
    match event.as_str() {
        "button-clicked" => {
            match pending_click.take() {
                Some(ClickTarget::Custom(index)) => {
                    let Some(button) = page.buttons.get_mut(index) else {
                        return Err(error(line_no, "botón desconocido"));
                    };
                    if button.action.is_some() {
                        return Err(error(line_no, "acción duplicada para el botón"));
                    }
                    button.action = Some(action);
                }
                Some(ClickTarget::Next) => page.on_next_click = Some(action),
                Some(ClickTarget::Back) => page.on_back_click = Some(action),
                Some(ClickTarget::Close) => page.on_close_click = Some(action),
                None => {
                    // Sin widget pendiente: se aplica al primer botón estándar
                    // presente en la página.
                    if page.next_button {
                        page.on_next_click = Some(action);
                    } else if page.back_button {
                        page.on_back_click = Some(action);
                    } else if page.close_button {
                        page.on_close_click = Some(action);
                    } else {
                        return Err(error(
                            line_no,
                            "button-clicked sin %BUTTON% ni botón previo en la página",
                        ));
                    }
                }
            }
            Ok(())
        }
        "progressbar-finish" | "nextbutton-clicked" | "backbutton-clicked"
        | "closebutton-clicked" => {
            if let Some(ClickTarget::Custom(index)) = *pending_click {
                let label = page
                    .buttons
                    .get(index)
                    .map(|button| button.label.clone())
                    .unwrap_or_default();
                return Err(error(
                    line_no,
                    &format!("el botón '{label}' no tiene acción (se esperaba 'when button-clicked = True: ...')"),
                ));
            }
            *pending_click = None;
            match event.as_str() {
                "progressbar-finish" => page.on_progress_finish = Some(action),
                "nextbutton-clicked" => page.on_next_click = Some(action),
                "backbutton-clicked" => page.on_back_click = Some(action),
                "closebutton-clicked" => page.on_close_click = Some(action),
                _ => unreachable!(),
            }
            Ok(())
        }
        _ => Err(error(line_no, "evento when desconocido")),
    }
}

/// Parses `time.sleep(N)` at the start of `text`. Returns the delay and the
/// remainder after `)`, or `Ok(None)` when `text` does not start with
/// `time.sleep`.
fn parse_sleep_prefix(text: &str) -> Result<Option<(Duration, &str)>, String> {
    let text = text.trim_start();
    const SLEEP: &str = "time.sleep";
    let Some(prefix) = text.get(..SLEEP.len()) else {
        return Ok(None);
    };
    if !prefix.eq_ignore_ascii_case(SLEEP) {
        return Ok(None);
    }
    let rest = text[SLEEP.len()..].trim_start();
    let Some(rest) = rest.strip_prefix('(') else {
        return Err("se esperaba 'time.sleep(segundos)'".to_string());
    };
    let Some(close) = rest.find(')') else {
        return Err("falta ')' en time.sleep(...)".to_string());
    };
    let amount = rest[..close].trim();
    let seconds: f64 = amount
        .parse()
        .map_err(|_| format!("segundos no válidos en time.sleep: '{amount}'"))?;
    if !seconds.is_finite() || seconds < 0.0 {
        return Err("time.sleep requiere un número de segundos finito y no negativo".to_string());
    }
    let delay = Duration::try_from_secs_f64(seconds)
        .map_err(|_| "la duración de time.sleep está fuera de rango".to_string())?;
    Ok(Some((delay, rest[close + 1..].trim_start())))
}

fn parse_control_action(text: &str) -> Result<ControlAction, String> {
    let text = text.trim();
    if let Some((delay, rest)) = parse_sleep_prefix(text)? {
        if rest.trim().is_empty() {
            return Err(
                "time.sleep debe ir seguido de una acción (go to [PAGE N] o exit)".to_string(),
            );
        }
        let action = parse_basic_control_action(rest)
            .map_err(|message| format!("time.sleep: {message}"))?;
        if delay.is_zero() {
            return Ok(action);
        }
        return Ok(ControlAction::Delayed {
            delay,
            action: Box::new(action),
        });
    }
    parse_basic_control_action(text)
}

fn parse_basic_control_action(text: &str) -> Result<ControlAction, String> {
    if text.eq_ignore_ascii_case("exit") {
        return Ok(ControlAction::Exit);
    }
    if text
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("go to"))
    {
        let target = text[5..].trim();
        let Some(inner) = target
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
        else {
            return Err("se esperaba 'go to [PAGE N]'".to_string());
        };
        let number = parse_page_number(inner.trim())
            .ok_or_else(|| "destino de página no válido".to_string())?;
        return Ok(ControlAction::GoTo(number));
    }
    Err("acción no soportada (go to [PAGE N] o exit)".to_string())
}

fn parse_checkbox_action(text: &str) -> Result<CheckboxAction, String> {
    let Some(gap) = text.find(char::is_whitespace) else {
        return Err("falta la ruta de la acción de la casilla".to_string());
    };
    let verb = &text[..gap];
    let target = text[gap..].trim();
    if target.is_empty() {
        return Err("falta la ruta de la acción de la casilla".to_string());
    }
    let target = unquote(target)?;
    if verb.eq_ignore_ascii_case("admin-run") {
        Ok(CheckboxAction::AdminRun(target))
    } else if verb.eq_ignore_ascii_case("open") {
        Ok(CheckboxAction::Open(target))
    } else {
        Err(format!(
            "acción de casilla no soportada: '{verb}' (usa admin-run u open)"
        ))
    }
}

fn parse_page_number(name: &str) -> Option<u32> {
    let prefix = name.get(..4)?;
    if !prefix.eq_ignore_ascii_case("PAGE") {
        return None;
    }
    let rest = name.get(4..)?.trim();
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

pub fn parse_bool(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// Parses a quoted string that must occupy the whole input.
fn parse_quoted_string(input: &str) -> Result<String, String> {
    let (value, rest) = parse_quoted_prefix(input.trim())?;
    if !rest.trim().is_empty() {
        return Err("texto inesperado después de la comilla de cierre".to_string());
    }
    Ok(value)
}

/// Returns the unquoted value and the remainder after the closing quote.
fn parse_quoted_prefix(input: &str) -> Result<(String, &str), String> {
    let mut chars = input.char_indices().peekable();
    match chars.next() {
        Some((_, '"')) => {}
        _ => return Err("se esperaba una cadena entre comillas".to_string()),
    }
    let mut out = String::new();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, &input[index + 1..])),
            '\\' => {
                if let Some(&(_, next)) = chars.peek() {
                    let escaped = match next {
                        '"' => Some('"'),
                        '\\' => Some('\\'),
                        'n' => Some('\n'),
                        'r' => Some('\r'),
                        't' => Some('\t'),
                        _ => None,
                    };
                    if let Some(escaped) = escaped {
                        out.push(escaped);
                        chars.next();
                        continue;
                    }
                }
                out.push('\\');
            }
            other => out.push(other),
        }
    }
    Err("falta la comilla de cierre".to_string())
}

fn parse_text_value(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') {
        return match parse_quoted_prefix(trimmed) {
            Ok((value, rest)) => {
                if rest.trim().is_empty() {
                    Ok(value)
                } else {
                    Err("texto inesperado después de la comilla de cierre".to_string())
                }
            }
            // Comilla de cierre ausente: se toma el resto de la línea.
            Err(_) => Ok(trimmed[1..].to_string()),
        };
    }
    Ok(trimmed.to_string())
}

fn unquote(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.starts_with('"') {
        parse_quoted_string(trimmed)
    } else {
        Ok(trimmed.to_string())
    }
}

fn error(line_no: usize, message: &str) -> String {
    format!("Línea {line_no}: {message}")
}

fn env_var(name: &str) -> Option<String> {
    if name.eq_ignore_ascii_case("USER") {
        return std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .ok();
    }
    std::env::var(name).ok()
}

/// Expands a path or command template from the configuration file.
pub fn resolve_path(raw: &str) -> Result<String, String> {
    let expanded = expand_vars_with(raw, env_var)?;
    if expanded.trim().is_empty() {
        return Err("la ruta está vacía".to_string());
    }
    Ok(expanded)
}

/// Expands `%VAR%` placeholders. `%USER%` maps to the user's profile folder.
pub fn expand_vars_with<F>(input: &str, lookup: F) -> Result<String, String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = &after[..end];
        if name.is_empty() {
            return Err("variable de entorno vacía (%%) en la ruta".to_string());
        }
        let value = lookup(name)
            .ok_or_else(|| format!("la variable de entorno %{name}% no está definida"))?;
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Converts an archive entry name to a relative path that cannot escape the
/// extraction directory.
pub fn sanitize_entry_path(name: &str) -> Result<PathBuf, String> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err("ruta absoluta".to_string());
    }
    let mut path = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err("ruta con '..'".to_string());
        }
        if part.contains(':') || part.contains('\0') {
            return Err("ruta con ':' o carácter nulo".to_string());
        }
        path.push(part);
    }
    if path.as_os_str().is_empty() {
        return Err("ruta vacía".to_string());
    }
    Ok(path)
}

/// Joins a sanitized entry path below `root`.
pub fn destination_for(root: &Path, entry_name: &str) -> Result<PathBuf, String> {
    Ok(root.join(sanitize_entry_path(entry_name)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = include_str!("../installer-config.ini");
    const UNINSTALLER_CONFIG: &str = include_str!("../uninstaller-config.ini");

    /// Comprueba que las configuraciones incrustadas son válidas sin fijar su
    /// contenido: se pueden editar los .ini (títulos, retardos, páginas...)
    /// sin romper los tests. Las reglas concretas se prueban con configs
    /// sintéticas en el resto de tests.
    #[test]
    fn parses_the_embedded_configurations() {
        for (name, text) in [
            ("installer-config.ini", CONFIG),
            ("uninstaller-config.ini", UNINSTALLER_CONFIG),
        ] {
            let config = InstallerConfig::parse(text)
                .unwrap_or_else(|message| panic!("{name} no es válida: {message}"));
            assert!(!config.pages.is_empty(), "{name} no declara páginas");
        }
    }

    #[test]
    fn parses_page_operations_initial_delay_and_default_close() {
        let config = InstallerConfig::parse(
            r#"
admin-permissions-required=True
if admin-permissions-granted=False: exit
titlebar="Demo"
install-location=%USER%\AppData\Local\Demo\

[PAGE 1]
title="Instalando"
time.sleep(3)
install-payload %PROGRESSBAR%
when progressbar-finish = True: time.sleep(3) go to [PAGE 2]

[PAGE 2]
title="Reinstalando"
delete=%USER%\AppData\Local\Demo\
%PROGRESSBAR%
when progressbar-finish = True: go to [PAGE 3]

[PAGE 3]
title="Fin"
%CLOSEBUTTON%
"#,
        )
        .expect("config con operaciones de página");
        let page1 = &config.pages[0];
        assert!(page1.progressbar);
        assert_eq!(page1.initial_delay, Some(Duration::from_secs(3)));
        assert_eq!(page1.operation, Some(PageOperation::InstallPayload));
        assert_eq!(
            page1.on_progress_finish,
            Some(ControlAction::Delayed {
                delay: Duration::from_secs(3),
                action: Box::new(ControlAction::GoTo(2)),
            })
        );

        let page2 = &config.pages[1];
        assert!(page2.progressbar);
        assert_eq!(
            page2.operation,
            Some(PageOperation::Delete(
                r"%USER%\AppData\Local\Demo\".to_string()
            ))
        );
        assert_eq!(page2.on_progress_finish, Some(ControlAction::GoTo(3)));

        let page3 = &config.pages[2];
        assert!(page3.close_button);
        // %CLOSEBUTTON% sin regla explícita cierra el instalador.
        assert_eq!(page3.on_close_click, Some(ControlAction::Exit));
    }

    #[test]
    fn parses_custom_buttons_and_generic_button_clicked() {
        let config = InstallerConfig::parse(
            r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
title="Menú"
%BUTTON% text="Reinstalar"
when button-clicked = True: go to [PAGE 2]
%BUTTON% text="Desinstalar"
when button-clicked = True: go to [PAGE 3]

[PAGE 2]
title="Aviso"
%NEXTBUTTON%
when button-clicked = True: go to [PAGE 1]
%BACKBUTTON%
when button-clicked = True: exit

[PAGE 3]
title="Fin"
%CLOSEBUTTON%
when closebutton-clicked = True: exit
"#,
        )
        .expect("config con botones propios");
        let page1 = &config.pages[0];
        assert_eq!(page1.buttons.len(), 2);
        assert_eq!(page1.buttons[0].label, "Reinstalar");
        assert_eq!(page1.buttons[0].action, Some(ControlAction::GoTo(2)));
        assert_eq!(page1.buttons[1].label, "Desinstalar");
        assert_eq!(page1.buttons[1].action, Some(ControlAction::GoTo(3)));

        let page2 = &config.pages[1];
        assert!(page2.next_button);
        assert_eq!(page2.on_next_click, Some(ControlAction::GoTo(1)));
        assert!(page2.back_button);
        assert_eq!(page2.on_back_click, Some(ControlAction::Exit));
    }

    #[test]
    fn accepts_admin_permissions_requited_alias() {
        let text = r#"
admin-permissions-requited=True
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
%CLOSEBUTTON%
"#;
        let config = InstallerConfig::parse(text).expect("alias admin-permissions-requited");
        assert!(config.admin_required);
    }

    #[test]
    fn parses_back_button_with_named_and_generic_events() {
        let text = r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
%NEXTBUTTON%
when nextbutton-clicked = True: go to [PAGE 2]

[PAGE 2]
%BACKBUTTON%
when button-clicked = True: go to [PAGE 1]
when backbutton-clicked = True: exit
"#;
        let config = InstallerConfig::parse(text).expect("config con %BACKBUTTON%");
        assert_eq!(config.pages[0].on_next_click, Some(ControlAction::GoTo(2)));
        assert!(config.pages[1].back_button);
        assert_eq!(config.pages[1].on_back_click, Some(ControlAction::Exit));
    }

    #[test]
    fn rejects_a_custom_button_without_action() {
        let text = r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
%BUTTON% text="Reinstalar"
%BUTTON% text="Desinstalar"
when button-clicked = True: exit
"#;
        let error = InstallerConfig::parse(text).unwrap_err();
        assert!(error.contains("Reinstalar") && error.contains("no tiene"), "{error}");
    }

    #[test]
    fn rejects_widgets_after_a_custom_button_without_action() {
        let text = r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
%BUTTON% text="Reinstalar"
when closebutton-clicked = True: exit
"#;
        let error = InstallerConfig::parse(text).unwrap_err();
        assert!(error.contains("button-clicked"), "{error}");
    }

    #[test]
    fn rejects_page_level_sleep_with_a_trailing_action() {
        let text = r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
time.sleep(1) exit
"#;
        let error = InstallerConfig::parse(text).unwrap_err();
        assert!(error.contains("debe ir solo"), "{error}");
    }

    #[test]
    fn parses_exists_goto_rules() {
        let text = r#"
if %USER%\AppData\Local\Demo\ exists: goto uninstaller-config.ini
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
when closebutton-clicked = True: exit
"#;
        let config = InstallerConfig::parse(text).expect("config con if exists");
        assert_eq!(
            config.goto_if_exists,
            vec![ExistsRule {
                path: r"%USER%\AppData\Local\Demo\".to_string(),
                config: "uninstaller-config.ini".to_string(),
            }]
        );
    }

    #[test]
    fn accepts_unclosed_and_closed_text_quotes() {
        let closed = r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
title="Aviso"
text="TinyMouse no tiene interfaz."
%NEXTBUTTON%
when nextbutton-clicked = True: exit
"#;
        let open = closed.replace("interfaz.\"", "interfaz.");
        for (label, text) in [("comilla cerrada", closed), ("comilla ausente", &open)] {
            let config = InstallerConfig::parse(text)
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            let body = config.pages[0].text.as_deref().unwrap();
            assert_eq!(body, "TinyMouse no tiene interfaz.", "{label}");
        }
    }

    #[test]
    fn rejects_unknown_page_targets() {
        let base = r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
title="Inicio"
%BUTTON% text="Ir"
when button-clicked = True: go to [PAGE 2]
%NEXTBUTTON%
when nextbutton-clicked = True: go to [PAGE 2]

[PAGE 2]
title="Fin"
%CLOSEBUTTON%
when closebutton-clicked = True: exit
"#;
        for (needle, replacement) in [
            (
                "when button-clicked = True: go to [PAGE 2]",
                "when button-clicked = True: go to [PAGE 9]",
            ),
            (
                "when nextbutton-clicked = True: go to [PAGE 2]",
                "when nextbutton-clicked = True: go to [PAGE 9]",
            ),
        ] {
            let broken = base.replace(needle, replacement);
            let error = InstallerConfig::parse(&broken).unwrap_err();
            assert!(
                error.contains("[PAGE 1]") && error.contains("[PAGE 9]"),
                "{error}"
            );
        }
    }

    #[test]
    fn parses_time_sleep_before_a_control_action() {
        let config = InstallerConfig::parse(
            r#"
admin-permissions-required=False
titlebar="Mi instalador"
install-location=%USER%\AppData\Local\Demo\

[PAGE 1]
title="Hola"
%NEXTBUTTON%
when nextbutton-clicked = True: time.sleep(1.5) go to [PAGE 2]
when closebutton-clicked = True: time.sleep(0.25) exit

[PAGE 2]
title="Fin"
%CLOSEBUTTON%
when closebutton-clicked = True: time.sleep(0) exit
"#,
        )
        .expect("config con time.sleep");
        assert_eq!(
            config.pages[0].on_next_click,
            Some(ControlAction::Delayed {
                delay: Duration::from_millis(1500),
                action: Box::new(ControlAction::GoTo(2)),
            })
        );
        assert_eq!(
            config.pages[0].on_close_click,
            Some(ControlAction::Delayed {
                delay: Duration::from_millis(250),
                action: Box::new(ControlAction::Exit),
            })
        );
        // Un retardo de cero equivale a ejecutar la acción directamente.
        assert_eq!(config.pages[1].on_close_click, Some(ControlAction::Exit));
    }

    #[test]
    fn rejects_invalid_time_sleep_rules() {
        for (rule, expected) in [
            ("time.sleep(-1) go to [PAGE 2]", "no negativo"),
            ("time.sleep(abc) go to [PAGE 2]", "no válidos"),
            ("time.sleep(3)", "debe ir seguido"),
            ("time.sleep 3 go to [PAGE 2]", "time.sleep(segundos)"),
            ("time.sleep(3) go to [PAGE 9]", "[PAGE 9]"),
            ("time.sleep(1) time.sleep(2) exit", "no soportada"),
        ] {
            let text = format!(
                "admin-permissions-required=False\ntitlebar=\"Demo\"\ninstall-location=%USER%\\Demo\\\n\n[PAGE 1]\nwhen nextbutton-clicked = True: {rule}\n\n[PAGE 2]\ntitle=\"Fin\"\n"
            );
            let error = InstallerConfig::parse(&text).unwrap_err();
            assert!(
                error.contains(expected),
                "regla '{rule}': se esperaba '{expected}' en '{error}'"
            );
        }
    }

    #[test]
    fn rejects_a_checkbox_without_action() {
        let text = r#"
admin-permissions-required=False
titlebar="Demo"
install-location=%USER%\Demo\

[PAGE 1]
title="Fin"
%CHECKBOX% "Iniciar con Windows"
%CHECKBOX% "Abrir carpeta"
"Abrir carpeta"=True open %USER%\Demo\
%CLOSEBUTTON%
when closebutton-clicked = True: exit
"#;
        let error = InstallerConfig::parse(text).unwrap_err();
        assert!(error.contains("no tiene"), "{error}");
    }

    #[test]
    fn parses_disabled_conditions_without_effect() {
        let config = InstallerConfig::parse(
            r#"
admin-permissions-required=False
if admin-permissions-granted=False: exit
titlebar="Mi instalador"
install-location=%USER%\AppData\Local\Demo\

[PAGE 1]
title="Hola"
%NEXTBUTTON%
when nextbutton-clicked = False: exit
when nextbutton-clicked = True: exit
"#,
        )
        .expect("config mínima");
        assert!(!config.admin_required);
        assert!(config.exit_without_admin);
        assert_eq!(config.titlebar, "Mi instalador");
        assert_eq!(config.pages[0].on_next_click, Some(ControlAction::Exit));
    }

    #[test]
    fn expands_environment_variables() {
        let lookup = |name: &str| match name {
            "USERPROFILE" => Some(r"C:\Users\Ana".to_string()),
            "LOCALAPPDATA" => Some(r"C:\Users\Ana\AppData\Local".to_string()),
            "USER" => Some(r"C:\Perfil".to_string()),
            _ => None,
        };
        let path = expand_vars_with(r"%USER%\AppData\Local\TinyMouse\\", |_| None);
        assert!(path.is_err());
        let path = expand_vars_with(r"%USERPROFILE%\AppData\Local\TinyMouse\\", lookup).unwrap();
        assert_eq!(path, r"C:\Users\Ana\AppData\Local\TinyMouse\\");
        let path = expand_vars_with(r"%LOCALAPPDATA%\TinyMouse", lookup).unwrap();
        assert_eq!(path, r"C:\Users\Ana\AppData\Local\TinyMouse");
        assert!(expand_vars_with(r"%NO_EXISTE%\x", lookup)
            .unwrap_err()
            .contains("NO_EXISTE"));
    }

    #[test]
    fn rejects_archive_entries_that_escape_the_destination() {
        let root = Path::new(r"C:\Apps\TinyMouse");
        assert_eq!(
            destination_for(root, r"sub\TinyMouse.exe").unwrap(),
            root.join("sub").join("TinyMouse.exe")
        );
        assert!(destination_for(root, r"..\evil.exe").is_err());
        assert!(destination_for(root, r"sub\..\..\evil.exe").is_err());
        assert!(destination_for(root, r"\absolute.exe").is_err());
        assert!(destination_for(root, r"C:\absolute.exe").is_err());
        assert!(destination_for(root, r"file.txt:stream").is_err());
        assert!(destination_for(root, "").is_err());
    }

    #[test]
    fn expands_user_to_the_profile_directory() {
        // %USER% is not a standard Windows variable; the installer maps it to
        // the profile folder so the supplied installer-config.ini works as is.
        let expanded = expand_vars_with(r"%USER%\AppData\Local\TinyMouse\\", env_var);
        #[cfg(windows)]
        {
            let expanded = expanded.expect("USERPROFILE definido en Windows");
            let profile = std::env::var("USERPROFILE").unwrap();
            assert!(expanded.starts_with(&profile), "{expanded}");
            assert!(expanded.ends_with(r"\AppData\Local\TinyMouse\\"));
        }
        #[cfg(not(windows))]
        let _ = expanded;
    }
}
