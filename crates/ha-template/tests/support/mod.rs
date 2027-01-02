use std::mem::discriminant;

use ha_template::{validate_draft, DraftValidationError};

pub(super) fn escaping_compiler_error() -> DraftValidationError {
    let error = validate_draft("{{ check(flag=1, flag=2) }}").unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid template (SyntaxError: keyword argument repeated: flag)"
    );
    error
}

pub(super) fn assert_escaping_compiler_error(source: &str, message: &str) {
    let error = validate_draft(source).expect_err(source);
    let reference = escaping_compiler_error();
    assert_eq!(
        discriminant(&error),
        discriminant(&reference),
        "{source}: {error:?}"
    );
    assert_eq!(error.to_string(), message, "{source}");
}
