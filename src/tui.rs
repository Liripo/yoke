use std::{
    cell::RefCell,
    env,
    io::{self, IsTerminal, Write},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use nsh_core::JsonValue;
use nsh_core::clipboard::{ClipboardBackend, MemoryClipboard};
use nsh_platform_tui::{
    AppOptions, AppView, Bundle, ColorDepth, CursorStyle, Handled, Input, Modifiers, MouseButton,
    MouseInput, MouseKind, RunEvent,
};
use ratatui::crossterm::{
    cursor::SetCursorStyle,
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind,
    },
    execute,
};
use ratatui::{
    buffer::{Buffer, Cell, CellDiffOption},
    style::{Color, Modifier},
};
use terminal_colorsaurus::{QueryOptions, ThemeMode, color_palette};

pub fn run() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "the TUI requires an interactive terminal. Run `yoke exec --help` for command-line usage"
    );
    let mut options = AppOptions::default();
    if env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        options.capabilities.colors = ColorDepth::Monochrome;
    } else if env::var("TERM")
        .ok()
        .is_some_and(|term| term.ends_with("-256color"))
        && env::var_os("COLORTERM").is_none()
    {
        options.capabilities.colors = ColorDepth::Ansi256;
    }
    let palette = (options.capabilities.colors != ColorDepth::Monochrome)
        .then(|| {
            let mut query = QueryOptions::default();
            query.timeout = Duration::from_millis(150);
            color_palette(query).ok()
        })
        .flatten();
    let light_background = palette.as_ref().map_or_else(
        || {
            env::var("COLORFGBG")
                .ok()
                .and_then(|value| value.rsplit(';').next()?.parse::<u8>().ok())
                .is_some_and(|background| matches!(background, 7 | 9..=15))
        },
        |palette| palette.theme_mode() == ThemeMode::Light,
    );
    if light_background {
        options.capabilities.background = nsh_core::platform::ColorScheme::Light;
    }
    let (background, foreground) = match palette {
        Some(palette) => (
            palette.background.scale_to_8bit().into(),
            palette.foreground.scale_to_8bit().into(),
        ),
        None if light_background => ([250, 247, 240], [40, 34, 28]),
        None => ([59, 64, 76], [243, 237, 227]),
    };
    options.capabilities.background_color = Some(background);
    options.capabilities.foreground_color = Some(foreground);
    options.ui_sets.push(yoke::registry());
    let remote_clipboard = env::var_os("SSH_CONNECTION").is_some_and(|value| !value.is_empty());
    options.host.set_params(serde_json::Map::from_iter([
        ("copyOnMouseRelease".into(), JsonValue::Bool(true)),
        (
            "systemClipboardImages".into(),
            JsonValue::Bool(!remote_clipboard),
        ),
    ]));
    let clipboard = Arc::new(TerminalClipboard {
        remote: remote_clipboard,
        ..TerminalClipboard::default()
    });
    options.clipboard = Some(clipboard.clone());
    let monochrome = options.capabilities.colors == ColorDepth::Monochrome;
    let mut surface = AppView::new(options);
    surface.load(Bundle::source(
        include_str!(concat!(env!("OUT_DIR"), "/yoke-ui.js")).into(),
    ))?;
    run_terminal(surface, &clipboard, monochrome)
}

#[derive(Default)]
struct TerminalClipboard {
    system: Mutex<Option<arboard::Clipboard>>,
    memory: MemoryClipboard,
    remote: bool,
    pending: Mutex<Option<String>>,
    copied: AtomicBool,
}

impl TerminalClipboard {
    fn with_system<T>(
        &self,
        operation: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> Result<T, arboard::Error> {
        let mut clipboard = self
            .system
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // Keep the handle alive while the TUI owns the clipboard on Linux.
        if clipboard.is_none() {
            *clipboard = Some(arboard::Clipboard::new()?);
        }
        operation(clipboard.as_mut().expect("clipboard is initialized"))
    }

    fn flush(&self) -> io::Result<()> {
        let text = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(text) = text {
            let mut stdout = io::stdout().lock();
            write!(stdout, "\x1b]52;c;{}\x07", STANDARD.encode(text))?;
            stdout.flush()?;
        }
        Ok(())
    }
}

impl ClipboardBackend for TerminalClipboard {
    fn text(&self) -> Option<String> {
        if self.remote {
            return self.memory.text();
        }
        match self.with_system(arboard::Clipboard::get_text) {
            Ok(text) => Some(text),
            Err(arboard::Error::ContentNotAvailable) => None,
            Err(_) => self.memory.text(),
        }
    }

