use super::*;
/// Resolve `new.target` for the active frame, walking past fast-path `super(...)` frames.
pub(crate) fn resolve_new_target(vm: &Vm) -> Value {
    let mut f = vm.state.fp;
    if f.is_null() || f < vm.state.frames_base {
        return Value::UNDEFINED;
    }
    loop {
        let cur = f as usize;
        if let Some(&(_, root_idx)) = vm.construct_targets.iter().rev().find(|&&(fp, _)| fp == cur) {
            return vm.root_at(root_idx);
        }
        unsafe {
            if (*f).is_super_call() && f > vm.state.frames_base {
                // `super(...)` in an arrow function passes the constructor's
                // `new.target` as a fourth argument. The caller still holds it.
                let call = (*f).saved_ip.sub(usize::from((*f).call_len.max(1)));
                f = f.sub(1);
                let bid = u16::from_le_bytes([*call.add(2), *call.add(3)]);
                if *call == ibex_bc::Opcode::CallBuiltin as u8
                    && u32::from(bid) == crate::builtin_ids::BuiltinId::CallSuperSpread as u32
                    && *call.add(5) == 4
                {
                    return Value(*(*f).regs.add(usize::from(*call.add(4)) + 3));
                }
                continue;
            }
            return if (*f).is_construct() {
                (*f).closure
            } else {
                Value::UNDEFINED
            };
        }
    }
}
