//! The locale of the user, for `Intl` and the `toLocale...String` methods.
//!
//! @ref LLP 0038#6-default-locale — the host gives the locale, because Android has it only in Java
use crate::handles::IbexJsiRuntime;
use ibex_vm::host::HostLocale;
use std::ffi::c_char;

/// Writes a locale, without a NUL, and returns its length. Returns 0 if there is none.
pub type IbexJsiLocaleFn = unsafe extern "C" fn(out: *mut c_char, capacity: usize) -> usize;

/// # Safety
/// `rt` must be a live runtime or null. `locale` must follow the contract in `ibex_jsi.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_jsi_set_locale_fn(
    rt: *mut IbexJsiRuntime,
    locale: Option<IbexJsiLocaleFn>,
) {
    if rt.is_null() {
        return;
    }
    // SAFETY: the caller gives a live runtime and does not use it on another thread.
    let vm = unsafe { (*rt).vm_mut() };
    vm.host_env.locale = locale.map(|locale| HostLocale::new(move || read(locale)));
}

fn read(locale: IbexJsiLocaleFn) -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: the function writes at most `capacity` bytes.
    let len = unsafe { locale(buffer.as_mut_ptr().cast(), buffer.len()) };
    let name = std::str::from_utf8(buffer.get(..len)?).ok()?;
    // `NSLocale` can give `pl_PL@calendar=buddhist`. Hermes ignores the part after `@` too.
    let tag = name.split('@').next()?.replace('_', "-");
    (!tag.is_empty()).then_some(tag)
}

#[cfg(all(test, feature = "compiler", feature = "intl"))]
mod tests {
    use super::*;
    use crate::error::{IBEX_JSI_BOOL, IBEX_JSI_OK, IbexJsiError, IbexJsiValue};
    use std::cell::Cell;

    thread_local! {
        static NAME: Cell<&'static str> = const { Cell::new("") };
        static READS: Cell<u32> = const { Cell::new(0) };
    }

    unsafe extern "C" fn selected(out: *mut c_char, capacity: usize) -> usize {
        READS.set(READS.get() + 1);
        let name = NAME.get();
        if name.len() <= capacity {
            unsafe { std::ptr::copy_nonoverlapping(name.as_ptr(), out.cast(), name.len()) };
        }
        name.len()
    }

    fn check(rt: *mut IbexJsiRuntime, source: &str) {
        let (mut out, mut err) = (IbexJsiValue::UNDEFINED, IbexJsiError::EMPTY);
        let (data, len) = (source.as_ptr(), source.len());
        let status =
            unsafe { crate::ibex_jsi_eval(rt, data, len, std::ptr::null(), 0, &mut out, &mut err) };
        let passed =
            status == IBEX_JSI_OK && out.kind == IBEX_JSI_BOOL && unsafe { out.data.boolean };
        assert!(passed, "{} {source}", NAME.get());
    }

    #[test]
    fn intl_follows_the_locale_of_the_host() {
        let rt = unsafe { crate::ibex_jsi_runtime_create(0) };
        let resolved =
            "var resolved = () => ['NumberFormat', 'DateTimeFormat', 'PluralRules', 'ListFormat']
            .map(name => new Intl[name]().resolvedOptions().locale);
            var all = locale => resolved().every(l => l === locale); true";
        check(rt, resolved);
        check(rt, "all('en-US')");

        unsafe { ibex_jsi_set_locale_fn(rt, Some(selected)) };
        assert_eq!(READS.get(), 0, "nothing must read the locale at startup");

        NAME.set("pl-PL");
        check(rt, "var saved = new Intl.NumberFormat(); all('pl-PL')");
        check(rt, "(1234567.5).toLocaleString() === '1\u{a0}234\u{a0}567,5'");
        check(rt, "new Date(0).toLocaleDateString(undefined, { dateStyle: 'long', timeZone: 'UTC' }) === '1 stycznia 1970'");
        check(rt, "new Intl.PluralRules().select(3) === 'few'");

        let reads = READS.get();
        check(rt, "(0.5).toLocaleString('en-GB') === '0.5' && new Date(0).toLocaleDateString('de') !== ''");
        check(rt, "saved.format(0.5) === '0,5'");
        assert_eq!(READS.get(), reads, "nothing must read a locale that the script does not need");

        // The user selects another language while the app runs.
        NAME.set("de-AT");
        check(rt, "all('de-AT') && saved.resolvedOptions().locale === 'pl-PL'");

        for (name, tag) in [
            ("en_PL", "en-PL"),
            ("zh-Hans_CN", "zh-Hans-CN"),
            ("pl_PL@calendar=buddhist", "pl-PL"),
            // Not supported, not a locale, and nothing.
            ("gsw_CH", "en-US"),
            ("not a locale", "en-US"),
            ("", "en-US"),
        ] {
            NAME.set(name);
            check(rt, &format!("all('{tag}')"));
        }
        NAME.set(Box::leak("en-x-".repeat(60).into_boxed_str()));
        check(rt, "all('en-US')");

        NAME.set("pl-PL");
        unsafe { ibex_jsi_set_locale_fn(rt, None) };
        check(rt, "all('en-US')");

        unsafe {
            crate::ibex_jsi_runtime_destroy(rt);
            ibex_jsi_set_locale_fn(std::ptr::null_mut(), Some(selected));
        }
    }
}
