//! Native calls that a short grant interrupts, but that no guest code has seen yet.
//!
//! @ref LLP 0031.017#restarted-calls — a paused native call starts again at its instruction. If each
//! attempt spent its grant, a call that costs more than one grant would never finish.

use crate::Vm;
use ibex_value::Value;

#[derive(Default)]
pub(crate) struct Restarts {
    /// Goes up whenever native code calls a function of the guest or the host, or when the host's
    /// overdraw cap refuses a scan. Such an attempt keeps its charge.
    pub(crate) calls: u64,
    waiting: Option<Waiting>,
}

/// The call at `site` starts again once `need` fuel has gathered.
struct Waiting {
    site: (usize, usize),
    need: u64,
}

impl Vm {
    /// Run a native call that has no effect before its last charge, unless it calls guest code.
    ///
    /// If the fuel runs out first, wait for twice as much. So all attempts together do at most twice
    /// the work of the last one, which pays the full price. Hand back what the failed attempt spent
    /// unless [`Restarts::calls`] went up.
    #[inline]
    pub(crate) fn restartable(
        &mut self, f: impl FnOnce(&mut Vm) -> Result<Value, Value>,
    ) -> Result<Value, Value> {
        if self.state.fuel_remaining_u64 == u64::MAX || !crate::regexp_retry::stepped_outer(self) {
            return f(self);
        }
        let site = (self.state.cur_ip as usize, self.state.fp as usize);
        let state = &self.state;
        let left = state.fuel_budget_left.min(state.fuel_slice_granted);
        let balance = state.fuel_remaining_u64.saturating_add(left.into());
        let spent = state.fuel_spent.saturating_add((state.fuel_slice_granted - left).into());
        if let Some(need) = self.restarts.waiting.take().filter(|r| r.site == site).map(|r| r.need)
            && self.defer_unpaid_charge(need)
        {
            self.restarts.waiting = Some(Waiting { site, need });
            return Ok(Value::UNDEFINED);
        }
        let (calls, debt) = (self.restarts.calls, self.nested_overdraw_used);
        let result = f(self);
        if self.state.status == crate::abi::DISPATCH_BUDGET
            && !self.overdraw_exceeded
            && self.state.fuel_spent != spent
        {
            self.restarts.waiting = Some(Waiting { site, need: balance.saturating_mul(2) });
            if self.restarts.calls == calls {
                self.state.fuel_spent = spent;
                self.state.fuel_remaining_u64 = balance;
                self.nested_overdraw_used = debt;
                return Ok(Value::UNDEFINED);
            }
        }
        result
    }
}
