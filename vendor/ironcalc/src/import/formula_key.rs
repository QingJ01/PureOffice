//! pureoffice: tells the formulas that are the same once their references are
//! relative, without parsing them.
//!
//! A column of formulas is one formula written once for every row: `A2*B2`,
//! `A3*B3`... The importer parsed each of them to find out. The key below is
//! the text of a formula with its references replaced by where they point from
//! the cell, so two cells of a sheet with the same key have the same formula
//! in R1C1 form.

use ironcalc_base::expressions::utils::{is_valid_column_number, is_valid_row};

/// Starts a reference in a key. Outside of string literals and quoted sheet
/// names, which are delimited, no other control character gets in.
const REFERENCE: u8 = 1;

struct Reference {
    row: i32,
    column: i32,
    absolute_row: bool,
    absolute_column: bool,
}

/// Part of a name, a number or a reference.
fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.'
}

/// The reference at `start`, written `A1`, `$A1`, `A$1` or `$A$1` and nothing
/// but a reference (not the start of `A1_total`, `LOG10(` or `A1!B2`), and
/// where it ends.
fn read_reference(text: &[u8], start: usize) -> Option<(Reference, usize)> {
    let mut i = start;
    let absolute_column = text.get(i) == Some(&b'$');
    i += usize::from(absolute_column);
    let first_letter = i;
    let mut column = 0;
    while let Some(letter @ b'A'..=b'Z') = text.get(i) {
        if i - first_letter == 3 {
            return None;
        }
        column = column * 26 + i32::from(letter - b'A') + 1;
        i += 1;
    }
    let absolute_row = text.get(i) == Some(&b'$');
    i += usize::from(absolute_row);
    let first_digit = i;
    let mut row = 0;
    while let Some(digit @ b'0'..=b'9') = text.get(i) {
        if i - first_digit == 7 {
            return None;
        }
        row = row * 10 + i32::from(digit - b'0');
        i += 1;
    }
    let ends = match text.get(i) {
        Some(byte) => {
            !is_name_byte(*byte) && !matches!(byte, b'(' | b'!' | b'$' | b'[' | b'{' | b'#')
        }
        None => true,
    };
    // `A01` is read as A1, but is not written so by anybody
    let plain = i > first_digit && text.get(first_digit) != Some(&b'0');
    if !ends || !plain || !is_valid_column_number(column) || !is_valid_row(row) {
        return None;
    }
    Some((
        Reference {
            row,
            column,
            absolute_row,
            absolute_column,
        },
        i,
    ))
}

/// Writes the reference or range at `start` into the key; returns its end.
fn push_range(
    text: &[u8],
    start: usize,
    (cell_row, cell_column): (i32, i32),
    key: &mut Vec<u8>,
) -> Option<usize> {
    let (left, mut end) = read_reference(text, start)?;
    let mut right = None;
    if text.get(end) == Some(&b':') {
        let (reference, range_end) = read_reference(text, end + 1)?;
        // `A1:B2:C3`
        if text.get(range_end) == Some(&b':') {
            return None;
        }
        end = range_end;
        right = Some(reference);
    }
    let mut flags = 0;
    if let Some(right) = &right {
        // The parser puts the ends of a range in order. With one of them
        // absolute that depends on the cell.
        flags = 4 | u8::from(left.row > right.row) << 3 | u8::from(left.column > right.column) << 4;
    }
    for reference in [Some(left), right].into_iter().flatten() {
        let Reference {
            mut row,
            mut column,
            absolute_row,
            absolute_column,
        } = reference;
        if !absolute_row {
            row -= cell_row;
        }
        if !absolute_column {
            column -= cell_column;
        }
        key.push(REFERENCE);
        key.push(flags | u8::from(absolute_row) << 1 | u8::from(absolute_column));
        key.extend_from_slice(&row.to_le_bytes());
        key.extend_from_slice(&column.to_le_bytes());
    }
    Some(end)
}

/// The end of the text in `quote`s at `start`, a quote in it being doubled.
fn end_of_quoted(text: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut i = start + 1;
    loop {
        i += text.get(i..)?.iter().position(|byte| *byte == quote)? + 1;
        if text.get(i) != Some(&quote) {
            return Some(i);
        }
        i += 1;
    }
}

