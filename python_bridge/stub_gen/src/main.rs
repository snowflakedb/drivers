//! Generate `sf_core_python.pyi` by parsing `lib.rs` with `syn`.
//!
//! Inspects `#[pyfunction]`-annotated functions and maps Rust types to Python
//! type annotations. Zero runtime dependencies beyond `syn` and `std`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use syn::{
    Expr, ExprCall, ExprMethodCall, FnArg, Ident, ItemFn, Pat, ReturnType, Token, Type, TypePath,
    TypeReference, TypeSlice, TypeTuple,
};

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../python/src/snowflake/connector/_core")
        });

    let src_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src");
    let source_files = [
        "lib.rs",
        "logging.rs",
        "proto.rs",
        "config.rs",
        "token_cache.rs",
    ];

    let mut stub = String::from(
        "\"\"\"Type stubs for the sf_core_python native extension (auto-generated).\"\"\"\n\n",
    );

    for filename in source_files {
        let path = src_dir.join(filename);
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let file = syn::parse_file(&source)
            .unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display()));
        for item in &file.items {
            let syn::Item::Fn(func) = item else { continue };
            if !has_pyfunction_attr(func) {
                continue;
            }
            write_stub_function(&mut stub, func);
        }
    }

    fs::create_dir_all(&out_dir).unwrap();
    let dest = out_dir.join("sf_core_python.pyi");
    fs::write(&dest, &stub).unwrap_or_else(|e| panic!("cannot write {}: {e}", dest.display()));
    println!("wrote {dest}", dest = dest.display());
}

fn has_pyfunction_attr(func: &ItemFn) -> bool {
    func.attrs.iter().any(|a| a.path().is_ident("pyfunction"))
}

fn write_stub_function(out: &mut String, func: &ItemFn) {
    let name = &func.sig.ident;

    // Collect doc comments for the docstring.
    let docs: Vec<String> = func
        .attrs
        .iter()
        .filter_map(|a| {
            if !a.path().is_ident("doc") {
                return None;
            }
            if let syn::Meta::NameValue(nv) = &a.meta
                && let syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) = &nv.value
            {
                return Some(s.value());
            }
            None
        })
        .collect();

    let defaults = extract_pyo3_defaults(func);

    // Gather parameters, skipping `py: Python` / `_py: Python`.
    let params: Vec<String> = func
        .sig
        .inputs
        .iter()
        .filter_map(|arg| {
            let FnArg::Typed(pat_type) = arg else {
                return None;
            };
            let param_name = match pat_type.pat.as_ref() {
                Pat::Ident(pi) => pi.ident.to_string(),
                _ => return None,
            };
            // Skip the Python GIL token parameter.
            if is_python_token(&pat_type.ty) {
                return None;
            }
            let py_type = rust_type_to_python(&pat_type.ty);
            match defaults.get(&param_name) {
                Some(default) => Some(format!("{param_name}: {py_type} = {default}")),
                None => Some(format!("{param_name}: {py_type}")),
            }
        })
        .collect();

    let is_async = func.sig.asyncness.is_some() || returns_future_into_py(func);
    let ret = match &func.sig.output {
        ReturnType::Default => "None".to_string(),
        ReturnType::Type(_, ty) => rust_type_to_python(ty),
    };

    let kw = if is_async { "async def" } else { "def" };
    let _ = writeln!(out, "{kw} {name}({}) -> {ret}:", params.join(", "));

    if !docs.is_empty() {
        out.push_str("    \"\"\"");
        for (i, line) in docs.iter().enumerate() {
            let trimmed = line.strip_prefix(' ').unwrap_or(line);
            if i == 0 && !trimmed.is_empty() {
                out.push_str(trimmed);
                out.push('\n');
            } else if trimmed.is_empty() {
                out.push('\n');
            } else {
                let _ = writeln!(out, "    {trimmed}");
            }
        }
        out.push_str("    \"\"\"\n");
    }
    out.push_str("    ...\n\n");
}

