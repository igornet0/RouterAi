//! AST-based Rust analysis via `syn` (P9).

use proc_macro2::Span;
use syn::{
    visit::{self, Visit},
    Item, Type, UseTree, Visibility,
};

use super::analyze::{ExportInfo, FileAnalysis, FunctionInfo, ImportInfo, StructInfo};
use super::error::CodeError;

pub fn analyze_rust_ast(
    source: &str,
    path: &str,
    with_complexity: bool,
) -> Result<FileAnalysis, CodeError> {
    let file = syn::parse_file(source)
        .map_err(|e| CodeError::InvalidArgument(format!("parse {path}: {e}")))?;
    let mut fa = FileAnalysis {
        path: path.to_string(),
        language: "rust".to_string(),
        functions: Vec::new(),
        structs: Vec::new(),
        imports: Vec::new(),
        public_exports: Vec::new(),
    };
    for item in &file.items {
        process_item(item, &mut fa, with_complexity);
    }
    Ok(fa)
}

fn process_item(item: &Item, fa: &mut FileAnalysis, with_complexity: bool) {
    match item {
        Item::Fn(f) => {
            let name = f.sig.ident.to_string();
            let start = f.sig.ident.span().start();
            let end = f.block.brace_token.span.close().end();
            let loc = (end.line as u64).saturating_sub(start.line as u64) + 1;
            let complexity = if with_complexity {
                Some(count_branches(&f.block))
            } else {
                None
            };
            fa.functions.push(FunctionInfo {
                name: name.clone(),
                line: start.line as u64,
                loc,
                complexity,
            });
            if is_public(&f.vis) {
                fa.public_exports.push(ExportInfo {
                    kind: "fn".to_string(),
                    name,
                });
            }
        }
        Item::Struct(s) => {
            let name = s.ident.to_string();
            let line = s.ident.span().start().line as u64;
            fa.structs.push(StructInfo {
                name: name.clone(),
                line,
                public: is_public(&s.vis),
            });
            if is_public(&s.vis) {
                fa.public_exports.push(ExportInfo {
                    kind: "struct".to_string(),
                    name,
                });
            }
        }
        Item::Use(u) => {
            let line = u.use_token.span.start().line as u64;
            fa.imports.push(ImportInfo {
                path: use_tree_to_string(&u.tree),
                line,
            });
        }
        Item::Mod(m) => {
            if let Some((_, inner)) = &m.content {
                for it in inner {
                    process_item(it, fa, with_complexity);
                }
            }
        }
        Item::Impl(im) => {
            for it in &im.items {
                if let syn::ImplItem::Fn(f) = it {
                    let name = f.sig.ident.to_string();
                    let start = f.sig.ident.span().start();
                    let end = f.block.brace_token.span.close().end();
                    let loc = (end.line as u64).saturating_sub(start.line as u64) + 1;
                    let complexity = if with_complexity {
                        Some(count_branches(&f.block))
                    } else {
                        None
                    };
                    fa.functions.push(FunctionInfo {
                        name: name.clone(),
                        line: start.line as u64,
                        loc,
                        complexity,
                    });
                    if is_public(&f.vis) {
                        fa.public_exports.push(ExportInfo {
                            kind: "fn".to_string(),
                            name,
                        });
                    }
                }
            }
        }
        _ => {}
    }
}

fn is_public(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

struct ComplexityCounter {
    count: u64,
}

impl<'ast> Visit<'ast> for ComplexityCounter {
    fn visit_expr_if(&mut self, n: &'ast syn::ExprIf) {
        self.count += 1;
        visit::visit_expr_if(self, n);
    }
    fn visit_expr_for_loop(&mut self, n: &'ast syn::ExprForLoop) {
        self.count += 1;
        visit::visit_expr_for_loop(self, n);
    }
    fn visit_expr_while(&mut self, n: &'ast syn::ExprWhile) {
        self.count += 1;
        visit::visit_expr_while(self, n);
    }
    fn visit_expr_match(&mut self, n: &'ast syn::ExprMatch) {
        self.count += 1;
        visit::visit_expr_match(self, n);
    }
}

fn count_branches(block: &syn::Block) -> u64 {
    let mut v = ComplexityCounter { count: 1 };
    v.visit_block(block);
    v.count
}

fn use_tree_to_string(tree: &UseTree) -> String {
    fn render(t: &UseTree) -> String {
        match t {
            UseTree::Path(p) => format!("{}::{}", p.ident, render(&p.tree)),
            UseTree::Name(n) => n.ident.to_string(),
            UseTree::Rename(r) => format!("{} as {}", r.ident, r.rename),
            UseTree::Glob(_) => "*".to_string(),
            UseTree::Group(g) => {
                let parts: Vec<String> = g.items.iter().map(render).collect();
                format!("{{{}}}", parts.join(", "))
            }
        }
    }
    render(tree)
}

#[allow(dead_code)]
fn _type_ident(ty: &Type) -> Option<proc_macro2::Ident> {
    match ty {
        Type::Path(tp) => tp.path.segments.last().map(|s| s.ident.clone()),
        Type::Reference(r) => _type_ident(&r.elem),
        _ => None,
    }
}

#[allow(dead_code)]
fn _span_line(span: Span) -> u64 {
    span.start().line as u64
}
