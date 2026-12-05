//! Queue OSC 7501 reports for the terminal render loop to write outside NSH callbacks.

use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Write},
    sync::{Mutex, OnceLock},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};

const MAX_PENDING: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
}

impl State {
    fn parse(state: &str) -> Option<Self> {
        match state {
            "idle" => Some(Self::Idle),
            "working" => Some(Self::Working),
            "blocked" => Some(Self::Blocked),
            "done" => Some(Self::Done),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Error => "error",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Idle => "等待输入",
            Self::Working => "正在处理",
            Self::Blocked => "等待审批",
            Self::Done => "任务完成",
            Self::Error => "任务失败",
        }
    }
}

#[derive(Default)]
struct Pending {
    states: VecDeque<State>,
    last: Option<State>,
}

impl Pending {
    fn report(&mut self, state: &str, interactive: bool) -> bool {
        let Some(state) = State::parse(state).filter(|_| interactive) else {
            return false;
        };
        if self.last == Some(state) {
            return true;
        }
        if self.states.len() == MAX_PENDING {
            self.states.pop_front();
        }
        self.states.push_back(state);
        self.last = Some(state);
        true
    }

    fn take(&mut self) -> VecDeque<State> {
        std::mem::take(&mut self.states)
    }
}

fn pending() -> &'static Mutex<Pending> {
    static PENDING: OnceLock<Mutex<Pending>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(Pending::default()))
}

/// Queue a supported status only while stdout is a terminal, without writing from a host callback.
pub(crate) fn report(state: &str) -> bool {
    if !io::stdout().is_terminal() {
        return false;
    }
    pending()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .report(state, true)
}

/// Write CLI status to an interactive stderr, keeping reply and JSON stdout untouched.
pub(crate) fn report_cli(state: &str) -> bool {
    let stderr = io::stderr();
    if !stderr.is_terminal() {
        return false;
    }
    report_cli_to(&mut stderr.lock(), state, true)
}

fn report_cli_to(writer: &mut impl Write, state: &str, interactive: bool) -> bool {
    let Some(state) = State::parse(state).filter(|_| interactive) else {
        return false;
    };
    write_reports(writer, VecDeque::from([state])).is_ok()
}

/// Drain queued reports after rendering, releasing the queue before locking stdout.
pub(crate) fn flush() -> io::Result<()> {
    let states = pending()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if states.is_empty() {
        return Ok(());
    }
    write_reports(&mut io::stdout().lock(), states)
}