fn is_python_token(ty: &Type) -> bool {
    match ty {
        Type::Path(tp) => {
            let seg = tp.path.segments.last().map(|s| s.ident.to_string());
            seg.as_deref() == Some("Python")
        }
        Type::Reference(TypeReference { elem, .. }) => is_python_token(elem),
        _ => false,
    }
}

/// Async pyfunctions hand a Rust future to Python via `future_into_py`.
fn returns_future_into_py(func: &ItemFn) -> bool {
    func.block.stmts.iter().any(|stmt| match stmt {
        syn::Stmt::Expr(expr, _) => expr_returns_future_into_py(expr),
        syn::Stmt::Local(local) => local
            .init
            .as_ref()
            .is_some_and(|init| expr_returns_future_into_py(&init.expr)),
        _ => false,
    })
}

fn expr_returns_future_into_py(expr: &Expr) -> bool {
    if is_future_into_py_call(expr) {
        return true;
    }
    match expr {
        Expr::Return(ret) => ret
            .expr
            .as_ref()
            .map(|e| e.as_ref())
            .is_some_and(expr_returns_future_into_py),
        Expr::If(expr_if) => {
            expr_if.then_branch.stmts.iter().any(|stmt| match stmt {
                syn::Stmt::Expr(expr, _) => expr_returns_future_into_py(expr),
                _ => false,
            }) || expr_if
                .else_branch
                .as_ref()
                .is_some_and(|(_, expr)| expr_returns_future_into_py(expr))
        }
        _ => false,
    }
}

fn is_future_into_py_call(expr: &Expr) -> bool {
    match expr {
        Expr::Call(ExprCall { func, .. }) => {
            let Expr::Path(path) = func.as_ref() else {
                return false;
            };
            path.path
                .segments
                .last()
                .is_some_and(|s| s.ident == "future_into_py")
        }
        Expr::MethodCall(ExprMethodCall { method, .. }) => method == "future_into_py",
        _ => false,
    }
}

fn rust_type_to_python(ty: &Type) -> String {
    match ty {
        Type::Path(tp) => path_to_python(tp),
        Type::Reference(TypeReference { elem, .. }) => rust_type_to_python(elem),
        Type::Slice(TypeSlice { elem, .. }) => {
            if is_u8(elem) {
                "bytes".to_string()
            } else {
                format!("list[{}]", rust_type_to_python(elem))
            }
        }
        Type::Tuple(TypeTuple { elems, .. }) => {
            if elems.is_empty() {
                "None".to_string()
            } else {
                let inner: Vec<String> = elems.iter().map(rust_type_to_python).collect();
                format!("tuple[{}]", inner.join(", "))
            }
        }
        _ => "object".to_string(),
    }
}

fn path_to_python(tp: &TypePath) -> String {
    let seg = tp.path.segments.last().unwrap();
    let ident = seg.ident.to_string();
    match ident.as_str() {
        "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "usize" | "isize" => {
            "int".to_string()
        }
        "f32" | "f64" => "float".to_string(),
        "bool" => "bool".to_string(),
        "str" | "String" => "str".to_string(),
        "PyBytes" | "Bytes" => "bytes".to_string(),
        "PyAny" => "object".to_string(),
        "Vec" => {
            if let Some(inner) = extract_generic_arg(seg) {
                let inner_py = rust_type_to_python(&inner);
                if inner_py == "int" {
                    // Vec<u8> → bytes
                    return "bytes".to_string();
                }
                format!("list[{inner_py}]")
            } else {
                "list[object]".to_string()
            }
        }
        "Option" => {
            if let Some(inner) = extract_generic_arg(seg) {
                let inner_py = rust_type_to_python(&inner);
                format!("{inner_py} | None")
            } else {
                "object | None".to_string()
            }
        }
        "PyResult" => {
            if let Some(inner) = extract_generic_arg(seg) {
                rust_type_to_python(&inner)
            } else {
                "object".to_string()
            }
        }
        "Py" => {
            // Py<PyAny> → object, Py<PyBytes> → bytes
            if let Some(inner) = extract_generic_arg(seg) {
                rust_type_to_python(&inner)
            } else {
                "object".to_string()
            }
        }
        "Bound" => {
            // Bound<'_, PyBytes> → bytes
            if let Some(inner) = extract_last_generic_arg(seg) {
                rust_type_to_python(&inner)
            } else {
                "object".to_string()
            }
        }
        _ => "object".to_string(),
    }
}

