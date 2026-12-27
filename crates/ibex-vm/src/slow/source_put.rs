//! @ref LLP 0019.003#6-source-loader — on a cache miss, non-strict CommonJS
//! ignores a false [[Set]] result. Every other store takes the same cache path
//! as strict code. No change to host writes.
//! Scripts and functions made from text have no source file. Their compiler marks each
//! non-strict function in the IBC, or names the store with `SloppySet` for embedded hosts.
use super::*;

/// An assignment by non-strict code that was compiled as a classic script.
pub(crate) fn generated(vm: &mut Vm, obj: Value, key: Value, val: Value) -> i32 {
    if let Err(status) = loose(vm, obj, key, val) {
        return status;
    }
    // Only plain objects have a cache by name. Give `array.length = n` the short way.
    // SAFETY: a value tagged as an object points at a live cell.
    let plain = |p| unsafe { (*(vm.heap.ptr_to_raw(p) as *const CellHeader)).kind() } == Some(CellKind::Object);
    if !key.is_string() || !obj.is_object() || obj.as_ptr().is_some_and(plain) {
        return put_by_val(vm, obj, key, val, false);
    }
    // SAFETY: the key is a live string.
    let atom = unsafe { vm.roots.atoms.intern_heap_string(&vm.heap, key.as_ptr().unwrap()) };
    let result = if vm.roots.atoms.is_oom() {
        Err(vm.make_range_error("Out of memory"))
    } else {
        crate::object::set_property(vm, obj, atom, val, None, false)
    };
    match result {
        Ok(()) => 0,
        Err(exc) => {
            if vm.state.status != DISPATCH_OOM {
                set_throw(vm, exc);
            }
            1
        }
    }
}

#[cfg(feature = "host-source-text")]
pub(crate) fn sloppy(vm: &Vm) -> bool {
    // SAFETY: the interpreter publishes its current frame on entry to a slow path.
    let Some(frame) = (unsafe { vm.state.fp.as_ref() }) else {
        return false;
    };
    let Some(module) = vm.modules.get(frame.module_id() as usize) else {
        return false;
    };
    let id = frame.fn_id;
    if module.view().function_is_non_strict(id) {
        return true;
    }
    let files = &module.source_files;
    let index = files.partition_point(|file| u32::from(file.base) <= id);
    let Some(file) = index.checked_sub(1).map(|n| &files[n]) else {
        return false;
    };
    file.sloppy.get((id - u32::from(file.base)) as usize) == Some(&true)
}

/// `set_property` drops a false result itself for these receivers. The hooks of
/// the other kinds only throw, and a frozen array or function can hold a setter.
fn cached(vm: &Vm, obj: Value) -> bool {
    let Some(ptr) = obj.as_ptr().filter(|_| obj.is_object()) else {
        return true;
    };
    // SAFETY: ptr is a live object and this predicate never allocates.
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    match hdr.kind() {
        Some(CellKind::Object | CellKind::Proxy) => true,
        Some(CellKind::Array | CellKind::Closure | CellKind::NativeFn) => !hdr.is_frozen_cell(),
        _ => false,
    }
}

/// Whether a false result throws, or the status of an assignment made here.
#[cfg(feature = "host-source-text")]
pub(super) fn by_id(vm: &mut Vm, obj: Value, atom: u32, val: Value) -> Result<bool, i32> {
    if !sloppy(vm) {
        return Ok(true);
    }
    if cached(vm, obj) {
        return Ok(false);
    }
    Err(assign(vm, obj, Key::Atom(atom), val))
}

#[cfg(feature = "host-source-text")]
pub(super) fn by_value(vm: &mut Vm, obj: Value, key: Value, val: Value) -> Result<bool, i32> {
    if !sloppy(vm) {
        return Ok(true);
    }
    loose(vm, obj, key, val).map(|()| false)
}

/// Ok when the ordinary setter follows, or the status of an assignment made here.
fn loose(vm: &mut Vm, obj: Value, key: Value, val: Value) -> Result<(), i32> {
    let indexed = |vm: &Vm| {
        let ptr = obj.as_ptr().unwrap();
        // SAFETY: the receiver is live.
        let kind = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const CellHeader)).kind() };
        kind == Some(CellKind::TypedArray) && value_to_array_index(vm, key).is_some()
    };
    if cached(vm, obj) || indexed(vm) {
        return Ok(());
    }
    Err(assign(vm, obj, Key::Computed(key), val))
}

enum Key {
    #[cfg(feature = "host-source-text")]
    Atom(u32),
    Computed(Value),
}

fn assign(vm: &mut Vm, obj: Value, key: Key, val: Value) -> i32 {
    let mut scope = vm.root_scope();
    let receiver = scope.root(obj);
    let value = scope.root(val);
    let result = (|| {
        let k = match key {
            Key::Computed(k) => k,
            #[cfg(feature = "host-source-text")]
            Key::Atom(atom) => crate::proxy::key_val_from_atom(scope.vm(), atom)?,
        };
        let k = scope.root(k);
        let live = scope.get(receiver);
        let target = crate::es2024_ops::to_object(scope.vm(), live)?;
        let args = [target, scope.get(k), scope.get(value), scope.get(receiver)];
        crate::collections::builtin_reflect(scope.vm(), 1, &args)
    })();
    match result {
        Ok(_) => 0,
        Err(exc) => {
            if scope.vm_ref().state.status != DISPATCH_OOM {
                set_throw(scope.vm(), exc);
            }
            1
        }
    }
}
