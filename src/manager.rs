//! What programs can ask the session for over D-Bus.

use std::sync::{Mutex, MutexGuard, PoisonError};

use futures::channel::mpsc::UnboundedSender;
use tracing::{info, warn};
use zbus::{fdo, message::Header, object_server::SignalEmitter};

use crate::{
    environment::{Variables, is_valid_name},
    inhibitors::{Inhibitor, Inhibitors, prevents},
};

/// The name and place that programs made for GNOME look for.
pub const BUS_NAME: &str = "org.gnome.SessionManager";
pub const OBJECT_PATH: &str = "/org/gnome/SessionManager";

/// How a session ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    LogOut,
    Restart,
    PowerOff,
}

/// Something that moves the session on.
#[derive(Debug)]
pub enum Event {
    /// The desktop is on the screen and programs can start.
    ShellReady,
    ShellEnded {
        is_success: bool,
    },
    End(Ending),
}

#[derive(Default)]
struct State {
    inhibitors: Inhibitors,
    variables: Variables,
    is_running: bool,
}

/// The parts shared by both interfaces.
pub struct Session {
    state: Mutex<State>,
    events: UnboundedSender<Event>,
}

impl Session {
    pub fn new(events: UnboundedSender<Event>) -> Self {
        Self {
            state: Mutex::default(),
            events,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Marks the session as running and returns the variables the desktop set.
    pub fn start_running(&self) -> Variables {
        let mut state = self.state();
        state.is_running = true;
        std::mem::take(&mut state.variables)
    }

    /// Forgets the requests of a program and returns whether that changed anything.
    pub fn program_left(&self, owner: &str) -> bool {
        let mut state = self.state();
        let before = state.inhibitors.flags();
        state.inhibitors.remove_owner(owner);
        state.inhibitors.flags() != before
    }

    pub fn add_inhibitor(&self, inhibitor: Inhibitor) -> u32 {
        self.state().inhibitors.add(inhibitor)
    }

    /// Takes back a request, which only its own program can do.
    pub fn remove_inhibitor(&self, cookie: u32, owner: &str) -> fdo::Result<()> {
        if self.state().inhibitors.remove(cookie, owner) {
            Ok(())
        } else {
            Err(fdo::Error::InvalidArgs(format!("There is no request {cookie}")))
        }
    }

    fn send(&self, event: Event) -> fdo::Result<()> {
        self.events
            .unbounded_send(event)
            .map_err(|_| fdo::Error::Failed("The session is already ending".to_owned()))
    }

    /// Ends the session unless a program is busy.
    fn end(&self, ending: Ending, is_forced: bool) -> fdo::Result<()> {
        if !is_forced && let Some(busy) = self.state().inhibitors.first_against(prevents::LOG_OUT) {
            info!(app = busy.app_id, reason = busy.reason, "A program is busy");
            let message = format!("{} is busy: {}", busy.app_id, busy.reason);
            return Err(fdo::Error::AccessDenied(message));
        }
        self.send(Event::End(ending))
    }
}

type Shared = std::sync::Arc<Session>;

/// Returns the connection a message came from.
pub fn sender(header: &Header<'_>) -> String {
    header.sender().map(ToString::to_string).unwrap_or_default()
}

/// The interface GNOME programs know.
pub struct GnomeInterface(pub Shared);

#[zbus::interface(name = "org.gnome.SessionManager")]
impl GnomeInterface {
    fn setenv(&self, variable: String, value: String) -> fdo::Result<()> {
        if !is_valid_name(&variable) || value.contains('\0') {
            return Err(fdo::Error::InvalidArgs(format!("{variable:?} cannot be a variable")));
        }
        let mut state = self.0.state();
        if state.is_running {
            return Err(fdo::Error::Failed(
                "Variables can only be set while the session starts".to_owned(),
            ));
        }
        state.variables.insert(variable, value);
        Ok(())
    }

    async fn inhibit(
        &self,
        app_id: String,
        _window: u32,
        reason: String,
        flags: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<u32> {
        let cookie = self.0.add_inhibitor(Inhibitor {
            owner: sender(&header),
            app_id,
            reason,
            flags,
        });
        self.inhibited_actions_changed(&emitter).await?;
        Ok(cookie)
    }

    async fn uninhibit(
        &self,
        cookie: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.0.remove_inhibitor(cookie, &sender(&header))?;
        self.inhibited_actions_changed(&emitter).await?;
        Ok(())
    }

    fn is_inhibited(&self, flags: u32) -> bool {
        self.0.state().inhibitors.flags() & flags != 0
    }

    fn is_session_running(&self) -> bool {
        self.0.state().is_running
    }

    fn can_shutdown(&self) -> bool {
        true
    }

    /// Ends the session, where mode two does so even when a program is busy.
    fn logout(&self, mode: u32) -> fdo::Result<()> {
        const FORCE: u32 = 2;
        self.0.end(Ending::LogOut, mode == FORCE)
    }

    fn shutdown(&self) -> fdo::Result<()> {
        self.0.end(Ending::PowerOff, false)
    }

    fn reboot(&self) -> fdo::Result<()> {
        self.0.end(Ending::Restart, false)
    }

    #[zbus(property)]
    fn session_name(&self) -> &str {
        "runome"
    }

    #[zbus(property)]
    fn session_is_active(&self) -> bool {
        self.0.state().is_running
    }

    #[zbus(property)]
    fn inhibited_actions(&self) -> u32 {
        self.0.state().inhibitors.flags()
    }

    #[zbus(signal)]
    pub async fn session_running(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn session_over(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// The interface between the session and the RUNOME shell.
pub struct ShellInterface(pub Shared);

#[zbus::interface(name = "org.runome.SessionManager")]
impl ShellInterface {
    /// Says that programs can start.
    fn shell_ready(&self) -> fdo::Result<()> {
        if self.0.state().is_running {
            warn!("The shell reported twice that it is ready");
            return Ok(());
        }
        self.0.send(Event::ShellReady)
    }

    fn log_out(&self, is_forced: bool) -> fdo::Result<()> {
        self.0.end(Ending::LogOut, is_forced)
    }

    fn restart(&self, is_forced: bool) -> fdo::Result<()> {
        self.0.end(Ending::Restart, is_forced)
    }

    fn power_off(&self, is_forced: bool) -> fdo::Result<()> {
        self.0.end(Ending::PowerOff, is_forced)
    }
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc;

    use super::*;

    #[test]
    fn a_busy_program_stops_the_ending_unless_it_is_forced() {
        let (events, mut received) = mpsc::unbounded();
        let session = Session::new(events);
        session.state().inhibitors.add(Inhibitor {
            owner: ":1.5".to_owned(),
            app_id: "Editor".to_owned(),
            reason: "Unsaved text".to_owned(),
            flags: prevents::LOG_OUT,
        });
        let refused = session.end(Ending::PowerOff, false);
        assert!(matches!(refused, Err(fdo::Error::AccessDenied(message)) if message.contains("Unsaved text")));
        assert!(received.try_recv().is_err());
        assert!(session.end(Ending::PowerOff, true).is_ok());
        assert!(matches!(received.try_recv(), Ok(Event::End(Ending::PowerOff))));
    }
}
