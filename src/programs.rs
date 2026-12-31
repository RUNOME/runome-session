//! Autostart programs on computers without systemd, which end with the session.

use std::{
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
};

use rustix::process::{Pid, Signal, kill_process_group};
use tracing::{info, warn};

use crate::environment::Variables;

/// The running programs, which keep their numbers until this one asks how they ended.
#[derive(Default)]
pub struct Programs(Vec<Child>);

impl Programs {
    pub fn start(commands: Vec<Vec<String>>, variables: &Variables) -> Self {
        let mut started = Vec::new();
        for command in commands {
            let Some((program, arguments)) = command.split_first() else {
                continue;
            };
            let child = Command::new(program)
                .args(arguments)
                .envs(variables)
                .stdin(Stdio::null())
                .process_group(0)
                .spawn();
            match child {
                Ok(child) => started.push(child),
                Err(error) => warn!(%error, program, "An autostart program does not run"),
            }
        }
        info!(count = started.len(), "Started the autostart programs");
        Self(started)
    }

    /// Ends the programs that still run, with everything they started.
    pub fn stop(self) {
        for mut child in self.0 {
            if !matches!(child.try_wait(), Ok(None)) {
                continue;
            }
            if let Err(error) = kill_process_group(Pid::from_child(&child), Signal::TERM) {
                warn!(%error, "An autostart program still runs");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_run_until_the_session_ends() {
        let words = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let commands = vec![words("sleep 60"), words("/no/such/program"), Vec::new()];
        let programs = Programs::start(commands, &Variables::new());
        let [child] = programs.0.as_slice() else {
            panic!("only one of the programs exists");
        };
        let pid = Pid::from_child(child);
        programs.stop();
        let status = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::empty());
        let (_, status) = status.expect("the program was started here").expect("it has ended");
        assert_eq!(status.terminating_signal(), Some(Signal::TERM.as_raw()));
    }
}