    fn set_text(&self, text: Option<String>) {
        let use_terminal = self.remote
            || self
                .with_system(|clipboard| match &text {
                    Some(text) => clipboard.set_text(text.as_str()),
                    None => clipboard.clear(),
                })
                .is_err();
        if use_terminal {
            *self
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = text
                .as_ref()
                .filter(|text| !text.is_empty() && text.len() <= 64 * 1024)
                .cloned();
        }
        let copied = text.as_ref().is_some_and(|text| !text.is_empty());
        self.memory.set_text(text);
        if copied {
            self.copied.store(true, Ordering::Relaxed);
        }
    }
}

fn expand_copied_selection(buffer: &mut Buffer, monochrome: bool) {
    let area = buffer.area;
    let width = usize::from(area.width);
    if width == 0 {
        return;
    }
    let selected_background = |cell: &Cell| {
        (cell.modifier.contains(Modifier::REVERSED)
            && !(monochrome && cell.modifier.contains(Modifier::UNDERLINED)))
        .then_some(cell.fg)
    };
    let mut padding = Vec::new();
    for (index, cell) in buffer.content.iter().enumerate() {
        if cell.symbol() != " "
            || cell.diff_option == CellDiffOption::Skip
            || cell.modifier.contains(Modifier::REVERSED)
        {
            continue;
        }
        let column = index % width;
        let neighbors = [
            (column != 0).then(|| index - 1),
            (column + 1 < width).then(|| index + 1),
            index.checked_sub(width),
            Some(index + width),
        ];
        if let Some(color) = neighbors
            .into_iter()
            .flatten()
            .filter_map(|index| buffer.content.get(index))
            .find_map(selected_background)
        {
            padding.push((index, color));
        }
    }
    // Apply after finding the edges so the padding cannot extend itself.
    for (index, color) in padding {
        let cell = &mut buffer.content[index];
        if color == Color::Reset {
            cell.modifier.insert(Modifier::REVERSED);
        } else {
            cell.bg = color;
        }
    }
}

fn run_terminal(
    mut surface: AppView,
    clipboard: &TerminalClipboard,
    monochrome: bool,
) -> Result<()> {
    const POLL_INTERVAL: Duration = Duration::from_millis(16);
    const COPY_FLASH_DURATION: Duration = Duration::from_millis(250);
    let app_error = Rc::new(RefCell::new(None));
    let reported = Rc::clone(&app_error);
    surface.on_app_error(move |error| {
        *reported.borrow_mut() = Some(io::Error::other(error.to_string()));
    });
    let mut terminal = ratatui::try_init().context("open terminal")?;
    let result = (|| {
        execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
        let mut redraw = true;
        let mut copy_flash_until = None;
        let mut cursor_style = CursorStyle::Default;
        #[cfg(windows)]
        let mut path_paste = PathPasteBurst::default();
        loop {
            #[cfg(windows)]
            if let Some(text) = path_paste.expire(Instant::now()) {
                notify_image_path_paste(&mut surface, text);
                redraw = true;
            }
            if clipboard.copied.swap(false, Ordering::Relaxed) {
                copy_flash_until = Some(Instant::now() + COPY_FLASH_DURATION);
                redraw = true;
            } else if copy_flash_until.is_some_and(|until| until <= Instant::now()) {
                copy_flash_until = None;
                redraw = true;
            }
            if redraw
                || surface
                    .next_frame_deadline()
                    .is_some_and(|due| due <= Instant::now())
            {
                if copy_flash_until.is_some() {
                    terminal.draw(|frame| {
                        surface.render(frame, frame.area());
                        expand_copied_selection(frame.buffer_mut(), monochrome);
                    })?;
                } else {
                    surface.draw_terminal(&mut terminal)?;
                }
                redraw = false;
            }
            if let Some(error) = app_error.borrow_mut().take() {
                return Err(error);
            }
            if surface.exit_requested() || yoke::take_terminal_exit_request() {
                return Ok(());
            }
            if cursor_style != surface.cursor_style() {
                cursor_style = surface.cursor_style();
                let style = match cursor_style {
                    CursorStyle::Bar => SetCursorStyle::BlinkingBar,
                    _ => SetCursorStyle::DefaultUserShape,
                };
                execute!(io::stdout(), style)?;
            }
            clipboard.flush()?;
            yoke::flush_terminal_program_status()?;
            let wait = surface.next_frame_deadline().map_or(POLL_INTERVAL, |due| {
                due.saturating_duration_since(Instant::now())
                    .min(POLL_INTERVAL)
            });
            match poll(wait)? {
                RunEvent::Input(input) => {
                    if !matches!(input, Input::Key { release: true, .. })
                        && !matches!(&input, Input::Mouse(mouse) if matches!(mouse.kind, MouseKind::Move))
                        && copy_flash_until.take().is_some()
                    {
                        redraw = true;
                    }
                    #[cfg(windows)]
                    let pasted_path = path_paste.observe(&input, Instant::now());
                    #[cfg(windows)]
                    let text_input = PathPasteBurst::text_input(&input).is_some();
                    #[cfg(windows)]
                    if !text_input {
                        if let Some(text) = pasted_path.as_ref() {
                            notify_image_path_paste(&mut surface, text.clone());
                        }
                    }
                    handle_input(&mut surface, input);
                    #[cfg(windows)]
                    if text_input {
                        if let Some(text) = pasted_path {
                            notify_image_path_paste(&mut surface, text);
                        }
                    }
                }
                RunEvent::Redraw => redraw = true,
                RunEvent::Exit => return Ok(()),
                _ => {}
            }
        }
    })();
    surface.stop();
    let program_status = yoke::flush_terminal_program_status();
    let reset_input = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        SetCursorStyle::DefaultUserShape,
    );
    let restore = ratatui::try_restore();
    result
        .and(program_status)
        .and(reset_input)
        .and(restore)
        .context("run terminal chat")
}

