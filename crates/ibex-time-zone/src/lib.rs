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

/// An instant for Jiff, which holds the years from -9999 to 9999. A `Date` can hold years to 275760.
/// For those use an earlier year with the same calendar, which repeats every 400 years.
fn instant(ms: i64) -> Timestamp {
    const CYCLE: i64 = 146_097 * 86_400_000;
    const LIMIT: i64 = 19 * CYCLE;
    let ms = if ms.unsigned_abs() < LIMIT as u64 { ms } else { ms % CYCLE + ms.signum() * LIMIT };
    // Always in range, so never the default. `unwrap` would add the text of all Jiff errors, which
    // is 165,456 bytes in a program for the iOS Simulator.
    Timestamp::from_millisecond(ms).unwrap_or_default()
}

impl Rules {
    /// `find` resolves the zones that scripts name.
    pub fn new(zone: Zone, find: FindZone) -> Self {
        Self { zone, offsets: [const { AtomicU64::new(0) }; 16], find }
    }

    fn find_offset(&self, utc_ms: i64) -> i32 {
        self.zone.to_offset(instant(utc_ms)).seconds()
    }

    /// Whether the offset is the same for the whole block.
    fn steady(&self, block: i64) -> bool {
        let first = instant(block << BLOCK_BITS);
        let next = first.as_millisecond() + (1 << BLOCK_BITS);
        // A transition can fall exactly on the first instant, whose offset is already the new one.
        self.zone.following(first).next().is_none_or(|change| change.timestamp().as_millisecond() >= next)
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
        let wall = instant(wall_ms);
        // Compatible disambiguation picks the earlier instant on a fold and
        // advances by the length of a gap, including non-hour transitions.
        let civil = Zone::UTC.to_datetime(wall);
        self.zone
            .to_timestamp(civil)
            .map_or(0, |utc| ((wall.as_millisecond() - utc.as_millisecond()) / 1000) as i32)
    }

    fn display_name(&self, utc_ms: i64) -> String {
        if self.name() == "UTC" {
            return "Coordinated Universal Time".into();
        }
        self.zone.to_offset_info(instant(utc_ms)).abbreviation().to_string()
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
            // Blocks 16 apart share an entry. The last times are the limits of a `Date`.
            for ms in (-40..40).map(|i| i << (BLOCK_BITS + 4)).chain([-8_640_000_000_000_000, 8_640_000_000_000_000]) {
                check(ms);
                check(ms);
            }
        }
    }

    #[test]
    fn years_that_jiff_cannot_hold_have_the_offsets_of_the_zone() {
        let zone = Rules::new(find("America/New_York").unwrap(), find);
        // The offsets come from Node. The clock skips an hour at the third instant.
        for (utc_ms, offset, name) in [
            (253_402_232_400_000, -18_000, "EST"),
            (316_522_364_399_999, -18_000, "EST"),
            (316_522_364_400_000, -14_400, "EDT"),
            (8_639_993_620_800_000, -14_400, "EDT"),
            (8_640_000_000_000_000, -14_400, "EDT"),
            (-693_306_241_438_000, -17_762, "LMT"),
            (-8_640_000_000_000_000, -17_762, "LMT"),
        ] {
            // Twice, so that the second read can use what the first one stored.
            assert_eq!([zone.offset_seconds(utc_ms), zone.offset_seconds(utc_ms)], [offset; 2], "{utc_ms}");
            let wall_ms = utc_ms + i64::from(offset) * 1000;
            assert_eq!(zone.local_offset_seconds(wall_ms), offset, "{utc_ms}");
            assert_eq!(zone.display_name(utc_ms), name, "{utc_ms}");
        }
        // Not a `Date`, but the VM asks for the offset before it checks the limits.
        for ms in [i64::MIN, i64::MAX] {
            zone.offset_seconds(ms);
            zone.local_offset_seconds(ms);
        }
    }
}
