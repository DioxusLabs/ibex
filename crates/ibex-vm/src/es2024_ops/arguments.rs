//! Build the arguments object with the appropriate callee descriptor.
use super::*;

/// `mapped` allows parameters to share the values. `callee` is the function unless it is for strict code.
pub(super) fn tag(vm: &mut Vm, arg0: Value, mapped: bool, callee: bool) -> Result<Value, Value> {
    if !arg0.is_object() {
        return Ok(arg0);
    }
    let ptr = arg0.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Array) {
        return Ok(arg0);
    }
    let len = crate::array::array_len(vm, ptr);
    if !mapped && let Some(fast) = crate::object_fast::try_fast_tag_arguments_obj(vm, arg0, len)? {
        return Ok(fast);
    }
    let mut scope = vm.root_scope();
    let h_arr = scope.root(arg0);
    let op = scope.vm_ref().roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(scope.vm(), op, (len + 4).min(32) as u16)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    let h_obj = scope.root(Value::from_object(obj));
    for i in 0..len {
        let v = crate::array::array_get(scope.vm_ref(), scope.get_ptr(h_arr), i);
        let a = scope.vm().roots.atoms.intern(&i.to_string());
        let op_p = scope.get_ptr(h_obj);
        let _ = put_own_prop_unchecked(scope.vm(), op_p, a, v);
    }
    let op_p = scope.get_ptr(h_obj);
    let _ = crate::es2024_wave::def_attrs_oom(
        scope.vm(),
        op_p,
        "length",
        Value::from_f64(len as f64),
        true,
        false,
        true,
    );
    let a_iter_k = crate::collections::symbol_to_prop_key(crate::collections::SYM_ITERATOR);
    let a_vals = scope.vm().roots.atoms.intern("values");
    let ap = Value::from_object(scope.vm_ref().roots.intrinsics.array_proto);
    let arr_vals = crate::object::get_prop_by_atom(scope.vm(), ap, a_vals);
    let op_p = scope.get_ptr(h_obj);
    let _ = crate::es2024_wave::def_attrs_oom(
        scope.vm(),
        op_p,
        &a_iter_k,
        arr_vals,
        true,
        false,
        true,
    );
    if mapped && callee {
        let callee = if scope.vm_ref().roots.active_frames != 0 {
            unsafe { (*scope.vm_ref().state.fp).closure }
        } else { Value::UNDEFINED };
        let obj = scope.get_ptr(h_obj);
        crate::es2024_wave::def_attrs_oom(scope.vm(), obj, "callee", callee, true, false, true)
            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    } else {
        // Install strict-mode non-configurable %ThrowTypeError% accessor for `callee`
        // directly from Function.prototype's own `caller` accessor slot (zero temp objects/strings!).
        let fp_ptr = scope.vm_ref().roots.intrinsics.function_proto;
        let a_caller = scope.vm().roots.atoms.intern("caller");
        let fp_sh = unsafe {
            (*(scope.vm_ref().heap.ptr_to_raw(fp_ptr) as *const ibex_heap::ObjectCell))
                .header
                .extra
        };
        if let Some(cdesc) = scope.vm_ref().shapes.lookup(fp_sh, a_caller)
            && (cdesc.attrs & crate::shape::PROP_ACCESSOR) != 0
        {
            let pair_val = crate::object::read_own_slot(scope.vm_ref(), fp_ptr, cdesc.slot);
            let h_pair = scope.root(pair_val);
            let a_callee = scope.vm().roots.atoms.intern("callee");
            let op_p = scope.get_ptr(h_obj);
            let pv = scope.get(h_pair);
            let _ = crate::object::put_own_prop_with_attrs(
                scope.vm(),
                op_p,
                a_callee,
                pv,
                crate::shape::PROP_ACCESSOR,
            );
        }
    }
    let a_args = scope.vm().roots.atoms.intern_internal(ARGUMENTS_TAG_KEY);
    let op_p = scope.get_ptr(h_obj);
    // A mapped object keeps the number of arguments here until it has to split one off.
    let tag = if mapped { Value::from_f64(len as f64) } else { Value::TRUE };
    put_own_prop_unchecked(scope.vm(), op_p, a_args, tag)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    if mapped {
        // Send deletions and definitions to the slow paths, which call `split_off`.
        let op_p = scope.get_ptr(h_obj);
        unsafe {
            (*(scope.vm_ref().heap.ptr_to_raw(op_p) as *mut ibex_heap::ObjectCell)).header.meta |=
                ibex_heap::FLAG_OBJ_NON_CONFIG;
        }
    }
    if !mapped && len <= 16 && scope.vm_ref().shapes.args_shapes[len] == 0 {
        let op_p = scope.get_ptr(h_obj);
        let final_sh = unsafe {
            (*(scope.vm_ref().heap.ptr_to_raw(op_p) as *const ibex_heap::ObjectCell))
                .header
                .extra
        };
        if !scope.vm_ref().shapes.is_dict(final_sh)
            && scope.vm_ref().shapes.get(final_sh).prop_count == (len + 4) as u32
        {
            scope.vm().shapes.args_shapes[len] = final_sh;
        }
    }
    Ok(scope.get(h_obj))
}