fn write_reports(writer: &mut impl Write, states: VecDeque<State>) -> io::Result<()> {
    if states.is_empty() {
        return Ok(());
    }
    let mut output = String::new();
    for state in states {
        output.push_str("\x1b]7501;state=");
        output.push_str(state.name());
        output.push_str(":app=yoke");
        if state == State::Blocked {
            output.push_str(":kind=permission");
        }
        output.push_str(":msg=");
        output.push_str(&STANDARD.encode(state.message()));
        output.push_str("\x1b\\");
    }
    writer.write_all(output.as_bytes())?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(states: &[State]) -> Vec<u8> {
        let mut output = Vec::new();
        write_reports(&mut output, states.iter().copied().collect()).unwrap();
        output
    }

    #[test]
    fn complete_root_reports_use_base64_utf8_and_st() {
        for state in [
            State::Idle,
            State::Working,
            State::Blocked,
            State::Done,
            State::Error,
        ] {
            let output = encoded(&[state]);
            let output = std::str::from_utf8(&output).unwrap();
            assert!(output.starts_with(&format!("\x1b]7501;state={}:app=yoke", state.name())));
            assert!(output.ends_with("\x1b\\"));
            assert!(!output.contains(":id="));
            assert_eq!(output.contains(":kind=permission"), state == State::Blocked);
            let payload = output
                .split_once(":msg=")
                .unwrap()
                .1
                .strip_suffix("\x1b\\")
                .unwrap();
            let decoded = STANDARD.decode(payload).unwrap();
            assert_eq!(std::str::from_utf8(&decoded).unwrap(), state.message());
            assert!(decoded.len() <= 2048);
            assert!(!state.message().chars().any(char::is_control));
            assert!(output.len() <= 4096);
        }
    }

    #[test]
    fn completion_has_an_exact_standard_sequence() {
        assert_eq!(
            encoded(&[State::Done]),
            b"\x1b]7501;state=done:app=yoke:msg=5Lu75Yqh5a6M5oiQ\x1b\\"
        );
    }

    #[test]
    fn invalid_states_and_non_terminal_output_do_not_queue() {
        let mut pending = Pending::default();
        for state in ["", "clear", "DONE", "done:app=other", "done\x07"] {
            assert!(!pending.report(state, true));
        }
        for state in ["idle", "working", "blocked", "done", "error"] {
            assert!(!pending.report(state, false));
        }
        assert!(pending.states.is_empty());
        assert_eq!(pending.last, None);
        assert!(encoded(&[]).is_empty());
    }

    #[test]
    fn cli_uses_the_same_frame_only_for_valid_interactive_states() {
        let mut output = Vec::new();
        assert!(!report_cli_to(&mut output, "working", false));
        assert!(!report_cli_to(&mut output, "clear", true));
        assert!(output.is_empty());
        assert!(report_cli_to(&mut output, "working", true));
        assert!(report_cli_to(&mut output, "done", true));
        assert_eq!(output, encoded(&[State::Working, State::Done]));
    }

    #[test]
    fn cli_write_failure_does_not_escape_as_an_error() {
        struct FailingWriter;
        impl Write for FailingWriter {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }

            fn flush(&mut self) -> io::Result<()> {
                panic!("a failed write must not flush")
            }
        }
        assert!(!report_cli_to(&mut FailingWriter, "error", true));
    }

    #[test]
    fn cli_flush_failure_is_reported_as_false() {
        struct FailingFlush(Vec<u8>);
        impl Write for FailingFlush {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
        }
        let mut output = FailingFlush(Vec::new());
        assert!(!report_cli_to(&mut output, "done", true));
        assert_eq!(output.0, encoded(&[State::Done]));
    }

    #[test]
    fn repeated_states_are_skipped_even_after_a_flush() {
        let mut pending = Pending::default();
        assert!(pending.report("working", true));
        assert!(pending.report("working", true));
        assert_eq!(pending.take(), VecDeque::from([State::Working]));
        assert!(pending.report("working", true));
        assert!(pending.states.is_empty());
        assert!(pending.report("done", true));
        assert_eq!(pending.take(), VecDeque::from([State::Done]));
    }

    #[test]
    fn state_changes_remain_in_submission_order() {
        let mut pending = Pending::default();
        for state in ["working", "blocked", "working", "done"] {
            assert!(pending.report(state, true));
        }
        assert_eq!(
            pending.take(),
            VecDeque::from([State::Working, State::Blocked, State::Working, State::Done])
        );
    }

    #[test]
    fn queue_discards_oldest_reports_at_its_limit() {
        let mut pending = Pending::default();
        let reports = [State::Idle, State::Working, State::Done];
        for index in 0..(MAX_PENDING + 11) {
            assert!(pending.report(reports[index % reports.len()].name(), true));
            assert!(pending.states.len() <= MAX_PENDING);
        }
        let expected: VecDeque<_> = (11..(MAX_PENDING + 11))
            .map(|index| reports[index % reports.len()])
            .collect();
        assert_eq!(pending.take(), expected);
    }

    #[test]
    fn writes_one_batch_and_flushes_once() {
        #[derive(Default)]
        struct Writer {
            bytes: Vec<u8>,
            writes: usize,
            flushes: usize,
        }
        impl Write for Writer {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.writes += 1;
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                self.flushes += 1;
                Ok(())
            }
        }
        let mut writer = Writer::default();
        write_reports(&mut writer, VecDeque::from([State::Working, State::Done])).unwrap();
        assert_eq!(writer.bytes, encoded(&[State::Working, State::Done]));
        assert_eq!(writer.writes, 1);
        assert_eq!(writer.flushes, 1);
    }
}
