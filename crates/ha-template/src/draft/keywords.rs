//! Check the named arguments that stock would emit in a Python call.

use minijinja::machinery::ast::CallArg;
use std::collections::HashSet;

use super::DraftValidationError;

pub(super) fn check(
    args: &[CallArg<'_>],
    implicit_name: Option<&'static str>,
    definitely_emitted: impl FnOnce() -> bool,
) -> Result<(), DraftValidationError> {
    let names = args
        .iter()
        .filter_map(|arg| match arg {
            CallArg::Kwarg(name, _) => Some(*name),
            _ => None,
        })
        .chain(implicit_name);
    // Jinja's signature generator writes all keywords as one mapping if it
    // sees a Python hard keyword. That form has no repeated-keyword error.
    if names.clone().any(python_keyword) {
        return Ok(());
    }
    if names.clone().any(|name| !name.is_ascii()) {
        return Err(DraftValidationError::Unsupported(
            "unverified Python keyword name normalization".into(),
        ));
    }
    let mut seen = HashSet::new();
    for name in names {
        if !seen.insert(name) {
            if !definitely_emitted() {
                return Err(DraftValidationError::Unsupported(
                    "unverified compiler folding of repeated keyword arguments".into(),
                ));
            }
            return Err(DraftValidationError::Compiler(format!(
                "invalid template (SyntaxError: keyword argument repeated: {name})"
            )));
        }
    }
    Ok(())
}

fn python_keyword(name: &str) -> bool {
    // Hard keywords in the Python runtime pinned with stock Home Assistant.
    const KEYWORDS: &str =
        "False None True and as assert async await break class continue def del \
        elif else except finally for from global if import in is lambda nonlocal not or pass \
        raise return try while with yield";
    KEYWORDS.split_ascii_whitespace().any(|word| word == name)
}