// @ref LLP 0005.003#mapped-arguments — a parameter reads and writes the property of the arguments
// object until that property is deleted, frozen or redefined. Then it keeps its value in an array
// of its own, `[count, value of parameter 0, …]`, whose holes are the parameters that still share.

fn tag_slot(vm: &mut Vm, object: HeapPtr32) -> Option<u32> {
    let atom = vm.roots.atoms.intern_internal(ARGUMENTS_TAG_KEY);
    let shape = unsafe { (*(vm.heap.ptr_to_raw(object) as *const ibex_heap::ObjectCell)).header.extra };
    vm.shapes.lookup(shape, atom).map(|desc| desc.slot)
}

/// The slot of the shared property, or the value that the parameter has for itself.
enum Place {
    Shared(u32),
    Own(Value),
}

fn place(vm: &mut Vm, object: HeapPtr32, tag: u32, index: usize) -> Place {
    let state = crate::object::read_own_slot(vm, object, tag);
    let count = match state.as_f64() {
        Some(count) => count,
        None => {
            let own = state.as_ptr().unwrap();
            if crate::array::array_has(vm, own, index + 1) {
                return Place::Own(crate::array::array_get(vm, own, index + 1));
            }
            crate::array::array_get(vm, own, 0).as_f64().unwrap()
        }
    };
    if index as f64 >= count {
        return Place::Own(Value::UNDEFINED);
    }
    let atom = vm.roots.atoms.intern(&index.to_string());
    let shape = unsafe { (*(vm.heap.ptr_to_raw(object) as *const ibex_heap::ObjectCell)).header.extra };
    vm.shapes.lookup(shape, atom).map_or(Place::Own(Value::UNDEFINED), |desc| Place::Shared(desc.slot))
}

fn keep(vm: &mut Vm, object: HeapPtr32, tag: u32, index: usize, value: Value) -> Result<(), Value> {
    let mut scope = vm.root_scope();
    let object = scope.root(Value::from_object(object));
    let value = scope.root(value);
    let state = crate::object::read_own_slot(scope.vm_ref(), scope.get_ptr(object), tag);
    let result = (|| {
        let own = if state.is_object() {
            scope.root(state)
        } else {
            let own = crate::array::alloc_array(scope.vm(), index + 2, ibex_heap::ElementsKind::HoleyValues)?;
            let own = scope.root(Value::from_object(own));
            let array = scope.get_ptr(own);
            crate::array::array_set(scope.vm(), array, 0, state)?;
            let (target, array) = (scope.get_ptr(object), scope.get(own));
            crate::object::write_own_slot(scope.vm(), target, tag, array)?;
            own
        };
        let (array, value) = (scope.get_ptr(own), scope.get(value));
        crate::array::array_set(scope.vm(), array, index + 1, value)
    })();
    result.map(|_| ()).map_err(|_| scope.vm().make_range_error("Out of memory"))
}

