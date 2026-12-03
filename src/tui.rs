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
use nsh_core::clipboard::{ClipboardBackend, MemoryClipboard};
use nsh_core::{Command, JsonValue};
use nsh_platform_tui::{
    AppOptions, AppView, Bundle, ColorDepth, CursorStyle, Handled, Input, Modifiers, MouseButton,
    MouseInput, MouseKind, NativeComponent, RunEvent,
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
    layout::Rect,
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
    options.host.set_params(serde_json::Map::from_iter([(
        "composerBackground".into(),
        JsonValue::Bool(true),
    )]));
    let clipboard = Arc::new(TerminalClipboard {
        remote: env::var_os("SSH_CONNECTION").is_some_and(|value| !value.is_empty()),
        ..TerminalClipboard::default()
    });
    options.clipboard = Some(clipboard.clone());
    let monochrome = options.capabilities.colors == ColorDepth::Monochrome;
    let mut surface = AppView::new(options);
    surface
        .register_component(
            "yoke.composer-background",
            Box::new(move || {
                Box::new(ComposerBackground {
                    monochrome,
                    has_selection: false,
                })
            }),
        )
        .map_err(anyhow::Error::msg)?;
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

struct ComposerBackground {
    monochrome: bool,
    has_selection: bool,
}

impl NativeComponent for ComposerBackground {
    fn render(&mut self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let clear_reverse_focus = self.monochrome && !self.has_selection;
        for row in area.y..area.bottom() {
            // The first cell is in the prompt gutter, outside NSH's input band.
            let background = buffer[(area.x, row)].bg;
            for column in area.x..area.right() {
                let cell = &mut buffer[(column, row)];
                cell.bg = background;
                if clear_reverse_focus {
                    cell.modifier
                        .remove(Modifier::REVERSED | Modifier::UNDERLINED);
                }
            }
        }
    }

    fn set_props(&mut self, props: &[(Arc<str>, Option<JsonValue>)]) {
        if let Some((_, value)) = props
            .iter()
            .find(|(name, _)| name.as_ref() == "hasSelection")
        {
            self.has_selection = value.as_ref().and_then(JsonValue::as_bool).unwrap_or(false);
        }
    }

    fn command(&mut self, _: &Command) -> bool {
        false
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
        loop {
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
                    handle_input(&mut surface, input);
                }
                RunEvent::Redraw => redraw = true,
                RunEvent::Exit => return Ok(()),
                _ => {}
            }
        }
    })();
    surface.stop();
    let reset_input = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        SetCursorStyle::DefaultUserShape,
    );
    let restore = ratatui::try_restore();
    result
        .and(reset_input)
        .and(restore)
        .context("run terminal chat")
}

fn handle_input(surface: &mut AppView, input: Input) {
    let mouse_release = matches!(
        &input,
        Input::Mouse(mouse) if matches!(mouse.kind, MouseKind::Up(MouseButton::Left))
    );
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
