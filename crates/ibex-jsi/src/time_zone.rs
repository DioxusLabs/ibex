//! The time zone of the operating system, for `Date` and `Intl`.
//!
//! @ref LLP 0038#5-time-zone — follow the zone of the system, from the rules of the system
use ibex_time_zone::{Rules, TimeZoneDatabase, Zone, named};
use ibex_vm::host::{HostTimeZone, TimeZone};
use std::sync::{Arc, LazyLock};

/// Where the zone of the system comes from. Tests replace it.
#[derive(Clone, Copy, Debug)]
struct System {
    name: fn() -> Option<String>,
    /// A number that changes soon after the user selects another zone.
    generation: fn() -> u32,
}

#[derive(Debug)]
struct SystemZone {
    system: System,
    /// `None` until a script first needs a local time, so that startup reads no zone files.
    generation: Option<u32>,
    rules: Rules,
}

pub(crate) fn system_time_zone() -> HostTimeZone {
    // `TZ` can select another zone for one process.
    let name = || std::env::var("TZ").ok().or_else(platform::name);
    host_time_zone(System { name, generation: platform::generation })
}

fn host_time_zone(system: System) -> HostTimeZone {
    HostTimeZone::new(Arc::new(SystemZone {
        system,
        generation: None,
        rules: Rules::new(Zone::UTC, find),
    }))
}

impl TimeZone for SystemZone {
    fn refreshed(&self) -> Option<Arc<dyn TimeZone>> {
        // Read this before the name, so that a change in between brings another refresh.
        let generation = (self.system.generation)();
        if self.generation == Some(generation) {
            return None;
        }
        let name = (self.system.name)();
        let zone = name.and_then(|name| load(name.strip_prefix(':').unwrap_or(&name)));
        Some(Arc::new(Self {
            system: self.system,
            generation: Some(generation),
            rules: Rules::new(zone.unwrap_or(Zone::UTC), find),
        }))
    }

    fn name(&self) -> &str {
        self.rules.name()
    }

    fn offset_seconds(&self, utc_ms: i64) -> i32 {
        self.rules.offset_seconds(utc_ms)
    }

    fn local_offset_seconds(&self, wall_ms: i64) -> i32 {
        self.rules.local_offset_seconds(wall_ms)
    }

    fn display_name(&self, utc_ms: i64) -> String {
        self.rules.display_name(utc_ms)
    }

    fn lookup(&self, name: &str) -> Option<Arc<dyn TimeZone>> {
        self.rules.lookup(name)
    }
}

/// A zone that a script names, in any case.
fn find(name: &str) -> Option<Zone> {
    static DATABASE: LazyLock<TimeZoneDatabase> = LazyLock::new(platform::database);
    named(&DATABASE, name)
}

/// The zone of the system. Its name has the case of the file, so there is no need to list the
/// directory, which takes milliseconds.
fn load(name: &str) -> Option<Zone> {
    #[cfg(all(unix, not(target_os = "android")))]
    if ibex_time_zone::is_zone_name(name)
        && let Ok(data) = std::fs::read(format!("{}/{name}", platform::DIRECTORY))
        && let Ok(zone) = Zone::tzif(name, &data)
    {
        return Some(zone);
    }
    find(name)
}