fn handle_input(surface: &mut AppView, input: Input) {
    let mouse_release = matches!(
        &input,
        Input::Mouse(mouse) if matches!(mouse.kind, MouseKind::Up(MouseButton::Left))
    );
    // Terminals such as Rex upload a pasted image and send its quoted path.
    // Keep normal paste routing (including search/dialog fields), then notify
    // the composer so it can turn only an image-path paste into attachments.
    let pasted_paths = match &input {
        Input::Paste(text) if possible_image_path_paste(text) => Some(text.clone()),
        _ => None,
    };
    let draft_text = match &input {
        Input::Key {
            key,
            modifiers,
            release: false,
        } if !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.cmd
            && key.chars().count() == 1
            && !key.starts_with(char::is_control) =>
        {
            Some(key.clone())
        }
        Input::Paste(text) => Some(text.clone()),
        _ => None,
    };
    match surface.handle(input) {
        Handled::Yes if mouse_release => {
            // NSH copies a nonempty selection on Ctrl+Insert without quitting
            // when the release only completed a click.
            surface.handle(Input::Key {
                key: "Insert".into(),
                modifiers: Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
                release: false,
            });
        }
        Handled::Ignored if let Some(text) = draft_text => {
            let _ = surface
                .host()
                .send("yoke.composer-input", JsonValue::String(text));
        }
        _ => {}
    }
    if let Some(text) = pasted_paths {
        notify_image_path_paste(surface, text);
    }
}

fn notify_image_path_paste(surface: &mut AppView, text: String) {
    let _ = surface
        .host()
        .send("yoke.composer-paste", JsonValue::String(text));
}

// Windows' console turns terminal pastes into ordinary character events;
// crossterm's Windows reader never emits Event::Paste. Observe fast bursts
// as Codex does, while leaving every original editor input unchanged.
#[cfg(any(windows, test))]
#[derive(Default)]
struct PathPasteBurst {
    text: String,
    chars: usize,
    last: Option<Instant>,
    active: bool,
}

#[cfg(any(windows, test))]
impl PathPasteBurst {
    const CHAR_GAP: Duration = Duration::from_millis(8);
    const IDLE: Duration = Duration::from_millis(60);

    fn text_input(input: &Input) -> Option<&str> {
        match input {
            Input::Key {
                key,
                modifiers,
                release: false,
            } if !modifiers.ctrl
                && !modifiers.alt
                && !modifiers.cmd
                && key.chars().count() == 1
                && !key.starts_with(char::is_control) =>
            {
                Some(key)
            }
            _ => None,
        }
    }

