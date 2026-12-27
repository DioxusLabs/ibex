//! The time zone that a host gives to the VM.
use std::sync::{Arc, RwLock};

/// @ref LLP 0019.003#3-built-in-identity-and-discovery — the host supplies the
/// transition rules. Instants and local times use different offsets during
/// skipped or repeated wall-clock hours.
pub trait TimeZone: core::fmt::Debug + Send + Sync {
    fn name(&self) -> &str;
    fn offset_seconds(&self, utc_ms: i64) -> i32;
    fn local_offset_seconds(&self, wall_ms: i64) -> i32;
    fn display_name(&self, utc_ms: i64) -> String;
    fn lookup(&self, name: &str) -> Option<Arc<dyn TimeZone>>;
    /// The zone to use from now on, if this one is out of date. Every read of
    /// a local time asks this, so the usual answer must be cheap.
    fn refreshed(&self) -> Option<Arc<dyn TimeZone>> {
        None
    }
}

/// Script realms and workers share the main thread's zone. Release the lock
/// before consulting a rule, allocating in the VM or calling user code.
#[derive(Clone, Debug)]
pub struct HostTimeZone(Arc<RwLock<Arc<dyn TimeZone>>>);

impl HostTimeZone {
    pub fn new(zone: Arc<dyn TimeZone>) -> Self {
        Self(Arc::new(RwLock::new(zone)))
    }

    pub fn replace(&self, zone: Arc<dyn TimeZone>) {
        *self.0.write().unwrap() = zone;
    }

    pub(crate) fn current(&self) -> Arc<dyn TimeZone> {
        let zone = self.0.read().unwrap().clone();
        let Some(new) = zone.refreshed() else { return zone };
        let mut shared = self.0.write().unwrap();
        // Another thread can set a zone after the read above. Keep that one.
        if Arc::ptr_eq(&shared, &zone) {
            *shared = new;
        }
        shared.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;

    /// The first field is the name. A refresh sets the zone "set" in the owner, then gives "new".
    #[derive(Debug)]
    struct Zone(&'static str, Weak<RwLock<Arc<dyn TimeZone>>>);

    impl TimeZone for Zone {
        fn name(&self) -> &str {
            self.0
        }
        fn offset_seconds(&self, _: i64) -> i32 {
            0
        }
        fn local_offset_seconds(&self, _: i64) -> i32 {
            0
        }
        fn display_name(&self, _: i64) -> String {
            self.0.into()
        }
        fn lookup(&self, _: &str) -> Option<Arc<dyn TimeZone>> {
            None
        }
        fn refreshed(&self) -> Option<Arc<dyn TimeZone>> {
            if let Some(shared) = self.1.upgrade() {
                HostTimeZone(shared).replace(Arc::new(Zone("set", Weak::new())));
            }
            (self.0 == "old").then(|| Arc::new(Zone("new", Weak::new())) as _)
        }
    }

    #[test]
    fn a_refresh_does_not_replace_a_zone_that_the_host_sets_during_it() {
        let shared = HostTimeZone::new(Arc::new(Zone("old", Weak::new())));
        assert_eq!(shared.current().name(), "new");
        assert_eq!(shared.current().name(), "new");

        shared.replace(Arc::new(Zone("old", Arc::downgrade(&shared.0))));
        assert_eq!(shared.current().name(), "set");
        assert_eq!(shared.current().name(), "set");
    }
}
