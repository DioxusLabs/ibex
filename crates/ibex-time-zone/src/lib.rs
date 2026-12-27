//! Time zone rules that hosts give to `ibex-vm`.
//!
//! Each host chooses its own zone database. The standalone host bundles one, and `ibex-jsi` reads
//! the one of the operating system.
//!
//! @ref LLP 0019.003#3-built-in-identity-and-discovery — resolve time zones in the host
use ibex_vm::host::TimeZone;
use jiff::Timestamp;
pub use jiff::tz::{TimeZone as Zone, TimeZoneDatabase};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Finds the zone with an IANA name in the database of the host.
pub type FindZone = fn(&str) -> Option<Zone>;

/// A zone, with the offsets of recently used blocks of time that hold no transition.
/// @ref LLP 0019.003#3-built-in-identity-and-discovery — a remembered offset is never stale
/// Each entry packs a block number, an offset in seconds and a flag that it is set.
#[derive(Debug)]
pub struct Rules {
    zone: Zone,
    offsets: [AtomicU64; 16],
    find: FindZone,
}

/// About 18.6 hours, so a block number fits in 32 bits for any time a `Date` can hold.
const BLOCK_BITS: u32 = 26;
/// Keeps offsets west of Greenwich positive.
const OFFSET_BIAS: i32 = 1 << 20;

impl Rules {
    /// `find` resolves the zones that scripts name.
    pub fn new(zone: Zone, find: FindZone) -> Self {
        Self { zone, offsets: [const { AtomicU64::new(0) }; 16], find }
    }

    fn find_offset(&self, utc_ms: i64) -> i32 {
        Timestamp::from_millisecond(utc_ms).map(|ts| self.zone.to_offset(ts).seconds()).unwrap_or(0)
    }

    /// Whether the offset is the same for the whole block.
    fn steady(&self, block: i64) -> bool {
        let edge = |block: i64| Timestamp::from_millisecond(block << BLOCK_BITS);
        // A transition can fall exactly on the first instant, whose offset is already the new one.
        let (Ok(first), Ok(next)) = (edge(block), edge(block + 1)) else { return false };
        self.zone.following(first).next().is_none_or(|change| change.timestamp() >= next)
    }
}

/// The zone with an IANA name. A script can choose the name, so never treat it as a path.
pub fn named(database: &TimeZoneDatabase, name: &str) -> Option<Zone> {
    if !is_zone_name(name) {
        return None;
    }
    database.get(name).ok().filter(|zone| zone.iana_name().is_some())
}

/// Whether a name stays inside a zone directory.
pub fn is_zone_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && !name.split('/').any(|s| matches!(s, "" | "." | ".."))
}

/// The name of the zone that the system links to.
#[cfg(unix)]
pub fn system_name() -> Option<String> {
    // An iPhone has only the second link. macOS and the iOS Simulator have only the first.
    ["/etc/localtime", "/var/db/timezone/localtime"].iter().find_map(|path| {
        let target = std::fs::read_link(path).ok()?;
        let (_, name) = target.to_str()?.rsplit_once("zoneinfo/")?;
        Some(name.to_owned())
    })
}

impl TimeZone for Rules {
    fn name(&self) -> &str {
        match self.zone.iana_name() {
            Some("Etc/UTC" | "Etc/GMT" | "GMT") | None => "UTC",
            Some(name) => name,
        }
    }

    fn offset_seconds(&self, utc_ms: i64) -> i32 {
        let block = utc_ms >> BLOCK_BITS;
        let entry = &self.offsets[block as usize % self.offsets.len()];
        let key = u64::from(block as u32) << 32 | 1 << 31;
        let known = entry.load(Relaxed);
        if known & (u64::MAX << 31) == key {
            return (known as u32 & 0x7fff_ffff) as i32 - OFFSET_BIAS;
        }
        let offset = self.find_offset(utc_ms);
        if i32::try_from(block).is_ok() && self.steady(block) {
            entry.store(key | (offset + OFFSET_BIAS) as u64, Relaxed);
        }
        offset
    }

    fn local_offset_seconds(&self, wall_ms: i64) -> i32 {
        let Ok(wall) = Timestamp::from_millisecond(wall_ms) else {
            return 0;
        };
        // Compatible disambiguation picks the earlier instant on a fold and
        // advances by the length of a gap, including non-hour transitions.
        let civil = Zone::UTC.to_datetime(wall);
        self.zone
            .to_timestamp(civil)
            .map(|utc| ((wall_ms - utc.as_millisecond()) / 1000) as i32)
            .unwrap_or(0)
    }

    fn display_name(&self, utc_ms: i64) -> String {
        if self.name() == "UTC" {
            return "Coordinated Universal Time".into();
        }
        Timestamp::from_millisecond(utc_ms)
            .map(|ts| self.zone.to_offset_info(ts).abbreviation().to_string())
            .unwrap_or_else(|_| "UTC".into())
    }

    fn lookup(&self, name: &str) -> Option<Arc<dyn TimeZone>> {
        Some(Arc::new(Rules::new((self.find)(name)?, self.find)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(name: &str) -> Option<Zone> {
        named(&TimeZoneDatabase::bundled(), name)
    }

    #[test]
    fn remembered_offsets_match_the_zone_around_every_transition() {
        for name in ["America/New_York", "Australia/Lord_Howe", "Africa/Casablanca", "Asia/Kolkata", "Pacific/Apia", "UTC"] {
            let zone = Rules::new(find(name).unwrap(), find);
            let check = |ms: i64| assert_eq!(zone.offset_seconds(ms), zone.find_offset(ms), "{name} {ms}");
            let first = Timestamp::from_second(-3_000_000_000).unwrap();
            for change in zone.zone.following(first).take(300) {
                let at = change.timestamp().as_millisecond();
                let block = (at >> BLOCK_BITS) << BLOCK_BITS;
                // Twice, so that the second read can use what the first one stored.
                for ms in [at - 1, at, block - 1, block, block + (1 << BLOCK_BITS), at + 1].repeat(2) {
                    check(ms);
                }
            }
            // Blocks 16 apart share an entry. The last times are outside the range of the zone rules.
            for ms in (-40..40).map(|i| i << (BLOCK_BITS + 4)).chain([-8_640_000_000_000_000, 8_640_000_000_000_000]) {
                check(ms);
                check(ms);
            }
        }
    }
}
