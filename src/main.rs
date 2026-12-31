//! Starts the RUNOME shell and everything around it, and ends the session when the user leaves.

mod environment;
mod inhibitors;
mod manager;
mod programs;
mod screen_saver;
mod services;
mod shell;

use std::{
    env, io,
    os::unix::process::CommandExt,
    path::Path,
    pin::pin,
    process::{Command, ExitCode},
    sync::Arc,
    thread,
};

use futures::{
    StreamExt,
    channel::mpsc::{self, UnboundedReceiver, UnboundedSender},
    future::select,
};
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    iterator::Signals,
};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use zbus::{Connection, connection, fdo::DBusProxy};

use crate::{
    manager::{BUS_NAME, Ending, Event, GnomeInterface, OBJECT_PATH, Session, ShellInterface},
    programs::Programs,
    shell::Shell,
};

const HELP: &str = "runome-session, starts a RUNOME login session

Usage: runome-session [options]

  --shell PROGRAM  Use this program as the shell instead of runome-shell
  --help           Show this text

Login screens run this program. It needs a login on a terminal of this computer.";

type AnyError = Box<dyn std::error::Error>;

#[derive(Debug, PartialEq)]
struct Options {
    shell: String,
    is_help: bool,
}

fn parse_options(arguments: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        shell: "runome-shell".to_owned(),
        is_help: false,
    };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--help" | "-h" => options.is_help = true,
            "--shell" => options.shell = arguments.next().ok_or("--shell needs a program")?,
            unknown => return Err(format!("Unknown option {unknown}, see --help")),
        }
    }
    Ok(options)
}

/// Forgets the requests of programs that ended without taking them back.
async fn watch_programs(bus: &Connection, session: &Session) -> zbus::Result<()> {
    let mut changes = DBusProxy::new(bus).await?.receive_name_owner_changed().await?;
    while let Some(change) = changes.next().await {
        let change = change.args()?;
        if change.new_owner().is_none() {
            let has_changed = session.program_left(change.name());
            if has_changed {
                screen_saver::announce(bus.object_server()).await?;
            }
        }
    }
    Ok(())
}

/// Ends the session in the usual way when the system asks for it, such as when the login manager stops.
fn watch_stop_signals(events: UnboundedSender<Event>) -> io::Result<()> {
    let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP])?;
    thread::Builder::new().name("signals".to_owned()).spawn(move || {
        for signal in &mut signals {
            info!(signal, "The system stops the session");
            if events.unbounded_send(Event::End(Ending::LogOut)).is_err() {
                break;
            }
        }
    })?;
    Ok(())
}

/// Runs the session until it ends and returns how.
async fn run(options: &Options) -> Result<Ending, AnyError> {
    let (events, received) = mpsc::unbounded();
    watch_stop_signals(events.clone())?;
    let session = Arc::new(Session::new(events.clone()));
    let bus = connection::Builder::session()
        .serve_at(OBJECT_PATH, GnomeInterface(session.clone()))
        .serve_at(OBJECT_PATH, ShellInterface(session.clone()))
        .name(BUS_NAME)
        .build()
        .await
        .map_err(|error| format!("another session may be running: {error}"))?;

    screen_saver::serve(&bus, &session).await;
    let variables = environment::session_variables();
    services::share_variables(&bus, &variables).await;
    let shell = Shell::start(&options.shell, &variables, events)
        .map_err(|error| format!("could not start {}: {error}", options.shell))?;
    let watch = async {
        if let Err(error) = watch_programs(&bus, &session).await {
            warn!(%error, "Requests of programs that crash will stay");
        }
        std::future::pending::<Result<Ending, AnyError>>().await
    };
    let mut programs = Programs::default();
    let result = select(pin!(follow(&bus, &session, received, &mut programs)), pin!(watch))
        .await
        .factor_first()
        .0;
    services::stop(&bus).await;
    programs.stop();
    shell.stop();
    result
}

async fn follow(
    bus: &Connection,
    session: &Session,
    mut received: UnboundedReceiver<Event>,
    programs: &mut Programs,
) -> Result<Ending, AnyError> {
    let served = bus.object_server().interface::<_, GnomeInterface>(OBJECT_PATH).await?;
    let emitter = served.signal_emitter();
    while let Some(event) = received.next().await {
        match event {
            Event::ShellReady => {
                let variables = session.start_running();
                services::share_variables(bus, &variables).await;
                let mut all = environment::session_variables();
                all.extend(variables);
                *programs = services::start(bus, &all).await;
                GnomeInterface::session_running(emitter).await?;
                info!("The session is running");
            }
            Event::ShellEnded { is_success: true } => return Ok(Ending::LogOut),
            Event::ShellEnded { is_success: false } => return Err("the shell stopped unexpectedly".into()),
            Event::End(ending) => {
                info!(?ending, "The session ends");
                GnomeInterface::session_over(emitter).await?;
                return Ok(ending);
            }
        }
    }
    Err("nobody follows the shell any more".into())
}

/// Runs the session and then does what the user chose for the computer.
async fn run_and_finish(options: &Options) -> Result<(), AnyError> {
    match run(options).await? {
        Ending::LogOut => {}
        Ending::Restart => services::restart().await?,
        Ending::PowerOff => services::power_off().await?,
    }
    Ok(())
}

/// Returns whether the login brought a bus for the programs of the user.
fn has_bus() -> bool {
    let is_there = |folder| Path::new(&folder).join("bus").exists();
    env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() || env::var_os("XDG_RUNTIME_DIR").is_some_and(is_there)
}

/// Turns into the same session with a bus of its own, so this returns only after an error.
fn start_with_bus() -> io::Error {
    let program = match env::current_exe() {
        Ok(program) => program,
        Err(error) => return error,
    };
    let mut command = Command::new("dbus-run-session");
    command.arg("--").arg(program).args(env::args_os().skip(1)).exec()
}

fn main() -> ExitCode {
    let options = match parse_options(env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    if options.is_help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let filter = EnvFilter::try_from_env("RUNOME_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    if !has_bus() {
        let error = start_with_bus();
        error!(%error, "The session needs D-Bus, which could not start");
        return ExitCode::FAILURE;
    }
    if let Err(error) = zbus::block_on(run_and_finish(&options)) {
        error!(%error, "The session failed");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Options, String> {
        parse_options(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn another_shell_can_be_chosen() {
        let options = parse("--shell /opt/shell").expect("the options are valid");
        assert_eq!(options.shell, "/opt/shell");
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(parse("--shell").is_err());
        assert!(parse("--nonsense").is_err());
    }
}