    fn observe(&mut self, input: &Input, now: Instant) -> Option<String> {
        // Windows also sends key releases for pasted characters.
        if matches!(input, Input::Key { release: true, .. })
            || matches!(input, Input::Mouse(mouse) if matches!(mouse.kind, MouseKind::Move))
        {
            return None;
        }
        let Some(text) = Self::text_input(input) else {
            return self.finish();
        };
        let expired = self.expire(now);
        self.last = Some(now);
        self.text.push_str(text);
        self.chars += 1;
        self.active |= self.chars >= 3;
        if self.text.len() > 16 * 1024 {
            let _ = self.finish();
            return expired;
        }
        // Rex quotes paths with spaces. A closing quote gives a safe boundary
        // even when the user immediately types a description after the image.
        let candidate = self.text.trim_end();
        let quoted_path = candidate
            .as_bytes()
            .last()
            .filter(|quote| matches!(**quote, b'\'' | b'"'))
            .and_then(|quote| candidate[..candidate.len() - 1].rfind(*quote as char))
            .map(|start| &candidate[start..])
            .filter(|path| possible_image_path_paste(path));
        if self.active
            && let Some(path) = quoted_path
        {
            let text = path.to_owned();
            self.text.clear();
            self.chars = 0;
            return expired.or(Some(text));
        }
        expired
    }

    fn expire(&mut self, now: Instant) -> Option<String> {
        let gap = if self.active {
            Self::IDLE
        } else {
            Self::CHAR_GAP
        };
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) > gap)
        {
            return self.finish();
        }
        None
    }

    fn finish(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.text);
        let candidate = self.active && possible_image_path_paste(&text);
        self.chars = 0;
        self.last = None;
        self.active = false;
        candidate.then_some(text)
    }
}

