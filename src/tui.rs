use std::{
    cell::{Cell, RefCell},
    env,
    io::{self, IsTerminal},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use nsh_core::{Command, JsonValue};
use nsh_platform_tui::{
    AppOptions, AppView, Bundle, ColorDepth, CursorStyle, Input, Modifiers, MouseButton,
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
use ratatui::{buffer::Buffer, layout::Rect, style::Modifier};

pub fn run(dev: bool) -> Result<()> {
    #[cfg(not(feature = "tui-dev"))]
    ensure!(
        !dev,
        "terminal hot reload requires a build with `--features tui-dev`"
    );
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "the TUI requires an interactive terminal. Run `yoke exec --help` for command-line usage"
    );
    let mut options = AppOptions::default();
    let light_background = env::var("COLORFGBG")
        .ok()
        .and_then(|value| value.rsplit(';').next()?.parse::<u8>().ok())
        .is_some_and(|background| matches!(background, 7 | 9..=15));
    if light_background {
        options.capabilities.background = nsh_core::platform::ColorScheme::Light;
    }
    options.capabilities.background_color = Some([if light_background { 255 } else { 0 }; 3]);
    if env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        options.capabilities.colors = ColorDepth::Monochrome;
    } else if env::var("TERM")
        .ok()
        .is_some_and(|term| term.ends_with("-256color"))
        && env::var_os("COLORTERM").is_none()
    {
        options.capabilities.colors = ColorDepth::Ansi256;
    }
    options.ui_sets.push(yoke::registry());
    #[cfg(feature = "tui-dev")]
    let sets = options.ui_sets.clone();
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
    #[cfg(feature = "tui-dev")]
    if dev {
        return crate::ui_dev::run("ui/App.tsx", &sets, None, |url| {
            surface
                .connect_dev_server(url)
                .context("connect the terminal development server")?;
            run_terminal(surface, true)
        });
    }
    surface.load(Bundle::source(
        include_str!(concat!(env!("OUT_DIR"), "/yoke-ui.js")).into(),
    ))?;
    run_terminal(surface, false)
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

fn run_terminal(mut surface: AppView, dev: bool) -> Result<()> {
    let app_error = Rc::new(RefCell::new(None));
    if !dev {
        let reported = Rc::clone(&app_error);
        surface.on_app_error(move |error| {
            *reported.borrow_mut() = Some(io::Error::other(error.to_string()));
        });
    }
    let cursor_style = Rc::new(Cell::new(None));
    let requested = Rc::clone(&cursor_style);
    surface.on_cursor_style_changed(move |style| requested.set(Some(style)));
    let mut terminal = ratatui::try_init().context("open terminal")?;
    let result = (|| {
        execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
        nsh_platform_tui::run_app(&mut terminal, &mut surface, |timeout| {
            if let Some(error) = app_error.borrow_mut().take() {
                return Err(error);
            }
            if let Some(style) = cursor_style.take() {
                let style = match style {
                    CursorStyle::Bar => SetCursorStyle::SteadyBlock,
                    _ => SetCursorStyle::DefaultUserShape,
                };
                execute!(io::stdout(), style)?;
            }
            poll(timeout)
        })
    })();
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
            if modifiers.ctrl && key.code == KeyCode::Char('c') && key.kind != KeyEventKind::Release
            {
                return Ok(RunEvent::Exit);
            }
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