#[cfg(target_os = "android")]
mod platform {
    use super::TimeZoneDatabase;
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};

    const PROPERTY: &CStr = c"persist.sys.timezone";

    unsafe extern "C" {
        fn __system_property_find(name: *const c_char) -> *const c_void;
        fn __system_property_serial(property: *const c_void) -> u32;
    }

    /// The first file is in an updatable module. The second is as old as the system, and four years
    /// behind the first on an Android 13 phone.
    pub fn database() -> TimeZoneDatabase {
        ["/apex/com.android.tzdata/etc/tz/tzdata", "/system/usr/share/zoneinfo/tzdata"]
            .iter()
            .find_map(|path| TimeZoneDatabase::from_concatenated_path(path).ok())
            .unwrap_or(TimeZoneDatabase::none())
    }

    pub fn name() -> Option<String> {
        let mut value = [0u8; libc::PROP_VALUE_MAX as usize];
        // SAFETY: the name ends with NUL, and the buffer has the size that the function requires.
        unsafe { libc::__system_property_get(PROPERTY.as_ptr(), value.as_mut_ptr().cast()) };
        let name = CStr::from_bytes_until_nul(&value).ok()?.to_str().ok()?;
        (!name.is_empty()).then(|| name.to_owned())
    }

    pub fn generation() -> u32 {
        static FOUND: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        let mut property = FOUND.load(Relaxed).cast_const();
        // SAFETY: the name ends with NUL. A property stays valid for the life of the process.
        unsafe {
            if property.is_null() {
                property = __system_property_find(PROPERTY.as_ptr());
                if property.is_null() {
                    return 0;
                }
                FOUND.store(property.cast_mut(), Relaxed);
            }
            __system_property_serial(property)
        }
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    use super::TimeZoneDatabase;

    #[cfg(unix)]
    pub const DIRECTORY: &str = "/usr/share/zoneinfo";

    pub fn database() -> TimeZoneDatabase {
        #[cfg(unix)]
        if let Ok(database) = TimeZoneDatabase::from_dir(DIRECTORY) {
            return database;
        }
        TimeZoneDatabase::none()
    }

    pub fn name() -> Option<String> {
        #[cfg(unix)]
        return ibex_time_zone::system_name();
        #[cfg(not(unix))]
        None
    }

    /// The system posts this notification when the user selects another zone.
    #[cfg(target_vendor = "apple")]
    pub fn generation() -> u32 {
        use std::ffi::{c_char, c_int};
        use std::sync::OnceLock;
        use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

        unsafe extern "C" {
            fn clock_gettime_nsec_np(clock: libc::clockid_t) -> u64;
            fn notify_register_check(name: *const c_char, token: *mut c_int) -> u32;
            fn notify_check(token: c_int, changed: *mut c_int) -> u32;
        }
        /// One check takes about 14,000 ns in the iOS Simulator, and 37 ns on an iPhone 16 Pro.
        const CHECK_INTERVAL_NS: u64 = 100_000_000;
        static NEXT_CHECK: AtomicU64 = AtomicU64::new(0);
        static TOKEN: OnceLock<Option<c_int>> = OnceLock::new();
        // The runtimes of a process share the token, and only one of them sees each change.
        static CHANGES: AtomicU32 = AtomicU32::new(0);

        // SAFETY: the function only reads a clock.
        let now = unsafe { clock_gettime_nsec_np(libc::CLOCK_UPTIME_RAW) };
        if now < NEXT_CHECK.load(Relaxed) {
            return CHANGES.load(Relaxed);
        }
        NEXT_CHECK.store(now + CHECK_INTERVAL_NS, Relaxed);
        let token = TOKEN.get_or_init(|| {
            let mut token = 0;
            // SAFETY: the name ends with NUL.
            let status =
                unsafe { notify_register_check(c"com.apple.system.timezone".as_ptr(), &mut token) };
            (status == 0).then_some(token)
        });
        let mut changed = 0;
        // SAFETY: the token is registered and never cancelled.
        if let Some(token) = *token
            && unsafe { notify_check(token, &mut changed) } == 0
            && changed != 0
        {
            CHANGES.fetch_add(1, Relaxed);
        }
        CHANGES.load(Relaxed)
    }

    #[cfg(not(target_vendor = "apple"))]
    pub fn generation() -> u32 {
        0
    }
}

#[cfg(all(test, feature = "compiler"))]
mod tests {
    use super::*;
    use crate::error::{IBEX_JSI_BOOL, IBEX_JSI_OK, IbexJsiError, IbexJsiValue};
    use crate::handles::IbexJsiRuntime;
    use std::cell::Cell;

