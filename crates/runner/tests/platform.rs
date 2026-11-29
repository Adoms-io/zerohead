//! The process-start API as a caller outside this crate uses it.
//!
//! A server stores [`ProcessStartedAt::to_persist`] and later passes [`ProcessStartedAt::from_persist`]
//! to [`kill_process_tree`]. These tests cannot see the private field.

use std::process::{Command, Stdio};

use zerohead_runner::platform::{ProcessStartedAt, kill_process_tree, process_start_time};

struct Running {
    child: Option<std::process::Child>,
    started: Option<ProcessStartedAt>,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let (Some(child), Some(started)) = (self.child.as_ref(), self.started) {
            let _ = kill_process_tree(child.id(), started);
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
        }
    }
}

fn sleeper() -> std::process::Child {
    if cfg!(windows) {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    } else {
        Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }
}

#[test]
fn a_persisted_start_time_round_trips_and_refuses_zero() {
    assert_eq!(ProcessStartedAt::from_persist("0"), None);
    assert_eq!(ProcessStartedAt::from_persist("unknown"), None);
    assert_eq!(ProcessStartedAt::from_persist(""), None);
    assert_eq!(ProcessStartedAt::from_persist("not-a-time"), None);

    let child = sleeper();
    let pid = child.id();
    let started = process_start_time(pid).unwrap();
    let mut running = Running {
        child: Some(child),
        started: Some(started),
    };
    let stored = started.to_persist();
    let restored = ProcessStartedAt::from_persist(&stored).expect("the decimal text is usable");
    assert_eq!(restored.to_persist(), stored);

    let parsed: u128 = stored.parse().unwrap();
    let other = ProcessStartedAt::from_persist(&parsed.wrapping_add(1).to_string()).unwrap();
    assert!(!kill_process_tree(pid, other).unwrap());
    assert_eq!(process_start_time(pid).unwrap().to_persist(), stored);

    assert!(kill_process_tree(pid, restored).unwrap());
    let _ = running.child.take().unwrap().wait();
    assert!(!kill_process_tree(pid, restored).unwrap());
}
