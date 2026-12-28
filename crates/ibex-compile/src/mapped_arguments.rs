//! Parameters that share their value with the `arguments` object of a non-strict function
//! (ECMA-262 §10.4.4).
//!
//! @ref LLP 0005.003#mapped-arguments — the object can escape, but its ordinary property reads and
//! writes stay on their usual fast paths. So the parameter goes through the object, not the reverse.

use ibex_bc::Opcode;
use oxc_ast::{AstKind, ast::{BindingPattern, FormalParameter}};
use oxc_semantic::{AstNodes, SymbolId};
use oxc_span::Span;

use crate::{
    Result,
    lower::Lower,
    pool::{FxHashMap, FxHashSet},
    scope::{Analysis, SynthId},
};

const PARAMETER_GET: u16 = 606;
const PARAMETER_SET: u16 = 607;

#[derive(Default)]
pub struct MappedArguments {
    /// The cell of the parameter holds the arguments object, which has the value at this index.
    through_object: FxHashMap<SymbolId, u16>,
    /// Nothing but the function can write to its `arguments`. The parameter has its own cell, and
    /// every write also goes to this index.
    copied: FxHashMap<SymbolId, u16>,
    /// The functions with a parameter in `through_object`.
    pub(crate) functions: FxHashSet<u16>,
}

impl<'a> Analysis<'a> {
    pub(crate) fn map_arguments(&mut self, nodes: &AstNodes<'a>) {
        if self.fns_using_arguments.is_empty() {
            return;
        }
        // Whether anything other than a read of one property happens to `arguments`.
        let mut escapes = FxHashMap::<u16, bool>::default();
        for node in nodes.iter() {
            let AstKind::IdentifierReference(id) = node.kind() else { continue };
            if id.name != "arguments" || self.symbol(id).is_some() {
                continue;
            }
            let user = self.owner(node.scope_id());
            if let Some(&target) = self.fn_arguments_target.get(&user) {
                *escapes.entry(target).or_default() |=
                    user != target || !self.is_readonly_arguments_use(nodes, node.id(), None);
            }
        }
        for (function, escapes) in escapes {
            let Some(params) = self.functions[function as usize].params() else { continue };
            let simple = params.rest.is_none()
                && params.items.iter().all(|p| {
                    p.initializer.is_none() && matches!(p.pattern, BindingPattern::BindingIdentifier(_))
                });
            // The last of several parameters with one name gets the value.
            let symbols: FxHashMap<_, _> = params
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, p)| match &p.pattern {
                    BindingPattern::BindingIdentifier(id) => Some((id.symbol_id.get()?, i as u16)),
                    _ => None,
                })
                .collect();
            if !simple || symbols.is_empty() || self.strict_function(function) {
                continue;
            }
            let written = |symbol| {
                !self.writes[&symbol].is_empty() || !self.scoping.symbol_redeclarations(symbol).is_empty()
            };
            // A nested function cannot reach the array that `copied` writes to.
            let through_object = escapes
                || self.resumable.contains_key(&function)
                || self.functions[function as usize].wide_params()
                || symbols.keys().any(|&symbol| {
                    self.scoping.get_resolved_references(symbol).any(|r| {
                        r.is_write() && self.owner(r.scope_id()) != function
                    })
                });
            let used = |symbol| through_object && !self.all_refs[&symbol].is_empty();
            let mapped = symbols
                .into_iter()
                .filter(|&(symbol, _)| written(symbol) || used(symbol))
                .collect::<Vec<_>>();
            for (symbol, index) in mapped {
                // No register, constant or type fact may stand for the value.
                self.captured.insert(symbol);
                self.writes.get_mut(&symbol).unwrap().push(Span::default());
                if through_object {
                    self.mapped_arguments.functions.insert(function);
                    self.mapped_arguments.through_object.insert(symbol, index);
                } else {
                    self.mapped_arguments.copied.insert(symbol, index);
                }
            }
        }
    }
}

impl Lower<'_, '_, '_> {
    /// Fill the cell of a parameter on entry. The arguments object already has the value.
    pub(crate) fn bind_mapped_parameter(&mut self, param: &FormalParameter<'_>, value: u8) -> Result<bool> {
        let BindingPattern::BindingIdentifier(id) = &param.pattern else { return Ok(false) };
        let Some(symbol) = id.symbol_id.get() else { return Ok(false) };
        let maps = &self.analysis.mapped_arguments;
        let through_object = maps.through_object.contains_key(&symbol);
        if !through_object && !maps.copied.contains_key(&symbol) {
            return Ok(false);
        }
        let mark = self.mark();
        let content = if through_object {
            let object = self.alloc()?;
            self.load_synth(object, SynthId::FnArguments(self.id))?;
            object
        } else {
            value
        };
        let cell = self.load_cell_or_spilled(symbol)?;
        self.emit_cell_store(cell, content, self.is_array_boxed(symbol))?;
        self.release(mark);
        Ok(true)
    }

    pub(crate) fn load_mapped_parameter(&mut self, dst: u8, symbol: SymbolId) -> Result<bool> {
        let Some(&index) = self.analysis.mapped_arguments.through_object.get(&symbol) else {
            return Ok(false);
        };
        let mark = self.mark();
        let (object, at) = self.mapped_slot(symbol, index)?;
        self.call_builtin(dst, PARAMETER_GET, &[object, at])?;
        self.release(mark);
        Ok(true)
    }

    /// Returns whether the parameter has no cell of its own to write to.
    pub(crate) fn store_mapped_parameter(&mut self, symbol: SymbolId, value: u8) -> Result<bool> {
        let mark = self.mark();
        if let Some(&index) = self.analysis.mapped_arguments.through_object.get(&symbol) {
            let (object, at) = self.mapped_slot(symbol, index)?;
            let ignored = self.alloc()?;
            self.call_builtin(ignored, PARAMETER_SET, &[object, at, value])?;
            self.release(mark);
            return Ok(true);
        }
        if let Some(&index) = self.analysis.mapped_arguments.copied.get(&symbol) {
            let object = self.alloc()?;
            let count = self.alloc()?;
            let at = self.alloc()?;
            self.load_synth(object, SynthId::FnArguments(self.id))?;
            self.emit(Opcode::GetLength, &[count, object]);
            self.number(at, index.into())?;
            let put = self.ir.label();
            let done = self.ir.label();
            self.ir.branch(Opcode::JLess, &[at, count], put);
            self.ir.jump(done);
            self.ir.bind(put);
            self.emit(Opcode::PutByVal, &[object, at, value]);
            self.ir.bind(done);
            self.release(mark);
        }
        Ok(false)
    }

    fn mapped_slot(&mut self, symbol: SymbolId, index: u16) -> Result<(u8, u8)> {
        let object = self.alloc()?;
        let at = self.alloc()?;
        let cell = self.load_cell_or_spilled(symbol)?;
        self.emit_cell_load(object, cell, self.is_array_boxed(symbol))?;
        self.number(at, index.into())?;
        Ok((object, at))
    }
}
