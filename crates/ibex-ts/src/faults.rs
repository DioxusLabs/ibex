//! Small breaks in the modules a model imports, for `ibex3c --ibx --model … --faults`.
//!
//! @ref LLP 0020.031#32-breaks — which breaks are made and where

use std::collections::BTreeMap;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BinaryExpression, BinaryOperator, CallExpression, Expression, Function, LogicalExpression,
    NumericLiteral, Statement, TSTypeAnnotation, TSTypeParameterInstantiation, UnaryExpression,
    UnaryOperator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::scope::ScopeFlags;

use crate::module_link::LinkedSource;
use crate::module_scope::{strip_ibxm_prefix, unmangle_ibxm_in_text};

/// One edit to [`LinkedSource::combined`].
#[derive(Clone, Debug)]
pub struct Fault {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub function: String,
    /// The change in the author's own names, such as `<` to `<=`.
    pub from: String,
    pub to: String,
    start: usize,
    end: usize,
    text: String,
}

impl Fault {
    pub fn apply(&self, linked: &LinkedSource) -> LinkedSource {
        let mut broken = linked.clone();
        broken.combined.replace_range(self.start..self.end, &self.text);
        broken
    }
}

/// Every break worth making, in source order. `ran` says for each marked statement whether it ran;
/// statements that did not run, or are not in `ran`, are left alone.
pub fn find_faults(linked: &LinkedSource, ran: &BTreeMap<u32, bool>) -> Vec<Fault> {
    let allocator = Allocator::default();
    let program = Parser::new(&allocator, &linked.combined, SourceType::ts().with_module(true)).parse().program;
    let mut finder = Finder { linked, ran, reached: false, function: String::new(), out: Vec::new() };
    finder.visit_program(&program);
    finder.out
}

struct Finder<'s> {
    linked: &'s LinkedSource,
    ran: &'s BTreeMap<u32, bool>,
    reached: bool,
    function: String,
    out: Vec<Fault>,
}

impl Finder<'_> {
    fn add(&mut self, start: u32, end: u32, to: &str) {
        if !self.reached {
            return;
        }
        let Some((file, line, column)) = self.linked.locate_in_direct_import(start) else {
            return;
        };
        let (start, end) = (start as usize, end as usize);
        let from = &self.linked.combined[start..end];
        // Keep the line count, so messages about the rest of the file stay right.
        let text = format!("{to}{}", "\n".repeat(from.matches('\n').count()));
        self.out.push(Fault {
            file: file.to_owned(),
            line,
            column,
            function: self.function.clone(),
            from: unmangle_ibxm_in_text(from),
            to: to.to_owned(),
            start,
            end,
            text,
        });
    }

    fn swap_operator(&mut self, left_end: u32, right_start: u32, from: &str, to: &str) {
        let between = &self.linked.combined[left_end as usize..right_start as usize];
        if let Some(at) = between.find(from) {
            let start = left_end + at as u32;
            self.add(start, start + from.len() as u32, to);
        }
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &f.id {
            self.function = strip_ibxm_prefix(id.name.as_str()).to_owned();
        }
        walk::walk_function(self, f, flags);
    }

    fn visit_statement(&mut self, s: &Statement<'a>) {
        let outer = self.reached;
        if let Some(&ran) = self.ran.get(&s.span().start) {
            self.reached = ran;
        }
        if let Statement::ExpressionStatement(e) = s
            && matches!(e.expression, Expression::AssignmentExpression(_))
        {
            self.add(e.span.start, e.span.end, ";");
        }
        walk::walk_statement(self, s);
        self.reached = outer;
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        let contract = c.callee.get_identifier_reference().is_some_and(|id| {
            matches!(
                id.name.as_str(),
                "certify" | "requires" | "ensures" | "invariant" | "decreases" | "assert" | "maxOut" | "fail"
            )
        });
        if !contract {
            walk::walk_call_expression(self, c);
        }
    }

    fn visit_binary_expression(&mut self, b: &BinaryExpression<'a>) {
        let to = match b.operator {
            BinaryOperator::LessThan => "<=",
            BinaryOperator::LessEqualThan => "<",
            BinaryOperator::GreaterThan => ">=",
            BinaryOperator::GreaterEqualThan => ">",
            BinaryOperator::StrictEquality => "!==",
            BinaryOperator::StrictInequality => "===",
            BinaryOperator::Addition => "-",
            BinaryOperator::Subtraction => "+",
            _ => "",
        };
        if !to.is_empty() {
            self.swap_operator(b.left.span().end, b.right.span().start, b.operator.as_str(), to);
        }
        let truncation = matches!(b.operator, BinaryOperator::BitwiseOR | BinaryOperator::ShiftRightZeroFill)
            && matches!(&b.right, Expression::NumericLiteral(n) if n.value == 0.0);
        if truncation {
            self.visit_expression(&b.left);
        } else {
            walk::walk_binary_expression(self, b);
        }
    }

    fn visit_logical_expression(&mut self, l: &LogicalExpression<'a>) {
        let from = l.operator.as_str();
        if from != "??" {
            let to = if from == "&&" { "||" } else { "&&" };
            self.swap_operator(l.left.span().end, l.right.span().start, from, to);
        }
        walk::walk_logical_expression(self, l);
    }

    fn visit_unary_expression(&mut self, u: &UnaryExpression<'a>) {
        let negative = u.operator == UnaryOperator::UnaryNegation
            && matches!(u.argument, Expression::NumericLiteral(_));
        if !negative {
            walk::walk_unary_expression(self, u);
        }
    }

    fn visit_numeric_literal(&mut self, n: &NumericLiteral<'a>) {
        let raw = &self.linked.combined[n.span.start as usize..n.span.end as usize];
        if n.value.fract() == 0.0 && n.value < 4_294_967_295.0 && !raw.contains('.') {
            self.add(n.span.start, n.span.end, &format!("{}", n.value as u64 + 1));
        }
    }

    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _: &TSTypeParameterInstantiation<'a>) {}
}
