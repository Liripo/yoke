//! Exercise sandbox dispatch through the entry used by NSH's generated hosts.

fn main() {
    #[cfg(windows)]
    {
        // Generated GPUI hosts register Yoke before starting their interface.
        yoke::__nsh_native_module();
        assert_ne!(
            std::env::args_os().nth(1).as_deref(),
            Some(yoke::windows_sandbox::FLAG.as_ref()),
            "a sandbox helper request reached the UI startup"
        );

        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() == Some("--native-host-delayed-write".as_ref()) {
            let ready = args.next().expect("missing ready path");
            let delayed = args.next().expect("missing delayed-write path");
            std::fs::write(ready, "grandchild running").unwrap();
            std::thread::sleep(std::time::Duration::from_secs(3));
            std::fs::write(delayed, "grandchild survived").unwrap();
            return;
        }
        run();
    }
}

#[cfg(windows)]
fn output_text(bytes: &[u8]) -> String {
    // cmd /u emits UTF-16 to redirected handles, independently of the user's
    // console code page. TYPE can copy an ASCII fixture without transcoding it.
    let unicode =
        bytes.starts_with(&[0xff, 0xfe]) || bytes.iter().skip(1).step_by(2).any(|byte| *byte == 0);
    if unicode {
        let bytes = bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes);
        let units = bytes
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect::<Vec<_>>();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(windows)]
fn wait_for(mut child: std::process::Child) -> std::process::Output {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("native host sandbox helper did not exit: {output:?}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[cfg(windows)]
fn succeeded(output: &std::process::Output) {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{}", output_text(&output.stderr));
}

#[cfg(windows)]
fn denied(output: &std::process::Output) {
    // A helper startup failure is not evidence of filesystem enforcement.
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!output.stderr.is_empty(), "{output:?}");
}

#[cfg(windows)]
fn run() {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    use yoke::windows_sandbox::{Policy, command};

    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("工作区 space'quote");
    let scratch = workspace.join("temporary");
    let nested = workspace.join("nested");
    let quoted_directory = nested.join("目录 with space'quote");
    let quoted_file = quoted_directory.join("文件 name'quote.txt");
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::create_dir_all(&quoted_directory).unwrap();
    std::fs::write(nested.join("example.txt"), "nested readable\n").unwrap();
    std::fs::write(&quoted_file, "quoted readable\n").unwrap();

    let outside = root.path().join("outside.txt");
    std::fs::write(&outside, "outside unchanged").unwrap();
    let protected = [".git", ".agents", ".codex", ".aws", ".yoke"].map(|name| workspace.join(name));
    for path in &protected {
        std::fs::create_dir(path).unwrap();
        std::fs::write(path.join("config"), "metadata unchanged").unwrap();
    }

    let workspace_policy = || Policy {
        write: vec![workspace.clone()],
        deny: protected.to_vec(),
        ..Default::default()
    };
    let readonly_policy = || Policy {
        read: vec![workspace.clone()],
        write: vec![scratch.clone()],
        deny: protected.to_vec(),
    };
    let build = |policy: Policy, line: &str| {
        let system_root = std::env::var_os("SystemRoot").unwrap();
        let system_bin = std::path::Path::new(&system_root).join("System32");
        let mut shell = Command::new(system_bin.join("cmd.exe"));
        shell
            .env_clear()
            .env("SystemRoot", &system_root)
            .env("SystemDrive", std::env::var_os("SystemDrive").unwrap())
            .env("PATH", &system_bin)
            .env("LOCALAPPDATA", &scratch)
            .env("HOME", &scratch)
            .env("USERPROFILE", &scratch)
            .env("TMPDIR", &scratch)
            .env("TMP", &scratch)
            .env("TEMP", &scratch)
            .current_dir(&workspace)
            .args(["/d", "/u", "/s", "/c"])
            .raw_arg(format!(r#""{line}""#));
        let mut wrapper = command(policy, shell).unwrap();
        wrapper
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        wrapper
    };
    let launch = |policy: Policy, line: &str| wait_for(build(policy, line).spawn().unwrap());

    let output = launch(
        workspace_policy(),
        "echo native-host-stdout&echo native-host-stderr 1>&2&exit /b 7",
    );
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(output_text(&output.stdout).trim(), "native-host-stdout");
    assert_eq!(output_text(&output.stderr).trim(), "native-host-stderr");

    let output = launch(
        workspace_policy(),
        "echo 中文输出&echo 中文错误 1>&2&exit /b 7",
    );
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(output_text(&output.stdout).trim(), "中文输出");
    assert_eq!(output_text(&output.stderr).trim(), "中文错误");

    // Echo alone never proved that the old sandbox could enumerate its cwd.
    let output = launch(workspace_policy(), "cd");
    succeeded(&output);
    assert_eq!(
        output_text(&output.stdout).trim().to_lowercase(),
        workspace.to_string_lossy().to_lowercase()
    );
    let output = launch(workspace_policy(), "dir");
    succeeded(&output);
    let listing = output_text(&output.stdout);
    assert!(listing.contains("nested"), "{listing}");
    assert!(listing.contains("temporary"), "{listing}");

    let output = launch(workspace_policy(), "dir /b");
    succeeded(&output);
    let listing = output_text(&output.stdout);
    assert!(listing.lines().any(|name| name == "nested"), "{listing}");
    assert!(listing.lines().any(|name| name == "temporary"), "{listing}");

    let output = launch(workspace_policy(), "dir /a nested");
    succeeded(&output);
    let listing = output_text(&output.stdout);
    assert!(listing.contains("example.txt"), "{listing}");
    assert!(listing.contains("目录 with space'quote"), "{listing}");

    let output = launch(workspace_policy(), "dir /a /b /s nested");
    succeeded(&output);
    assert!(
        output_text(&output.stdout).contains("文件 name'quote.txt"),
        "{output:?}"
    );
    let output = launch(workspace_policy(), r#"type "nested\example.txt""#);
    succeeded(&output);
    assert_eq!(output_text(&output.stdout).trim(), "nested readable");

    let output = launch(
        workspace_policy(),
        r#"type "nested\目录 with space'quote\文件 name'quote.txt""#,
    );
    succeeded(&output);
    assert_eq!(output_text(&output.stdout).trim(), "quoted readable");

    let output = launch(workspace_policy(), "echo allowed>inside.txt");
    succeeded(&output);
    assert_eq!(
        output_text(&std::fs::read(workspace.join("inside.txt")).unwrap()).trim(),
        "allowed"
    );

    let output = launch(workspace_policy(), r#"type "..\outside.txt""#);
    denied(&output);
    assert!(output.stdout.is_empty(), "{output:?}");
    let output = launch(
        workspace_policy(),
        &format!(r#"type "{}""#, outside.display()),
    );
    denied(&output);
    assert!(output.stdout.is_empty(), "{output:?}");

    let output = launch(workspace_policy(), r#"echo changed>..\outside.txt"#);
    denied(&output);
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "outside unchanged"
    );
    let output = launch(workspace_policy(), r#"echo created>..\outside-created.txt"#);
    denied(&output);
    assert!(!root.path().join("outside-created.txt").exists());

    for name in [".git", ".agents", ".codex", ".aws", ".yoke"] {
        let output = launch(workspace_policy(), &format!(r#"type "{name}\config""#));
        denied(&output);
        assert!(output.stdout.is_empty(), "{output:?}");
        let output = launch(
            workspace_policy(),
            &format!(r#"echo changed>"{name}\config""#),
        );
        denied(&output);
        assert_eq!(
            std::fs::read_to_string(workspace.join(name).join("config")).unwrap(),
            "metadata unchanged"
        );
    }

    let output = launch(readonly_policy(), "dir /b nested");
    succeeded(&output);
    assert!(output_text(&output.stdout).contains("example.txt"));
    let output = launch(readonly_policy(), r#"type "nested\example.txt""#);
    succeeded(&output);
    assert_eq!(output_text(&output.stdout).trim(), "nested readable");

    let output = launch(readonly_policy(), "echo denied>readonly-denied.txt");
    denied(&output);
    assert!(!workspace.join("readonly-denied.txt").exists());
    let output = launch(readonly_policy(), "echo changed>inside.txt");
    denied(&output);
    assert_eq!(
        output_text(&std::fs::read(workspace.join("inside.txt")).unwrap()).trim(),
        "allowed"
    );
    let output = launch(readonly_policy(), r#"echo scratch>temporary\allowed.txt"#);
    succeeded(&output);
    assert_eq!(
        output_text(&std::fs::read(scratch.join("allowed.txt")).unwrap()).trim(),
        "scratch"
    );
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "outside unchanged"
    );

    // Enumerating ancestors must not grant writes to the volume root itself.
    // Only remove these uniquely named test-owned entries if enforcement fails.
    let volume = workspace.ancestors().last().unwrap();
    let fixture_id = format!(
        "{}-{}",
        std::process::id(),
        root.path().file_name().unwrap().to_string_lossy()
    );
    for (suffix, directory) in [("txt", false), ("dir", true)] {
        let target = volume.join(format!("yoke-native-host-{fixture_id}.{suffix}"));
        assert_eq!(target.parent(), Some(volume));
        assert!(!target.try_exists().unwrap(), "{target:?} already exists");
        let line = if directory {
            format!(r#"mkdir "{}""#, target.display())
        } else {
            format!(r#"echo escaped>"{}""#, target.display())
        };
        let output = launch(workspace_policy(), &line);
        let created = target.try_exists().unwrap();
        if created {
            if directory {
                std::fs::remove_dir(&target).unwrap();
            } else {
                std::fs::remove_file(&target).unwrap();
            }
        }
        assert!(!created, "sandbox created a volume-root entry: {target:?}");
        denied(&output);
    }

    // A queued TCP connection counts even when curl times out before a reply.
    // No server thread is needed: inspect the listener's backlog after the run.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let curl = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("curl.exe");
    assert!(curl.is_file(), "missing Windows curl: {curl:?}");
    let output = launch(
        workspace_policy(),
        &format!(
            r#""{}" --disable --noproxy "*" --connect-timeout 1 --max-time 2 --silent --show-error "http://{address}/""#,
            curl.display()
        ),
    );
    let mut accepted = 0;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                accepted += 1;
                drop(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) => panic!("loopback listener failed: {error}"),
        }
    }
    assert!(
        matches!(output.status.code(), Some(7 | 28)),
        "curl must report a connection failure, not a helper startup failure: {output:?}"
    );
    assert_eq!(
        accepted, 0,
        "sandbox connected to the host loopback listener"
    );

    // The wrapper owns the PSEC policy and kill-on-close job. Its cmd child
    // starts this fixture as a grandchild; killing only the wrapper must stop it.
    let ready = scratch.join("grandchild-ready.txt");
    let delayed = scratch.join("grandchild-survived.txt");
    let executable = std::env::current_exe().unwrap();
    let mut cancellation_policy = workspace_policy();
    cancellation_policy.read.push(executable.clone());
    let line = format!(
        r#""{}" --native-host-delayed-write "{}" "{}""#,
        executable.display(),
        ready.display(),
        delayed.display()
    );
    let mut child = build(cancellation_policy, &line).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        if let Some(status) = child.try_wait().unwrap() {
            let output = child.wait_with_output().unwrap();
            panic!("grandchild did not start ({status}): {output:?}");
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("grandchild startup timed out: {output:?}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        std::fs::read_to_string(&ready).unwrap(),
        "grandchild running"
    );
    child.kill().unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    thread::sleep(Duration::from_secs(4));
    assert!(!delayed.exists(), "grandchild escaped the wrapper's job");

    println!(
        "PASS native host PSEC dispatch, directory enumeration, Unicode paths, output, filesystem boundaries, read-only enforcement, root and network isolation, and descendant cleanup"
    );
}
