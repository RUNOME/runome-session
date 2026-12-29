//! The process that shows the desktop.

use std::{
    io,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use futures::channel::mpsc::UnboundedSender;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use tracing::{error, warn};

use crate::{environment::Variables, manager::Event};

/// How long the shell may take to give the screen back.
const STOP_TIME: Duration = Duration::from_secs(5);
/// Tells the shell to report here and to ask here before the user leaves.
const SESSION_OPTION: &str = "--session";
const STOP_CHECK_INTERVAL: Duration = Duration::from_millis(50);

pub struct Shell {
    pid: Pid,
}

impl Shell {
    /// Starts the shell and reports when it ends.
    pub fn start(program: &str, variables: &Variables, events: UnboundedSender<Event>) -> io::Result<Self> {
        let child = Command::new(program).arg(SESSION_OPTION).envs(variables).spawn()?;
        let pid = Pid::from_child(&child);
        thread::Builder::new()
            .name("shell watch".to_owned())
            .spawn(move || watch(child, &events))?;
        Ok(Self { pid })
    }

    /// Asks the shell to stop and makes sure that it does.
    pub fn stop(&self) {
        if kill_process(self.pid, Signal::TERM).is_err() {
            // The shell has already ended.
            return;
        }
        let deadline = Instant::now() + STOP_TIME;
        while test_kill_process(self.pid).is_ok() {
            if Instant::now() >= deadline {
                warn!("The shell did not stop, so it is killed");
                if let Err(error) = kill_process(self.pid, Signal::KILL) {
                    error!(%error, "Could not kill the shell");
                }
                return;
            }
            thread::sleep(STOP_CHECK_INTERVAL);
        }
    }
}

fn watch(mut child: Child, events: &UnboundedSender<Event>) {
    let is_success = match child.wait() {
        Ok(status) => status.success(),
        Err(error) => {
            error!(%error, "Could not wait for the shell");
            false
        }
    };
    if events.unbounded_send(Event::ShellEnded { is_success }).is_err() {
        // The session is already over and nobody listens.
        tracing::debug!(is_success, "The shell ended after the session");
    }
}

#[cfg(test)]
mod tests {
    use futures::{StreamExt, channel::mpsc, executor::block_on};

    use super::*;

    #[test]
    fn a_failing_shell_is_reported() {
        let (events, mut received) = mpsc::unbounded();
        Shell::start("false", &Variables::new(), events).expect("the program exists");
        let event = block_on(received.next()).expect("the end is reported");
        assert!(matches!(event, Event::ShellEnded { is_success: false }));
    }

    #[test]
    fn a_missing_shell_is_an_error() {
        let (events, _received) = mpsc::unbounded();
        assert!(Shell::start("/nonexistent/shell", &Variables::new(), events).is_err());
    }
}
