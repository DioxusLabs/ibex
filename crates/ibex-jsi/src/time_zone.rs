//! The time zone of the operating system, for `Date` and `Intl`.
//!
//! @ref LLP 0038#5-time-zone — follow the zone of the system, from the rules of the system
use ibex_time_zone::{Rules, TimeZoneDatabase, Zone, named};
use ibex_vm::host::{HostTimeZone, TimeZone};
use std::sync::{Arc, LazyLock};

/// Where the zone of the system comes from. Tests replace it.
#[derive(Clone, Copy, Debug)]
struct System {
    zone: fn() -> Option<Zone>,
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
    // `TZ` can select another zone for one process. Its case can differ from the name of the file.
    let zone = || match std::env::var("TZ") {
        Ok(name) => find(name.strip_prefix(':').unwrap_or(&name)),
        Err(_) => load(&platform::name()?),
    };
    host_time_zone(System { zone, generation: platform::generation })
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
        // Read this before the zone, so that a change in between brings another refresh.
        let generation = (self.system.generation)();
        if self.generation == Some(generation) {
            return None;
        }
        let zone = (self.system.zone)().unwrap_or(Zone::UTC);
        Some(Arc::new(Self {
            system: self.system,
            generation: Some(generation),
            rules: Rules::new(zone, find),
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

/// The zone that the system selects. Its name has the case of the file, so there is no need to list
/// the directory, which takes milliseconds.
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

    /// The files that `libc` reads, in the same order. The first holds updates of the rules before
    /// Android 14. The second is in an updatable module, since Android 10. The last is as old as the
    /// system, and four years behind the second on an Android 13 phone.
    pub fn database() -> TimeZoneDatabase {
        [
            "/data/misc/zoneinfo/current/tzdata",
            "/apex/com.android.tzdata/etc/tz/tzdata",
            "/system/usr/share/zoneinfo/tzdata",
        ]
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
    #[cfg(target_vendor = "apple")]
    use std::{
        ffi::{CStr, c_char, c_int},
        sync::OnceLock,
        sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    };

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
        static ZONE: Notification = Notification::new(c"com.apple.system.timezone");
        ZONE.count()
    }

    /// Counts the posts of a notification. The runtimes of a process share the count, because only
    /// one check sees each post.
    #[cfg(target_vendor = "apple")]
    pub struct Notification {
        name: &'static CStr,
        token: OnceLock<Option<c_int>>,
        next_check: AtomicU64,
        count: AtomicU32,
    }

    #[cfg(target_vendor = "apple")]
    impl Notification {
        /// One check takes about 14,000 ns in the iOS Simulator, and 37 ns on an iPhone 16 Pro.
        const CHECK_INTERVAL_NS: u64 = 100_000_000;

        pub const fn new(name: &'static CStr) -> Self {
            let (next_check, count) = (AtomicU64::new(0), AtomicU32::new(0));
            Self { name, token: OnceLock::new(), next_check, count }
        }

        /// A number that changes soon after a post. The first call can also change it.
        pub fn count(&self) -> u32 {
            unsafe extern "C" {
                fn clock_gettime_nsec_np(clock: libc::clockid_t) -> u64;
            }
            // SAFETY: the function only reads a clock.
            let now = unsafe { clock_gettime_nsec_np(libc::CLOCK_UPTIME_RAW) };
            if now >= self.next_check.load(Relaxed) {
                self.next_check.store(now + Self::CHECK_INTERVAL_NS, Relaxed);
                if self.posted() {
                    self.count.fetch_add(1, Relaxed);
                }
            }
            self.count.load(Relaxed)
        }

        /// Whether there was a post since the last check.
        fn posted(&self) -> bool {
            unsafe extern "C" {
                fn notify_register_check(name: *const c_char, token: *mut c_int) -> u32;
                fn notify_check(token: c_int, changed: *mut c_int) -> u32;
            }
            let token = self.token.get_or_init(|| {
                let mut token = 0;
                // SAFETY: the name ends with NUL.
                let status = unsafe { notify_register_check(self.name.as_ptr(), &mut token) };
                (status == 0).then_some(token)
            });
            let mut changed = 0;
            // SAFETY: the token is registered and never cancelled.
            token.is_some_and(|token| unsafe { notify_check(token, &mut changed) } == 0)
                && changed != 0
        }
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
        /// The name of the zone, the generation, and how often the zone was read.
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
            let zone = || {
                SYSTEM.with(|s| s.set((s.get().0, s.get().1, s.get().2 + 1)));
                load(SYSTEM.get().0)
            };
            let zone = host_time_zone(System { zone, generation: || SYSTEM.get().1 });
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
            // Jiff holds no later year.
            "new Date(9999, 11, 31).toISOString() === '9999-12-31T05:00:00.000Z'",
            "new Date(12000, 6, 1).getTimezoneOffset() === 240",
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
             var saved = new Intl.DateTimeFormat('en-GB', time);
             var inNewYork = new Intl.DateTimeFormat('en-GB', { timeZone: 'America/New_York' })",
            &[
                "saved.resolvedOptions().timeZone === 'Europe/Warsaw'",
                "saved.format(noon) === '14:00'",
                "noon.toLocaleTimeString('en-GB') === '14:00:00'",
                "format('Asia/Kathmandu') === '17:45' && format('asia/kathmandu') === '17:45'",
                "(() => { try { format('Mars/Olympus') } catch (e) { return e instanceof RangeError } })()",
                "new Date('9999-12-31T23:59:59.999Z').toLocaleDateString('en-US') === '1/1/10000'",
                "new Date('9999-12-31T23:59:59.999Z').toLocaleDateString('pl', { year: '2-digit' }) === '00'",
                "new Date(12000, 6, 1).toLocaleDateString('pl', { dateStyle: 'full' }) === 'sobota, 1 lipca 12000'",
                // The largest date. Its local time is after the limit, which applies only to UTC.
                "new Date(8.64e15).toLocaleDateString('en-US') === '9/13/275760'",
                "new Intl.DateTimeFormat('en-US').format(8.64e15) === '9/13/275760'",
                "(() => { try { inNewYork.format(8.64e15 + 1) } catch (e) { return e instanceof RangeError } })()",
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

    #[cfg(target_vendor = "apple")]
    #[test]
    fn only_a_post_changes_the_count_of_a_notification() {
        use std::ffi::{CString, c_char};
        use std::time::Duration;
        unsafe extern "C" {
            fn notify_post(name: *const c_char) -> u32;
        }
        let name = CString::new(format!("dev.expo.ibex.test.{}", std::process::id())).unwrap();
        let name = Box::leak(name.into_boxed_c_str());
        let notification = platform::Notification::new(name);
        // Longer than the time between two checks.
        let next = || {
            std::thread::sleep(Duration::from_millis(110));
            notification.count()
        };
        // The first check can report a post from before it.
        notification.count();
        let count = next();
        assert_eq!(next(), count);

        assert_eq!(unsafe { notify_post(name.as_ptr()) }, 0);
        // The system can need some time to deliver the post.
        assert!((0..50).any(|_| next() != count));
        assert_eq!(next(), count + 1);
    }
}
