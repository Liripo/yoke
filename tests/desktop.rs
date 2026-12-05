#![cfg(all(windows, feature = "gui"))]

use std::{
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
fn desktop_dispatches_the_windows_sandbox_helper_before_parsing_gui_arguments() {
    let system_root = std::env::var_os("SystemRoot").unwrap();
    let system_bin = std::path::Path::new(&system_root).join("System32");
    let scratch = tempfile::tempdir().unwrap();
    let mut shell = Command::new(system_bin.join("cmd.exe"));
    shell
        .env_clear()
        .env("SystemRoot", &system_root)
        .env("SystemDrive", std::env::var_os("SystemDrive").unwrap())
        .env("PATH", &system_bin)
        .env("LOCALAPPDATA", scratch.path())
        .env("TMPDIR", scratch.path())
        .env("TMP", scratch.path())
        .env("TEMP", scratch.path())
        .current_dir(scratch.path())
        .args(["/d", "/s", "/c"])
        .raw_arg(r#""exit /b 7""#);
    let wrapper = yoke::windows_sandbox::command(
        yoke::windows_sandbox::Policy {
            write: vec![scratch.path().to_owned()],
            ..Default::default()
        },
        shell,
    )
    .unwrap();

    // Use the same encoded request through the desktop executable's real entry.
    let mut desktop = Command::new(env!("CARGO_BIN_EXE_yoke-desktop"));
    desktop.args(wrapper.get_args());
    for (key, value) in wrapper.get_envs() {
        match value {
            Some(value) => {
                desktop.env(key, value);
            }
            None => {
                desktop.env_remove(key);
            }
        }
    }
    if let Some(directory) = wrapper.get_current_dir() {
        desktop.current_dir(directory);
    }
    let mut child = desktop
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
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