/// Writes the key of `formula`, the formula of the cell at (row, column), into
/// `key`. False if it has none: it holds something the parser could read in
/// another way than this does (names that look like references, whole columns
/// and rows, structured references, arrays, anything but ASCII...).
pub(super) fn formula_key(formula: &str, cell: (i32, i32), key: &mut Vec<u8>) -> bool {
    key.clear();
    push_formula(formula.as_bytes(), cell, key).is_some()
}

fn push_formula(text: &[u8], cell: (i32, i32), key: &mut Vec<u8>) -> Option<()> {
    let mut i = 0;
    while let Some(&byte) = text.get(i) {
        let start = i;
        match byte {
            b'"' => i = end_of_quoted(text, i, b'"')?,
            b'\'' => {
                // The name of a sheet, before a reference
                i = end_of_quoted(text, i, b'\'')?;
                if text.get(i) != Some(&b'!') {
                    return None;
                }
                key.extend_from_slice(text.get(start..=i)?);
                i = push_range(text, i + 1, cell, key)?;
                continue;
            }
            b'+' | b'-' | b'*' | b'/' | b'^' | b'%' | b'&' | b'=' | b'<' | b'>' | b'(' | b')'
            | b',' | b' ' | b'\n' | b'\r' | b'\t' => i += 1,
            b'0'..=b'9' => {
                let digits = |mut i: usize| {
                    while text.get(i).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                    }
                    i
                };
                i = digits(i);
                if text.get(i) == Some(&b'.') {
                    i = digits(i + 1);
                }
                if matches!(text.get(i), Some(b'e' | b'E')) {
                    let sign = usize::from(matches!(text.get(i + 1), Some(b'+' | b'-')));
                    let end = digits(i + 1 + sign);
                    if end == i + 1 + sign {
                        return None;
                    }
                    i = end;
                }
                if text.get(i).is_some_and(|b| is_name_byte(*b)) {
                    return None;
                }
            }
            b'$' => {
                i = push_range(text, i, cell, key)?;
                continue;
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                if read_reference(text, i).is_some() {
                    i = push_range(text, i, cell, key)?;
                    continue;
                }
                while text.get(i).is_some_and(|b| is_name_byte(*b)) {
                    i += 1;
                }
                match text.get(i) {
                    Some(b'(') => {}
                    Some(b'$') => return None,
                    Some(b'!') => {
                        key.extend_from_slice(text.get(start..=i)?);
                        i = push_range(text, i + 1, cell, key)?;
                        continue;
                    }
                    _ => {
                        // A reference in lower case, or one past the last row
                        // or column
                        let name = text.get(start..i)?;
                        let letters = name.iter().take_while(|b| b.is_ascii_alphabetic());
                        let letters = letters.count();
                        let digits = name.iter().skip(letters).all(u8::is_ascii_digit);
                        if letters <= 3 && letters < name.len() && digits {
                            return None;
                        }
                    }
                }
            }
            _ => return None,
        }
        key.extend_from_slice(text.get(start..i)?);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ironcalc_base::expressions::parser::{
        new_parser_english, stringify::to_rc_format, Node, Parser,
    };
    use ironcalc_base::expressions::utils::number_to_column;

    use super::formula_key;
    use crate::import::worksheets::parse_a1_formula;

    fn key_of(formula: &str, cell: (i32, i32)) -> Option<Vec<u8>> {
        let mut key = Vec::new();
        formula_key(formula, cell, &mut key).then_some(key)
    }

    /// The formula as the importer keeps it. None if it cannot be parsed.
    fn parse(formula: &str, cell: (i32, i32), parser: &mut Parser) -> Option<String> {
        let context = format!("Sheet1!{}{}", number_to_column(cell.1).unwrap(), cell.0);
        match parse_a1_formula(formula.to_string(), parser, context, false).unwrap() {
            Node::ParseErrorKind { .. } => None,
            node => Some(to_rc_format(&node)),
        }
    }

    #[test]
    fn a_formula_filled_down_has_one_key() {
        let same = [
            ("A2*$B$1+SUM(C$1:C2)", (2, 4), "A9*$B$1+SUM(C$1:C9)", (9, 4)),
            (
                "IF(A2=\"A2\",1.5E+3,'a b'!B2)",
                (2, 3),
                "IF(B3=\"A2\",1.5E+3,'a b'!C3)",
                (3, 4),
            ),
            (
                "Sheet1!A1&Total",
                (1, 1),
                "Sheet1!XFD1048576&Total",
                (1048576, 16384),
            ),
        ];
        for (one, at, other, there) in same {
            assert!(key_of(one, at).is_some(), "{one}");
            assert_eq!(key_of(one, at), key_of(other, there), "{one} {other}");
        }
        let different = [
            ("A2", (2, 2), "A2", (3, 2)),
            ("A2", (2, 2), "$A2", (2, 2)),
            ("\"A2\"", (2, 2), "\"A3\"", (3, 2)),
            // The same as text once the ends are in order, but not in general
            ("SUM(A$5:A2)", (2, 2), "SUM(A$5:A8)", (8, 2)),
        ];
        for (one, at, other, there) in different {
            assert!(key_of(one, at).is_some() && key_of(other, there).is_some());
            assert_ne!(key_of(one, at), key_of(other, there), "{one} {other}");
        }
    }

    #[test]
    fn what_could_be_read_otherwise_has_no_key() {
        let formulas =
            "a1 A01 XFE1 A1048577 A:A 1:1 A1:B2:C3 A1:B $A A$1$ A1# @A1 {1,2} Table1[a] \
            \"open 'open 'a' 'a'!b Sheet1!Total é 1e 1a .5 x$1 1:A2 A1;B1 Sheet1!A1:Sheet1!B2";
        for formula in formulas.split_whitespace() {
            assert_eq!(key_of(formula, (3, 3)), None, "{formula}");
        }
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % n
        }

        fn pick<'t>(&mut self, of: &[&'t str]) -> &'t str {
            of[self.below(of.len())]
        }

        /// A reference that is near `cell`, fixed or at an end of the sheet, so that others make it too.
        fn reference(&mut self, cell: (i32, i32)) -> String {
            let mut end = |near: i32, letters: bool| {
                let fixed = self.below(3) == 0;
                let n = if fixed { 5 } else { near } + self.below(3) as i32 - 1;
                // Whole rows and columns can be written as ranges too
                let last = if letters { 16384 } else { 1048576 };
                let n = match self.below(8) {
                    0 => 1,
                    1 => last,
                    _ => n.max(1),
                };
                let n = if letters {
                    number_to_column(n).unwrap()
                } else {
                    n.to_string()
                };
                format!("{}{n}", if fixed { "$" } else { "" })
            };
            end(cell.1, true) + &end(cell.0, false)
        }
    }

    /// Formulas with the same key are the same formula: random ones, right and
    /// wrong, of a few pieces so that many keys come again.
    #[test]
    fn the_same_key_is_the_same_formula() {
        let names = ["Sheet1".to_string(), "a_b".to_string(), "A1".to_string()];
        let mut parser = new_parser_english(names.to_vec(), Vec::new(), HashMap::new());
        // The first 15 are operators and the like; the last two are blanks
        let pieces = "+ - * / ^ & = < <> >= % ( ) , : ! $ SUM( IF( ROW( LOG10( _xlfn.SINGLE( \
            TRUE Total A1 b2 Sheet1! 'a_b'! 'A1'! A1! nope! 1 2.5 1E3 1E \"A1\" \"\"\" \" ' . _ # #REF! \
            @ [ { ; é A XFD1 1048576";
        let mut pieces: Vec<&str> = pieces.split_whitespace().collect();
        pieces.extend([" ", "\n"]);
        let mut random = Random(1);
        let mut known: HashMap<Vec<u8>, (Option<String>, String)> = HashMap::new();
        let mut again = 0;
        for _ in 0..150_000 {
            let cell = (random.below(4) as i32 + 4, random.below(3) as i32 + 4);
            let mut formula = String::new();
            for _ in 0..random.below(6) + 1 {
                match random.below(5) {
                    0 | 1 => formula += &random.reference(cell),
                    2 => {
                        formula += &random.reference(cell);
                        formula.push(':');
                        formula += &random.reference(cell);
                    }
                    _ => formula += random.pick(&pieces),
                }
                // As in real formulas, an operator more often than not
                if random.below(3) > 0 {
                    formula += random.pick(&pieces[..15]);
                }
            }
            let Some(key) = key_of(&formula, cell) else {
                continue;
            };
            let parsed = parse(&formula, cell, &mut parser);
            // What cannot be parsed is never looked up
            let Some((before, first)) = known.get(&key) else {
                known.insert(key, (parsed, format!("{formula} at {cell:?}")));
                continue;
            };
            again += usize::from(parsed.is_some());
            assert_eq!(*before, parsed, "{formula} at {cell:?}, {first}");
        }
        assert!(again > 5_000, "{again}");
    }
}