fn possible_image_path_paste(text: &str) -> bool {
    let text = text.trim();
    // Only a cheap shape check on the render thread. File validation and image
    // conversion run asynchronously through Conversation on the frontend.
    let suffix = text.trim_end_matches(['\'', '"']).to_ascii_lowercase();
    text.len() <= 16 * 1024
        && [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"]
            .iter()
            .any(|extension| suffix.ends_with(extension))
        && (text.starts_with(|ch| matches!(ch, '/' | '\\' | '\'' | '"'))
            || text
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
            || (text.as_bytes().get(1) == Some(&b':')
                && text
                    .as_bytes()
                    .first()
                    .is_some_and(|byte| byte.is_ascii_alphabetic())))
}

fn modifiers(keys: KeyModifiers) -> Modifiers {
    Modifiers {
        ctrl: keys.contains(KeyModifiers::CONTROL),
        alt: keys.contains(KeyModifiers::ALT),
        shift: keys.contains(KeyModifiers::SHIFT),
        cmd: keys.contains(KeyModifiers::SUPER),
        ..Default::default()
    }
}

fn poll(timeout: Duration) -> io::Result<RunEvent> {
    if !event::poll(timeout)? {
        return Ok(RunEvent::Idle);
    }
    let input = match event::read()? {
        Event::Resize(_, _) => return Ok(RunEvent::Redraw),
        Event::FocusGained => Input::Focus(true),
        Event::FocusLost => Input::Focus(false),
        Event::Paste(value) => Input::Paste(value),
        Event::Key(key) => {
            let modifiers = modifiers(key.modifiers);
            let name = match key.code {
                KeyCode::Char(ch) => ch.to_string(),
                KeyCode::Backspace => "Backspace".into(),
                KeyCode::Delete => "Delete".into(),
                KeyCode::Enter => "Enter".into(),
                KeyCode::Esc => "Escape".into(),
                KeyCode::BackTab | KeyCode::Tab => "Tab".into(),
                KeyCode::PageUp => "PageUp".into(),
                KeyCode::PageDown => "PageDown".into(),
                other => other.to_string(),
            };
            Input::Key {
                key: name,
                modifiers,
                release: key.kind == KeyEventKind::Release,
            }
        }
        Event::Mouse(event) => {
            let button = |button| match button {
                event::MouseButton::Left => MouseButton::Left,
                event::MouseButton::Right => MouseButton::Right,
                event::MouseButton::Middle => MouseButton::Middle,
            };
            let mut mouse = MouseInput::default();
            mouse.column = event.column;
            mouse.row = event.row;
            mouse.modifiers = modifiers(event.modifiers);
            mouse.kind = match event.kind {
                MouseEventKind::Down(b) => MouseKind::Down(button(b)),
                MouseEventKind::Up(b) => MouseKind::Up(button(b)),
                MouseEventKind::Drag(_) | MouseEventKind::Moved => MouseKind::Move,
                MouseEventKind::ScrollUp => MouseKind::Wheel { x: 0, y: -1 },
                MouseEventKind::ScrollDown => MouseKind::Wheel { x: 0, y: 1 },
                MouseEventKind::ScrollLeft => MouseKind::Wheel { x: -1, y: 0 },
                MouseEventKind::ScrollRight => MouseKind::Wheel { x: 1, y: 0 },
            };
            Input::Mouse(mouse)
        }
    };
    Ok(RunEvent::Input(input))
}

#[cfg(test)]
mod paste_burst_tests {
    use super::*;

    fn key(text: &str) -> Input {
        Input::Key {
            key: text.to_owned(),
            modifiers: Modifiers::default(),
            release: false,
        }
    }

    fn feed(burst: &mut PathPasteBurst, text: &str, start: Instant, gap: Duration) -> Vec<String> {
        text.chars()
            .enumerate()
            .filter_map(|(index, ch)| {
                burst.observe(&key(&ch.to_string()), start + gap * index as u32)
            })
            .collect()
    }

    #[test]
    fn quoted_image_finishes_before_following_text_and_ignores_releases() {
        let mut burst = PathPasteBurst::default();
        let start = Instant::now();
        let path = r#""C:\image paste 图.png""#;
        let output = feed(
            &mut burst,
            &format!("{path}explain"),
            start,
            Duration::from_millis(1),
        );
        assert_eq!(output, [path]);
        let release = Input::Key {
            key: "n".into(),
            modifiers: Modifiers::default(),
            release: true,
        };
        assert_eq!(
            burst.observe(&release, start + Duration::from_millis(30)),
            None
        );
        assert_eq!(burst.expire(start + Duration::from_secs(1)), None);
    }

    #[test]
    fn adjacent_text_paste_does_not_hide_a_quoted_image_path() {
        let mut burst = PathPasteBurst::default();
        let start = Instant::now();
        let path = r#""C:\image paste 图.png""#;
        let output = feed(
            &mut burst,
            &format!("FAIL_IMAGE_PASTE{path}explain"),
            start,
            Duration::from_millis(1),
        );
        assert_eq!(output, [path]);
    }

    #[test]
    fn unquoted_image_waits_for_idle_or_a_non_character() {
        let path = r"C:\image.png";
        let start = Instant::now();
        let mut burst = PathPasteBurst::default();
        assert!(feed(&mut burst, path, start, Duration::from_millis(1)).is_empty());
        assert_eq!(burst.expire(start + Duration::from_millis(50)), None);
        assert_eq!(
            burst.expire(start + Duration::from_millis(90)),
            Some(path.into())
        );
        assert!(feed(&mut burst, path, start, Duration::from_millis(1)).is_empty());
        assert_eq!(
            burst.observe(&key("Enter"), start + Duration::from_millis(20)),
            Some(path.into())
        );
    }

    #[test]
    fn windows_key_releases_do_not_split_a_paste() {
        let start = Instant::now();
        let mut burst = PathPasteBurst::default();
        let path = r"C:\image.png";
        for (index, ch) in path.chars().enumerate() {
            let now = start + Duration::from_millis(index as u64);
            assert_eq!(burst.observe(&key(&ch.to_string()), now), None);
            let release = Input::Key {
                key: ch.to_string(),
                modifiers: Modifiers::default(),
                release: true,
            };
            assert_eq!(burst.observe(&release, now), None);
        }
        assert_eq!(
            burst.expire(start + Duration::from_secs(1)),
            Some(path.into())
        );
    }

    #[test]
    fn slash_commands_and_other_files_do_not_start_image_imports() {
        let start = Instant::now();
        let mut burst = PathPasteBurst::default();
        assert!(feed(&mut burst, "/help", start, Duration::from_millis(1)).is_empty());
        assert_eq!(
            burst.observe(&key("Enter"), start + Duration::from_millis(20)),
            None
        );
        assert!(!possible_image_path_paste("/help"));
        assert!(!possible_image_path_paste(r"C:\report.txt"));
        assert!(possible_image_path_paste(r#""C:\image.png""#));
    }

    #[test]
    fn slow_typing_and_fast_ordinary_text_are_not_path_pastes() {
        let start = Instant::now();
        let mut burst = PathPasteBurst::default();
        assert!(
            feed(
                &mut burst,
                r"C:\image.png",
                start,
                Duration::from_millis(20)
            )
            .is_empty()
        );
        assert_eq!(burst.expire(start + Duration::from_secs(1)), None);
        assert!(feed(&mut burst, "plain text", start, Duration::from_millis(1)).is_empty());
        assert_eq!(
            burst.observe(&key("Enter"), start + Duration::from_millis(20)),
            None
        );
    }
}