fn extract_generic_arg(seg: &syn::PathSegment) -> Option<Type> {
    if let syn::PathArguments::AngleBracketed(ab) = &seg.arguments {
        for arg in &ab.args {
            if let syn::GenericArgument::Type(t) = arg {
                return Some(t.clone());
            }
        }
    }
    None
}

fn is_u8(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Path(tp) if tp.path.segments.last().is_some_and(|s| s.ident == "u8")
    )
}

fn extract_last_generic_arg(seg: &syn::PathSegment) -> Option<Type> {
    if let syn::PathArguments::AngleBracketed(ab) = &seg.arguments {
        for arg in ab.args.iter().rev() {
            if let syn::GenericArgument::Type(t) = arg {
                return Some(t.clone());
            }
        }
    }
    None
}

fn extract_pyo3_defaults(func: &ItemFn) -> HashMap<String, String> {
    let mut defaults = HashMap::new();
    for attr in &func.attrs {
        if !attr.path().is_ident("pyo3") {
            continue;
        }
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("signature") {
                let value = meta.value()?;
                let content;
                syn::parenthesized!(content in value);
                while !content.is_empty() {
                    if content.peek(Token![/]) {
                        let _: Token![/] = content.parse()?;
                    } else if content.peek(Token![*]) {
                        let _: Token![*] = content.parse()?;
                        if content.peek(Token![*]) {
                            let _: Token![*] = content.parse()?;
                        }
                        if content.peek(Ident) {
                            let _: Ident = content.parse()?;
                        }
                    } else {
                        let ident: Ident = content.parse()?;
                        if content.peek(Token![=]) {
                            let _: Token![=] = content.parse()?;
                            let expr: Expr = content.parse()?;
                            defaults.insert(ident.to_string(), rust_default_to_python(&expr));
                        }
                    }
                    if content.peek(Token![,]) {
                        let _: Token![,] = content.parse()?;
                    }
                }
                return Ok(());
            }
            if meta.input.peek(Token![=]) {
                let value = meta.value()?;
                let _: Expr = value.parse()?;
            } else if meta.input.peek(syn::token::Paren) {
                meta.parse_nested_meta(|_| Ok(()))?;
            }
            Ok(())
        });
    }
    defaults
}

fn rust_default_to_python(expr: &Expr) -> String {
    match expr {
        Expr::Path(ep) if ep.path.is_ident("None") => "None".to_string(),
        Expr::Lit(syn::ExprLit { lit, .. }) => match lit {
            syn::Lit::Bool(b) => if b.value { "True" } else { "False" }.to_string(),
            syn::Lit::Int(i) => i.base10_digits().to_string(),
            syn::Lit::Float(f) => f.base10_digits().to_string(),
            syn::Lit::Str(s) => format!("{:?}", s.value()),
            _ => "...".to_string(),
        },
        _ => "...".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_defaults_are_emitted_in_stub() {
        let func: ItemFn = syn::parse_quote! {
            #[pyfunction]
            #[pyo3(signature = (a, b = None, c = false, d = 5))]
            fn example(_py: Python, a: &str, b: Option<u64>, c: bool, d: u32) -> bool {
                true
            }
        };
        let mut out = String::new();
        write_stub_function(&mut out, &func);
        assert!(
            out.starts_with(
                "def example(a: str, b: int | None = None, c: bool = False, d: int = 5) -> bool:\n"
            ),
            "unexpected stub:\n{out}"
        );
    }

    #[test]
    fn signature_without_defaults_omits_equals() {
        let func: ItemFn = syn::parse_quote! {
            #[pyfunction]
            #[pyo3(signature = (x, y))]
            fn example(x: Option<&str>, y: bool) -> String {
                String::new()
            }
        };
        let mut out = String::new();
        write_stub_function(&mut out, &func);
        assert!(
            out.starts_with("def example(x: str | None, y: bool) -> str:\n"),
            "unexpected stub:\n{out}"
        );
    }
}
