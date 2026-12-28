//! `TZ` belongs to the process, so this test needs its own.
#![cfg(all(feature = "compiler", feature = "intl"))]

use ibex_jsi::error::{IBEX_JSI_NUMBER, IBEX_JSI_OK, IbexJsiError, IbexJsiValue};
use ibex_jsi::{ibex_jsi_eval, ibex_jsi_runtime_create, ibex_jsi_runtime_destroy};

#[test]
fn a_new_runtime_uses_the_zone_of_the_process() {
    // SAFETY: no other thread reads the environment yet.
    unsafe { std::env::set_var("TZ", ":america/new_york") };
    let source = "
        if (Intl.DateTimeFormat().resolvedOptions().timeZone !== 'America/New_York') throw 'name';
        new Date(2026, 0, 15).getTimezoneOffset() * 1000 + new Date(2026, 6, 15).getTimezoneOffset()";
    let (mut out, mut err) = (IbexJsiValue::UNDEFINED, IbexJsiError::EMPTY);
    unsafe {
        let rt = ibex_jsi_runtime_create(0);
        let (data, len) = (source.as_ptr(), source.len());
        let status = ibex_jsi_eval(rt, data, len, std::ptr::null(), 0, &mut out, &mut err);
        assert_eq!((status, out.kind), (IBEX_JSI_OK, IBEX_JSI_NUMBER));
        assert_eq!(out.data.number, 300_240.0);
        ibex_jsi_runtime_destroy(rt);
    }
}
