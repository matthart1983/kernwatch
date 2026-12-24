#![cfg(target_os = "linux")]
//! kernwatch must exit when its terminal closes instead of spinning on a dead input.
use std::{
    fs::File,
    io::Read,
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn exits_after_close(controlling_terminal: bool) {
    let (mut master, mut slave) = (0, 0);
    let size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: every pointer is valid for the call, and the new descriptors are owned below.
    let (mut master, slave) = unsafe {
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &size
            ),
            0
        );
        // The child must not inherit the master, or closing ours would not close the terminal.
        assert_eq!(libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC), 0);
        assert_eq!(libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC), 0);
        (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
    };
    let state = std::env::temp_dir().join(format!(
        "kernwatch-close-{}-{controlling_terminal}",
        std::process::id()
    ));
    std::fs::create_dir_all(&state).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kernwatch"));
    command
        .arg("--demo")
        .current_dir(&state)
        .env("XDG_STATE_HOME", &state)
        .env("XDG_CONFIG_HOME", &state)
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    if controlling_terminal {
        // SAFETY: setsid and ioctl are async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = command.spawn().unwrap();
    drop(command); // It holds copies of the slave.

    // Wait for the first frame, then let the main loop reach its input wait.
    let mut seen = Vec::new();
    let mut buffer = [0; 65536];
    while !seen.windows(8).any(|w| w == b"\x1b[?2026l") {
        let count = master.read(&mut buffer).unwrap();
        seen.extend_from_slice(&buffer[..count]);
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none(), "exited too early");
    drop(master);

    let closed = Instant::now();
    let exited = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if closed.elapsed() > Duration::from_secs(10) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !exited {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let _ = std::fs::remove_dir_all(&state);
    assert!(exited, "still running 10 s after its terminal closed");
}

#[test]
fn exits_when_its_controlling_terminal_closes() {
    exits_after_close(true);
}

#[test]
fn exits_when_its_terminal_closes_without_a_hangup_signal() {
    exits_after_close(false);
}
