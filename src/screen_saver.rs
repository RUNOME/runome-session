//! The older way to keep the screen on, which games, video players and browsers use.

use std::sync::Arc;

use tracing::warn;
use zbus::{Connection, ObjectServer, fdo, message::Header};

use crate::{
    inhibitors::{Inhibitor, prevents},
    manager::{GnomeInterface, OBJECT_PATH, Session, sender},
};

const BUS_NAME: &str = "org.freedesktop.ScreenSaver";
/// Programs look in one of these places.
const PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];

pub struct ScreenSaver(Arc<Session>);

#[zbus::interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    /// Keeps the screen on until the returned number comes back or the program ends.
    async fn inhibit(
        &self,
        application_name: String,
        reason_for_inhibit: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<u32> {
        let cookie = self.0.add_inhibitor(Inhibitor {
            owner: sender(&header),
            app_id: application_name,
            reason: reason_for_inhibit,
            flags: prevents::IDLE,
        });
        announce(server).await?;
        Ok(cookie)
    }

    async fn un_inhibit(
        &self,
        cookie: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<()> {
        self.0.remove_inhibitor(cookie, &sender(&header))?;
        announce(server).await?;
        Ok(())
    }
}

/// Tells the shell that programs want something else now.
pub async fn announce(server: &ObjectServer) -> zbus::Result<()> {
    let served = server.interface::<_, GnomeInterface>(OBJECT_PATH).await?;
    let interface = served.get().await;
    interface.inhibited_actions_changed(served.signal_emitter()).await
}

/// Answers programs, unless something else on the computer already does.
pub async fn serve(bus: &Connection, session: &Arc<Session>) {
    let served = async {
        for path in PATHS {
            bus.object_server().at(path, ScreenSaver(session.clone())).await?;
        }
        bus.request_name(BUS_NAME).await
    };
    if let Err(error) = served.await {
        warn!(%error, "Some programs cannot keep the screen on");
    }
}
