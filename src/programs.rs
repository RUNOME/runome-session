//! Autostart programs and sound on computers without systemd, which end with the session.

use std::{
    env, io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use rtk::autostart;
use rustix::process::{Pid, Signal, kill_process_group};
use tracing::{info, warn};

use crate::environment::Variables;

const SOUND_SERVER: &str = "pipewire";
/// Programs that end at once when the sound server is not ready yet.
const SOUND_HELPERS: [&str; 2] = ["wireplumber", "pipewire-pulse"];
const SOUND_SOCKET: &str = "pipewire-0";
const SOUND_START_LIMIT: Duration = Duration::from_secs(5);
const SOCKET_CHECK_PAUSE: Duration = Duration::from_millis(50);

/// The running programs, which keep their numbers until this one asks how they ended.
#[derive(Default)]
pub struct Programs(Vec<Child>);

fn spawn(program: &str, arguments: &[String], variables: &Variables) -> io::Result<Child> {
    Command::new(program)
        .args(arguments)
        .envs(variables)
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()
}

/// Returns whether something else takes care of the sound server.
fn has_sound(commands: &[Vec<String>], socket: &Path) -> bool {
    let is_sound = |command: &Vec<String>| command.first().is_some_and(|program| program.contains(SOUND_SERVER));
    socket.exists() || commands.iter().any(is_sound)
}

/// Waits until a socket exists, and returns whether it does.
async fn wait_for(socket: PathBuf) -> bool {
    let (sender, receiver) = oneshot::channel();
    thread::spawn(move || {
        let end = Instant::now() + SOUND_START_LIMIT;
        while !socket.exists() && Instant::now() < end {
            thread::sleep(SOCKET_CHECK_PAUSE);
        }
        // Nobody listens any more when the session has ended in the meantime.
        let _ = sender.send(socket.exists());
    });
    receiver.await.unwrap_or(false)
}

impl Programs {
    /// Starts the autostart programs, and sound where nothing else does.
    pub async fn start(variables: &Variables) -> Self {
        let commands = autostart::commands();
        let socket = env::var_os("XDG_RUNTIME_DIR").map(|folder| Path::new(&folder).join(SOUND_SOCKET));
        let socket = socket.filter(|socket| !has_sound(&commands, socket));
        let mut programs = Self::run(commands, variables);
        info!(count = programs.0.len(), "Started the autostart programs");
        if let Some(socket) = socket {
            programs.start_sound(socket, variables).await;
        }
        programs
    }

    fn run(commands: Vec<Vec<String>>, variables: &Variables) -> Self {
        let mut started = Vec::new();
        for command in commands {
            let Some((program, arguments)) = command.split_first() else {
                continue;
            };
            match spawn(program, arguments, variables) {
                Ok(child) => started.push(child),
                Err(error) => warn!(%error, program, "An autostart program does not run"),
            }
        }
        Self(started)
    }

    async fn start_sound(&mut self, socket: PathBuf, variables: &Variables) {
        match spawn(SOUND_SERVER, &[], variables) {
            Ok(server) => self.0.push(server),
            Err(error) => {
                warn!(%error, "There is no sound, because PipeWire does not run");
                return;
            }
        }
        if !wait_for(socket).await {
            warn!("There is no sound, because PipeWire did not get ready");
            return;
        }
        for helper in SOUND_HELPERS {
            match spawn(helper, &[], variables) {
                Ok(child) => self.0.push(child),
                Err(error) => warn!(%error, helper, "Some sound may be missing"),
            }
        }
        info!("Started the sound");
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
        let programs = Programs::run(commands, &Variables::new());
        let [child] = programs.0.as_slice() else {
            panic!("only one of the programs exists");
        };
        let pid = Pid::from_child(child);
        programs.stop();
        let status = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::empty());
        let (_, status) = status.expect("the program was started here").expect("it has ended");
        assert_eq!(status.terminating_signal(), Some(Signal::TERM.as_raw()));
    }

    #[test]
    fn sound_starts_only_where_nothing_else_starts_it() {
        let nowhere = Path::new("/no/such/socket");
        let command = |program: &str| vec![vec![program.to_owned()]];
        assert!(!has_sound(&command("/usr/bin/mpris-proxy"), nowhere));
        assert!(has_sound(&command("/usr/bin/pipewire"), nowhere));
        assert!(has_sound(&command("gentoo-pipewire-launcher"), nowhere));
        assert!(has_sound(&[], Path::new("/")));
    }
}
