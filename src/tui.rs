use std::{
    cell::RefCell,
    io::{self, IsTerminal},
    rc::Rc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use nsh_platform_tui::{
    AppOptions, AppView, Bundle, Input, Modifiers, MouseButton, MouseInput, MouseKind, RunEvent,
};
use ratatui::crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind,
    },
    execute,
};

pub fn run() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "the TUI requires an interactive terminal. Run `yoke exec --help` for command-line usage"
    );
    let mut options = AppOptions::default();
    options.ui_sets.push(yoke::registry());
    let mut surface = AppView::new(options);
    let app_error = Rc::new(RefCell::new(None));
    let reported = Rc::clone(&app_error);
    surface.on_app_error(move |error| {
        *reported.borrow_mut() = Some(io::Error::other(error.to_string()));
    });
    surface.load(Bundle::source(
        include_str!(concat!(env!("OUT_DIR"), "/yoke-ui.js")).into(),
    ))?;
    let mut terminal = ratatui::try_init().context("open terminal")?;
    let result = (|| {
        execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
        nsh_platform_tui::run_app(&mut terminal, &mut surface, |timeout| {
            if let Some(error) = app_error.borrow_mut().take() {
                return Err(error);
            }
            poll(timeout)
        })
    })();
    let reset_input = execute!(io::stdout(), DisableBracketedPaste, DisableMouseCapture);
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