fn operands(vm: &mut Vm, args: &[Value]) -> Option<(HeapPtr32, u32, usize)> {
    let object = args.first()?.as_ptr().filter(|_| args[0].is_object())?;
    let header = unsafe { *(vm.heap.ptr_to_raw(object) as *const CellHeader) };
    if header.kind() != Some(CellKind::Object) {
        return None;
    }
    let index = args.get(1)?.as_f64().filter(|n| *n >= 0.0 && *n < 65536.0)? as usize;
    Some((object, tag_slot(vm, object)?, index))
}

pub(super) fn parameter(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let Some((object, tag, index)) = operands(vm, args) else { return Ok(Value::UNDEFINED) };
    Ok(match place(vm, object, tag, index) {
        Place::Shared(slot) => crate::object::read_own_slot(vm, object, slot),
        Place::Own(value) => value,
    })
}

pub(super) fn set_parameter(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let Some((object, tag, index)) = operands(vm, args) else { return Ok(Value::UNDEFINED) };
    let value = args.get(2).copied().unwrap_or(Value::UNDEFINED);
    match place(vm, object, tag, index) {
        Place::Shared(slot) => crate::object::write_own_slot(vm, object, slot, value)
            .map_err(|_| vm.make_range_error("Out of memory"))?,
        Place::Own(_) => keep(vm, object, tag, index, value)?,
    }
    Ok(Value::UNDEFINED)
}

/// The live `object` after preparing it for the deletion of `atom`.
#[inline]
pub(crate) fn before_delete(vm: &mut Vm, object: Value, atom: u32) -> Value {
    let ptr = object.as_ptr().unwrap();
    let header = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if header.kind() != Some(CellKind::Object)
        || header.flags() & ibex_heap::FLAG_OBJ_NON_CONFIG == 0
        || !vm.shapes.lookup(header.extra, atom).is_some_and(|d| d.attrs & crate::shape::PROP_CONFIGURABLE != 0)
    {
        return object;
    }
    let mut scope = vm.root_scope();
    let object = scope.root(object);
    let ptr = scope.get_ptr(object);
    let _ = split_off(scope.vm(), ptr, Some(atom), None);
    scope.get(object)
}

/// Call this before the property `atom` of an object (or every property, without one) is deleted or
/// stops being a writable data property. `value` is what a definition assigns at the same time.
pub(crate) fn split_off(
    vm: &mut Vm, object: HeapPtr32, atom: Option<u32>, value: Option<Value>,
) -> Result<(), Value> {
    let header = unsafe { *(vm.heap.ptr_to_raw(object) as *const CellHeader) };
    if header.kind() != Some(CellKind::Object) || header.flags() & ibex_heap::FLAG_OBJ_NON_CONFIG == 0 {
        return Ok(());
    }
    let Some(tag) = tag_slot(vm, object) else { return Ok(()) };
    let state = crate::object::read_own_slot(vm, object, tag);
    let count = match state.as_ptr().filter(|_| state.is_object()) {
        Some(own) => crate::array::array_get(vm, own, 0).as_f64(),
        None => state.as_f64(),
    };
    let Some(count) = count.map(|n| n as usize) else { return Ok(()) };
    let indices = match atom {
        None => 0..count,
        Some(atom) => match crate::descriptor::parse_array_index_str(vm.roots.atoms.get_str(atom)) {
            Some(i) if (i as usize) < count => i as usize..i as usize + 1,
            _ => return Ok(()),
        },
    };
    let mut scope = vm.root_scope();
    let object = scope.root(Value::from_object(object));
    let value = value.map(|value| scope.root(value));
    for index in indices {
        let target = scope.get_ptr(object);
        if let Place::Shared(slot) = place(scope.vm(), target, tag, index) {
            let current = match value {
                Some(value) => scope.get(value),
                None => crate::object::read_own_slot(scope.vm_ref(), target, slot),
            };
            keep(scope.vm(), target, tag, index, current)?;
        }
    }
    Ok(())
}
