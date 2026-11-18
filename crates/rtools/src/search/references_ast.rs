//! AST-based Rust reference classification via `syn` (P9b).
//!
//! Scope: identifier-only symbols (e.g. `foo`, `Foo`). Not a full name
//! resolver — but tighter than regex: string literals and substrings are
//! skipped naturally, and each hit is classified by its syntactic context.

use proc_macro2::{Ident, Span};
use syn::{
    visit::{self, Visit},
    Expr, ExprPath, ItemFn, ItemImpl, Type, TypePath, UseTree,
};

use super::error::SearchError;
use super::references::Reference;

pub fn extract_rust_references(
    source: &str,
    path: &str,
    symbol: &str,
) -> Result<Vec<Reference>, SearchError> {
    let file = syn::parse_file(source)
        .map_err(|e| SearchError::InvalidArgument(format!("parse {path}: {e}")))?;
    let lines: Vec<&str> = source.lines().collect();
    let mut visitor = RefVisitor {
        symbol,
        path,
        lines: &lines,
        refs: Vec::new(),
    };
    visitor.visit_file(&file);
    Ok(visitor.refs)
}

struct RefVisitor<'a> {
    symbol: &'a str,
    path: &'a str,
    lines: &'a [&'a str],
    refs: Vec<Reference>,
}

impl<'a> RefVisitor<'a> {
    fn emit(&mut self, ident: &Ident, kind: &str) {
        let Some((line, column)) = span_pos(ident.span()) else {
            return;
        };
        let content = self
            .lines
            .get((line as usize).saturating_sub(1))
            .copied()
            .unwrap_or("")
            .to_string();
        self.refs.push(Reference {
            path: self.path.to_string(),
            line,
            column,
            kind: kind.to_string(),
            content,
        });
    }
}

impl<'ast> Visit<'ast> for RefVisitor<'_> {
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let Expr::Path(ep) = &*node.func {
            let n = ep.path.segments.len();
            for (i, seg) in ep.path.segments.iter().enumerate() {
                if seg.ident == self.symbol {
                    let kind = if i + 1 == n { "call" } else { "other" };
                    self.emit(&seg.ident, kind);
                }
            }
            for arg in &node.args {
                self.visit_expr(arg);
            }
            return;
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast ExprPath) {
        for seg in &node.path.segments {
            if seg.ident == self.symbol {
                self.emit(&seg.ident, "other");
            }
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_type_path(&mut self, node: &'ast TypePath) {
        for seg in &node.path.segments {
            if seg.ident == self.symbol {
                self.emit(&seg.ident, "other");
            }
        }
        visit::visit_type_path(self, node);
    }

    fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
        if node.ident == self.symbol {
            self.emit(&node.ident, "other");
        }
        visit::visit_pat_ident(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        if node.sig.ident == self.symbol {
            self.emit(&node.sig.ident, "other");
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        if let Some((_, trait_path, _)) = &node.trait_ {
            for seg in &trait_path.segments {
                if seg.ident == self.symbol {
                    self.emit(&seg.ident, "impl");
                }
            }
        }
        if let Type::Path(tp) = &*node.self_ty {
            if let Some(seg) = tp.path.segments.last() {
                if seg.ident == self.symbol {
                    self.emit(&seg.ident, "impl");
                }
            }
        }
        for item in &node.items {
            self.visit_impl_item(item);
        }
    }

    fn visit_use_tree(&mut self, node: &'ast UseTree) {
        match node {
            UseTree::Name(n) => {
                if n.ident == self.symbol {
                    self.emit(&n.ident, "use");
                }
            }
            UseTree::Path(p) => {
                if p.ident == self.symbol {
                    self.emit(&p.ident, "use");
                }
                self.visit_use_tree(&p.tree);
            }
            UseTree::Rename(r) => {
                if r.ident == self.symbol {
                    self.emit(&r.ident, "use");
                }
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.visit_use_tree(item);
                }
            }
            UseTree::Glob(_) => {}
        }
    }
}

fn span_pos(span: Span) -> Option<(u64, u64)> {
    let lc = span.start();
    if lc.line == 0 {
        return None;
    }
    Some((lc.line as u64, (lc.column + 1) as u64))
}
