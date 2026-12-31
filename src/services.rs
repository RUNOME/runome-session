//! The user services and the computer itself, both managed by systemd.

use tracing::{info, warn};
use zbus::{
    Connection, OwnedObjectPath,
    fdo::{self, DBusProxy},
    names::WellKnownName,
};

use crate::{
    environment::{DISPLAY_VARIABLES, Variables},
    programs::Programs,
};

/// Starts autostart programs and everything else that waits for a desktop.
const SESSION_TARGET: &str = "runome-session.target";
const REPLACE_JOBS: &str = "replace";
/// The settings service, which D-Bus starts where systemd does not.
const SETTINGS_NAME: WellKnownName<'static> = WellKnownName::from_static_str_unchecked("org.runome.Settings");

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
trait UserServices {
    fn set_environment(&self, assignments: &[String]) -> zbus::Result<()>;
    fn unset_environment(&self, names: &[&str]) -> zbus::Result<()>;
    fn start_unit(&self, name: &str, mode: &str) -> zbus::Result<OwnedObjectPath>;
    fn stop_unit(&self, name: &str, mode: &str) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Computer {
    fn power_off(&self, may_ask: bool) -> zbus::Result<()>;
    fn reboot(&self, may_ask: bool) -> zbus::Result<()>;
}

async fn share_with_bus(bus: &Connection, variables: &Variables) -> zbus::Result<()> {
    let borrowed = variables
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    DBusProxy::new(bus)
        .await?
        .update_activation_environment(borrowed)
        .await?;
    Ok(())
}

async fn share_with_services(bus: &Connection, variables: &Variables) -> zbus::Result<()> {
    let assignments: Vec<String> = variables
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    UserServicesProxy::new(bus).await?.set_environment(&assignments).await
}

/// Hands variables to programs that D-Bus and systemd start.
pub async fn share_variables(bus: &Connection, variables: &Variables) {
    if let Err(error) = share_with_bus(bus, variables).await {
        warn!(%error, "Programs started by D-Bus may not find the desktop");
    }
    if let Err(error) = share_with_services(bus, variables).await
        && !is_without_systemd(&error)
    {
        warn!(%error, "Services may not find the desktop");
    }
}

/// Returns whether the computer has no systemd that could take care of services.
fn is_without_systemd(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::FDO(error) if matches!(**error, fdo::Error::ServiceUnknown(_)))
}

async fn start_settings(bus: &Connection) -> zbus::Result<()> {
    // D-Bus has no options for a start, so the number is always 0.
    DBusProxy::new(bus)
        .await?
        .start_service_by_name(SETTINGS_NAME, 0)
        .await?;
    Ok(())
}

async fn start_target(bus: &Connection) -> zbus::Result<()> {
    let services = UserServicesProxy::new(bus).await?;
    services.start_unit(SESSION_TARGET, REPLACE_JOBS).await?;
    Ok(())
}

/// Starts what belongs to the session and returns the programs that this one has to end again.
pub async fn start(bus: &Connection, variables: &Variables) -> Programs {
    match start_target(bus).await {
        Ok(()) => info!("Started the services of the session"),
        Err(error) if is_without_systemd(&error) => {
            info!("There is no systemd, so the session starts its programs itself");
            if let Err(error) = start_settings(bus).await {
                warn!(%error, "The settings service does not run");
            }
            return Programs::start(variables).await;
        }
        Err(error) => warn!(%error, "Autostart programs and services will not run"),
    }
    Programs::default()
}

async fn stop_target(bus: &Connection) -> zbus::Result<()> {
    let services = UserServicesProxy::new(bus).await?;
    services.unset_environment(&DISPLAY_VARIABLES).await?;
    services.stop_unit(SESSION_TARGET, REPLACE_JOBS).await?;
    Ok(())
}

/// Stops what the session started and forgets where the desktop was.
pub async fn stop(bus: &Connection) {
    if let Err(error) = stop_target(bus).await
        && !is_without_systemd(&error)
    {
        warn!(%error, "Some services may still run");
    }
}

pub async fn power_off() -> zbus::Result<()> {
    let computer = Connection::system().await?;
    ComputerProxy::new(&computer).await?.power_off(false).await
}

pub async fn restart() -> zbus::Result<()> {
    let computer = Connection::system().await?;
    ComputerProxy::new(&computer).await?.reboot(false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_systemd_is_told_from_other_errors() {
        let error = |error: fdo::Error| zbus::Error::FDO(Box::new(error));
        assert!(is_without_systemd(&error(fdo::Error::ServiceUnknown(String::new()))));
        assert!(!is_without_systemd(&error(fdo::Error::AccessDenied(String::new()))));
    }
}
