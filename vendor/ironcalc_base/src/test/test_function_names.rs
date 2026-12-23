#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

#[test]
fn test_function_names() {
    let names = crate::function_names("en").unwrap();
    let unique: HashSet<_> = names.iter().collect();
    assert_eq!(unique.len(), names.len());
    for name in ["SUM", "IF", "VLOOKUP", "XLOOKUP", "TEXTJOIN", "CEILING.MATH", "SUMIFS"] {
        assert!(names.iter().any(|n| n == name), "{name}");
    }
    assert!(crate::function_names("xx").is_err());
}