    thread_local! {
        /// The name, the generation, and how often the name was read.
        static SYSTEM: Cell<(&'static str, u32, u32)> = const { Cell::new(("UTC", 0, 0)) };
    }

    fn select(name: &'static str) {
        SYSTEM.with(|s| s.set((name, s.get().1 + 1, s.get().2)));
    }

    fn reads() -> u32 {
        SYSTEM.get().2
    }

    struct Runtime(*mut IbexJsiRuntime);

    impl Runtime {
        fn new() -> Self {
            let rt = unsafe { crate::ibex_jsi_runtime_create(0) };
            let name = || {
                SYSTEM.with(|s| s.set((s.get().0, s.get().1, s.get().2 + 1)));
                Some(SYSTEM.get().0.to_owned())
            };
            let zone = host_time_zone(System { name, generation: || SYSTEM.get().1 });
            unsafe { (*(*rt).vm.get()).host_env.time_zone = Some(zone) };
            Self(rt)
        }

        /// Runs statements, then checks that every expression is true.
        fn check(&self, setup: &str, expressions: &[&str]) {
            assert!(self.eval(&format!("{setup}; true")), "{setup}");
            let failed: Vec<_> = expressions.iter().filter(|e| !self.eval(e)).collect();
            assert!(failed.is_empty(), "{failed:#?}");
        }

        fn eval(&self, source: &str) -> bool {
            let (mut out, mut err) = (IbexJsiValue::UNDEFINED, IbexJsiError::EMPTY);
            let (data, len) = (source.as_ptr(), source.len());
            let status = unsafe {
                crate::ibex_jsi_eval(self.0, data, len, std::ptr::null(), 0, &mut out, &mut err)
            };
            status == IBEX_JSI_OK && out.kind == IBEX_JSI_BOOL && unsafe { out.data.boolean }
        }
    }

    impl Drop for Runtime {
        fn drop(&mut self) {
            unsafe { crate::ibex_jsi_runtime_destroy(self.0) };
        }
    }

    #[test]
    fn dates_follow_the_zone_of_the_system() {
        select("America/New_York");
        let rt = Runtime::new();
        rt.check(
            "var noon = new Date('2026-07-03T12:00:00Z')",
            &["Date.now() > 0", "noon.toISOString() === '2026-07-03T12:00:00.000Z'"],
        );
        assert_eq!(reads(), 0, "UTC operations must not read the zone");

        rt.check("", &[
            "noon.getHours() === 8 && noon.getTimezoneOffset() === 240",
            "new Date(2026, 0, 15).getTimezoneOffset() === 300",
            "new Date(2026, 6, 3, 9).toISOString() === '2026-07-03T13:00:00.000Z'",
            "new Date('2026-07-03T09:00').toISOString() === '2026-07-03T13:00:00.000Z'",
            // The clock skips 02:30 on this day, and shows 01:30 twice on the other one.
            "new Date(2026, 2, 8, 2, 30).toISOString() === '2026-03-08T07:30:00.000Z'",
            "new Date(2026, 10, 1, 1, 30).toISOString() === '2026-11-01T05:30:00.000Z'",
            "noon.toString() === 'Fri Jul 03 2026 08:00:00 GMT-0400 (EDT)'",
        ]);
        assert_eq!(reads(), 1, "the zone must be read once");

        select("Asia/Kathmandu");
        rt.check("", &[
            "noon.getHours() === 17 && noon.getMinutes() === 45",
            "noon.getTimezoneOffset() === -345",
        ]);
        assert_eq!(reads(), 2);

        for unknown in ["Mars/Olympus", "../../../etc/passwd", ""] {
            select(unknown);
            rt.check("", &["noon.getHours() === 12 && noon.getTimezoneOffset() === 0"]);
        }
    }

    #[cfg(feature = "intl")]
    #[test]
    fn intl_uses_the_zone_of_the_system_and_named_zones() {
        select("Europe/Warsaw");
        let rt = Runtime::new();
        rt.check(
            "var noon = new Date('2026-07-03T12:00:00Z');
             var time = { hour: 'numeric', minute: 'numeric' };
             var format = timeZone => new Intl.DateTimeFormat('en-GB', { ...time, timeZone }).format(noon);
             var saved = new Intl.DateTimeFormat('en-GB', time)",
            &[
                "saved.resolvedOptions().timeZone === 'Europe/Warsaw'",
                "saved.format(noon) === '14:00'",
                "noon.toLocaleTimeString('en-GB') === '14:00:00'",
                "format('Asia/Kathmandu') === '17:45' && format('asia/kathmandu') === '17:45'",
                "(() => { try { format('Mars/Olympus') } catch (e) { return e instanceof RangeError } })()",
            ],
        );
        select("America/New_York");
        rt.check("", &[
            "saved.format(noon) === '14:00'",
            "new Intl.DateTimeFormat('en-GB', time).format(noon) === '08:00'",
        ]);
    }

    #[test]
    fn the_file_and_the_database_have_the_same_rules() {
        for name in ["America/New_York", "Europe/Warsaw", "Africa/Casablanca", "Australia/Lord_Howe"] {
            let (file, database) = (load(name).unwrap(), find(name).unwrap());
            assert_eq!(file.iana_name(), Some(name));
            assert_eq!(file, database);
        }
    }

    #[test]
    fn an_unchanged_system_keeps_its_generation() {
        // The first call can report a change.
        platform::generation();
        assert_eq!(platform::generation(), platform::generation());
    }
}
