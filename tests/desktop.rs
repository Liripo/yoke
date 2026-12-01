#![cfg(all(windows, feature = "gui"))]

use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
fn desktop_dispatches_the_windows_sandbox_helper_before_parsing_gui_arguments() {
    let policy = workbench_appcontainer::Policy::default();
    let mut child = Command::new(env!("CARGO_BIN_EXE_yoke-desktop"))
        .current_dir(std::env::var_os("SystemRoot").unwrap())
        .arg(workbench_appcontainer::FLAG)
        .arg(policy.encoded())
        .args(["cmd.exe", "/d", "/c", "exit /b 7"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("desktop sandbox helper did not exit: {output:?}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(7), "{output:?}");
}
