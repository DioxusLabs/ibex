//! Functions declared in a block of non-strict code have two bindings: one in the block, and a
//! `var` of the enclosing function that receives the value when the declaration is evaluated
//! (ECMA-262 §B.3.2). Oxc gives both the same symbol, so a closure made in one turn of a loop
//! would see the function of a later turn.

use oxc_ast::AstKind;
use oxc_ast::ast::Function;
use oxc_semantic::{
    AstNodes, NodeId, Reference, ReferenceFlags, ScopeId, Scoping, SymbolFlags, SymbolId,
};

use crate::pool::{FxHashMap, FxHashSet};

struct BlockFunction {
    symbol: SymbolId,
    block: ScopeId,
    owner: ScopeId,
    declarations: Vec<NodeId>,
}

fn block_functions(scoping: &Scoping, nodes: &AstNodes<'_>) -> Vec<BlockFunction> {
    let mut found: Vec<BlockFunction> = Vec::new();
    let mut index = FxHashMap::default();
    for node in nodes.iter() {
        if let AstKind::Function(f) = node.kind()
            && f.is_declaration()
            && f.body.is_some()
            && !f.r#async
            && !f.generator
            && let Some(symbol) = f.id.as_ref().and_then(|id| id.symbol_id.get())
            && let Some(block) = f.scope_id.get().and_then(|scope| scoping.scope_parent_id(scope))
            && !scoping.scope_flags(block).is_var()
            && !scoping.scope_flags(block).is_strict_mode()
            && let Some(owner) = scoping.scope_ancestors(block).find(|&s| scoping.scope_flags(s).is_var())
        {
            let i = *index.entry(symbol).or_insert_with(|| {
                found.push(BlockFunction { symbol, block, owner, declarations: Vec::new() });
                found.len() - 1
            });
            found[i].declarations.push(node.id());
        }
    }
    found
}

/// Give each block function its own symbol again. Returns the `var` that its declaration assigns.
pub(crate) fn split_bindings(scoping: &mut Scoping, nodes: &AstNodes<'_>) -> FxHashMap<SymbolId, SymbolId> {
    let mut vars = FxHashMap::default();
    if scoping.root_scope_flags().is_strict_mode() {
        return vars;
    }
    let functions = block_functions(scoping, nodes);
    for f in &functions {
        if scoping.symbol_scope_id(f.symbol) != f.block {
            scoping.move_binding_by_symbol_id(f.owner, f.block, f.symbol);
        }
    }
    for f in &functions {
        let name = scoping.symbol_name(f.symbol).to_owned();
        // Oxc merges a later `var` or function of the same name into the symbol that it moved.
        let own: FxHashSet<NodeId> = f.declarations.iter().copied().collect();
        let merged: Vec<_> = scoping
            .symbol_redeclarations(f.symbol)
            .iter()
            .filter(|d| !own.contains(&d.declaration))
            .map(|d| (d.span, d.flags, d.declaration))
            .collect();
        let outside: Vec<_> = scoping
            .get_resolved_reference_ids(f.symbol)
            .iter()
            .copied()
            .filter(|&r| {
                let scope = scoping.get_reference(r).scope_id();
                scope != f.block && !scoping.scope_is_descendant_of(scope, f.block)
            })
            .collect();
        // The `var` must not conflict with a declaration between the block and the function.
        let conflict = scoping.scope_ancestors(f.block).skip(1).take_while(|&s| s != f.owner).any(|scope| {
            scoping.get_binding(scope, name.as_str().into()).is_some_and(|s| {
                let flags = scoping.symbol_flags(s);
                !(flags.is_catch_variable() && flags.is_function_scoped_declaration())
            })
        });
        let var = if let Some(var) = scoping.get_binding(f.owner, name.as_str().into()) {
            let flags = scoping.symbol_flags(var);
            let parameter = std::iter::once(scoping.symbol_declaration(var))
                .chain(scoping.symbol_declarations(var))
                .any(|node| matches!(nodes.kind(node), AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_)));
            (flags.intersects(SymbolFlags::FunctionScopedVariable | SymbolFlags::Function)
                && !flags.contains(SymbolFlags::FunctionExpression)
                && !parameter)
                .then_some(var)
        } else if !merged.is_empty() || (!conflict && (!outside.is_empty() || f.owner == scoping.root_scope_id())) {
            let (span, flags, node) = merged.first().copied().unwrap_or((
                scoping.symbol_span(f.symbol),
                SymbolFlags::FunctionScopedVariable,
                scoping.get_node_id(f.owner),
            ));
            let var = scoping.create_symbol(span, name.as_str().into(), flags, f.owner, node);
            scoping.add_binding(f.owner, name.as_str().into(), var);
            for &(span, flags, node) in merged.iter().skip(1) {
                scoping.add_symbol_redeclaration(var, flags, node, span);
                scoping.union_symbol_flag(var, flags);
            }
            Some(var)
        } else {
            None
        };
        if !merged.is_empty() {
            let spans: FxHashSet<_> = merged.iter().map(|d| d.0).collect();
            for node in nodes.iter() {
                if let AstKind::BindingIdentifier(id) = node.kind()
                    && id.symbol_id.get() == Some(f.symbol)
                    && spans.contains(&id.span)
                {
                    id.symbol_id.set(var);
                }
            }
            for &(span, ..) in &merged {
                scoping.remove_symbol_declaration(f.symbol, span);
            }
            *scoping.symbol_flags_mut(f.symbol) = SymbolFlags::Function;
        }
        for reference in outside {
            scoping.delete_resolved_reference(f.symbol, reference);
            let old = scoping.get_reference(reference);
            let (node, scope, flags) = (old.node_id(), old.scope_id(), old.flags());
            if let Some(symbol) = scoping.find_binding(scope, name.as_str().into()) {
                scoping.get_reference_mut(reference).set_symbol_id(symbol);
                scoping.add_resolved_reference(symbol, reference);
            } else {
                *scoping.get_reference_mut(reference) = Reference::new(node, scope, flags);
                scoping.add_root_unresolved_reference(name.as_str().into(), reference);
            }
        }
        if let Some(var) = var.filter(|_| !conflict) {
            vars.insert(f.symbol, var);
            for &node in &f.declarations {
                let write = Reference::new_with_symbol_id(node, var, f.block, ReferenceFlags::write());
                let write = scoping.create_reference(write);
                scoping.add_resolved_reference(var, write);
            }
        }
    }
    vars
}

impl<'a> crate::lower::Lower<'_, '_, 'a> {
    /// The declaration of a block function was reached: copy its value to the `var`.
    pub(crate) fn assign_block_function(&mut self, function: &Function<'a>) -> crate::Result<()> {
        let Some(id) = &function.id else { return Ok(()) };
        let Some(symbol) = id.symbol_id.get() else { return Ok(()) };
        let Some(&var) = self.analysis.block_function_vars.get(&symbol) else { return Ok(()) };
        let mark = self.mark();
        let value = self.alloc()?;
        self.load_binding(value, Some(symbol), id.name.as_str())?;
        self.init_binding(Some(var), id.name.as_str(), value)?;
        self.release(mark);
        Ok(())
    }
}
