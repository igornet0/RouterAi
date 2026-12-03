//! AST-based Rust symbol extraction via `syn` (P9).

use proc_macro2::{Ident, Span};
use syn::{Item, Visibility};

use super::error::SearchError;
use super::symbols::Symbol;

pub fn extract_rust_symbols(source: &str, path: &str) -> Result<Vec<Symbol>, SearchError> {
    let file = syn::parse_file(source)
        .map_err(|e| SearchError::InvalidArgument(format!("parse {path}: {e}")))?;
    let mut out = Vec::new();
    collect_items(&file.items, path, &mut out);
    Ok(out)
}

fn collect_items(items: &[Item], path: &str, out: &mut Vec<Symbol>) {
    for item in items {
        match item {
            Item::Fn(f) => {
                push_named(
                    out,
                    path,
                    &f.sig.ident,
                    f.sig.ident.span(),
                    "fn",
                    Some(&f.vis),
                );
            }
            Item::Struct(s) => {
                push_named(out, path, &s.ident, s.ident.span(), "struct", Some(&s.vis));
            }
            Item::Enum(e) => {
                push_named(out, path, &e.ident, e.ident.span(), "enum", Some(&e.vis));
            }
            Item::Trait(t) => {
                push_named(out, path, &t.ident, t.ident.span(), "trait", Some(&t.vis));
            }
            Item::Type(t) => {
                push_named(out, path, &t.ident, t.ident.span(), "type", Some(&t.vis));
            }
            Item::Const(c) => {
                push_named(out, path, &c.ident, c.ident.span(), "const", Some(&c.vis));
            }
            Item::Mod(m) => {
                push_named(out, path, &m.ident, m.ident.span(), "mod", Some(&m.vis));
                if let Some((_, inner)) = &m.content {
                    collect_items(inner, path, out);
                }
            }
            Item::Impl(im) => {
                if let Some((ident, span)) = impl_target(&im.self_ty) {
                    push_named(out, path, &ident, span, "impl", None);
                }
                for it in &im.items {
                    if let syn::ImplItem::Fn(f) = it {
                        push_named(
                            out,
                            path,
                            &f.sig.ident,
                            f.sig.ident.span(),
                            "fn",
                            Some(&f.vis),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn impl_target(ty: &syn::Type) -> Option<(Ident, Span)> {
    match ty {
        syn::Type::Path(tp) => tp
            .path
            .segments
            .last()
            .map(|seg| (seg.ident.clone(), seg.ident.span())),
        syn::Type::Reference(r) => impl_target(&r.elem),
        _ => None,
    }
}

fn push_named(
    out: &mut Vec<Symbol>,
    path: &str,
    ident: &Ident,
    span: Span,
    kind: &str,
    vis: Option<&Visibility>,
) {
    let Some((line, column)) = span_pos(span) else {
        return;
    };
    out.push(Symbol {
        path: path.to_string(),
        line,
        column,
        kind: kind.to_string(),
        name: ident.to_string(),
        visibility: vis.and_then(vis_string),
    });
}

fn span_pos(span: Span) -> Option<(u64, u64)> {
    let lc = span.start();
    if lc.line == 0 {
        return None;
    }
    Some((lc.line as u64, (lc.column + 1) as u64))
}

fn vis_string(vis: &Visibility) -> Option<String> {
    match vis {
        Visibility::Public(_) | Visibility::Restricted(_) => Some("public".to_string()),
        Visibility::Inherited => None,
    }
}
