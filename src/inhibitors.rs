//! Programs that asked not to be interrupted.

use std::collections::BTreeMap;

/// Bits that say what a program wants to prevent.
pub mod prevents {
    pub const LOG_OUT: u32 = 1;
    /// Counts as nobody using the computer.
    pub const IDLE: u32 = 8;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inhibitor {
    /// The connection of the program, which ends when the program does.
    pub owner: String,
    pub app_id: String,
    pub reason: String,
    pub flags: u32,
}

#[derive(Default)]
pub struct Inhibitors {
    entries: BTreeMap<u32, Inhibitor>,
    last_cookie: u32,
}

impl Inhibitors {
    /// Returns the number the program uses to take its request back.
    pub fn add(&mut self, inhibitor: Inhibitor) -> u32 {
        self.last_cookie = self.last_cookie.wrapping_add(1).max(1);
        self.entries.insert(self.last_cookie, inhibitor);
        self.last_cookie
    }

    /// Takes a request back and returns whether it belonged to the caller.
    pub fn remove(&mut self, cookie: u32, owner: &str) -> bool {
        let is_owned = self.entries.get(&cookie).is_some_and(|entry| entry.owner == owner);
        if is_owned {
            self.entries.remove(&cookie);
        }
        is_owned
    }

    pub fn remove_owner(&mut self, owner: &str) {
        self.entries.retain(|_, entry| entry.owner != owner);
    }

    /// Returns everything that is prevented right now.
    pub fn flags(&self) -> u32 {
        self.entries.values().fold(0, |flags, entry| flags | entry.flags)
    }

    pub fn first_against(&self, flags: u32) -> Option<&Inhibitor> {
        self.entries.values().find(|entry| entry.flags & flags != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUSPEND: u32 = 4;

    fn inhibitor(owner: &str, flags: u32) -> Inhibitor {
        Inhibitor {
            owner: owner.to_owned(),
            app_id: "editor".to_owned(),
            reason: "Unsaved text".to_owned(),
            flags,
        }
    }

    #[test]
    fn a_request_counts_until_it_is_taken_back() {
        let mut inhibitors = Inhibitors::default();
        let cookie = inhibitors.add(inhibitor(":1.5", prevents::LOG_OUT));
        inhibitors.add(inhibitor(":1.6", SUSPEND));
        assert_eq!(inhibitors.flags(), prevents::LOG_OUT | SUSPEND);
        assert!(inhibitors.remove(cookie, ":1.5"));
        assert_eq!(inhibitors.first_against(prevents::LOG_OUT), None);
    }

    #[test]
    fn programs_cannot_take_back_requests_of_others() {
        let mut inhibitors = Inhibitors::default();
        let cookie = inhibitors.add(inhibitor(":1.5", prevents::LOG_OUT));
        assert!(!inhibitors.remove(cookie, ":1.6"));
        assert!(inhibitors.first_against(prevents::LOG_OUT).is_some());
    }

    #[test]
    fn a_program_that_ended_prevents_nothing() {
        let mut inhibitors = Inhibitors::default();
        inhibitors.add(inhibitor(":1.5", prevents::LOG_OUT));
        inhibitors.remove_owner(":1.5");
        assert_eq!(inhibitors.flags(), 0);
    }
}
