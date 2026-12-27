//! @ref LLP 0019.003#3-built-in-identity-and-discovery — resolve time zones
//! in the standalone host. Never mutate the OS environment to change a zone.
use ibex_time_zone::{Rules, TimeZoneDatabase, Zone, named};
use ibex_vm::host::HostTimeZone;
use std::sync::{Arc, LazyLock};

/// Ask for the bundled rules, because another crate in the build can enable the system database.
fn find(name: &str) -> Option<Zone> {
    static BUNDLED: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);
    named(&BUNDLED, name)
}

fn system_zone() -> Zone {
    // After 'delete process.env.TZ' the original OS variable may still exist.
    // Prefer the system's own link and never consult a user-provided path.
    #[cfg(unix)]
    if let Some(zone) = ibex_time_zone::system_name().and_then(|name| find(&name)) {
        return zone;
    }
    if std::env::var_os("TZ").is_none() {
        return Zone::system();
    }
    Zone::UTC
}

pub(super) fn update(vm: &mut ibex_vm::Vm, name: Option<&str>) {
    let zone = match name {
        None => system_zone(),
        Some(s) => find(s.strip_prefix(':').unwrap_or(s)).unwrap_or(Zone::UTC),
    };
    let zone = Arc::new(Rules::new(zone, find));
    if let Some(shared) = &vm.host_env.time_zone {
        shared.replace(zone);
    } else {
        vm.host_env.time_zone = Some(HostTimeZone::new(zone));
    }
}
