//! pureoffice: the structured reference (`Table1[Column]`) a range was written
//! as. The range is what evaluates; the reference is what the formula shows
//! and what is resolved again when the tables change (`Model::set_tables`).

use super::Node;
use crate::expressions::lexer::{Lexer, LexerMode};
use crate::expressions::token::{TableReference, TableSpecifier, TokenType};
use crate::language::get_default_language;
use crate::locale::get_default_locale;

#[derive(PartialEq, Clone, Debug)]
pub struct TableRef {
    pub table: String,
    pub specifier: Option<TableSpecifier>,
    pub columns: Option<TableReference>,
}

/// Letters, digits, spaces and `_`: safe in a formula without any quoting.
fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == ' ')
}

fn escape(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '\'' | '[' | ']' | '#' | '@') {
            out.push('\'');
        }
        out.push(c);
    }
    out
}

impl TableRef {
    /// `None` for `#This Row`: that one depends on the cell, and formulas are
    /// shared between cells.
    pub(crate) fn new(
        table: &str,
        specifier: &Option<TableSpecifier>,
        columns: &Option<TableReference>,
    ) -> Option<Box<TableRef>> {
        if matches!(specifier, Some(TableSpecifier::ThisRow)) {
            return None;
        }
        Some(Box::new(TableRef {
            table: table.to_string(),
            specifier: specifier.clone(),
            columns: columns.clone(),
        }))
    }

    /// The reference as a formula writes it.
    pub(crate) fn text(&self) -> String {
        let table = &self.table;
        let specifier = match self.specifier {
            Some(TableSpecifier::All) => Some("[#All]"),
            Some(TableSpecifier::Data) => Some("[#Data]"),
            Some(TableSpecifier::Headers) => Some("[#Headers]"),
            Some(TableSpecifier::Totals) => Some("[#Totals]"),
            Some(TableSpecifier::ThisRow) => Some("[#This Row]"),
            None => None,
        };
        let columns = match &self.columns {
            Some(TableReference::ColumnReference(c)) if specifier.is_none() && is_plain(c) => {
                return format!("{table}[{c}]");
            }
            Some(TableReference::ColumnReference(c)) => Some(format!("[{}]", escape(c))),
            Some(TableReference::RangeReference((a, b))) => {
                Some(format!("[{}]:[{}]", escape(a), escape(b)))
            }
            None => None,
        };
        match (specifier, columns) {
            (Some(s), Some(c)) => format!("{table}[{s},{c}]"),
            (None, Some(c)) => format!("{table}[{c}]"),
            (Some(s), None) => format!("{table}{s}"),
            (None, None) => format!("{table}[]"),
        }
    }

    /// How it follows its range in a stored formula: `R2C2:R4C2{"Sales[Amount]"}`.
    pub(crate) fn suffix(&self) -> String {
        format!("{{\"{}\"}}", self.text().replace('"', "\"\""))
    }

    /// The text for a file, if no column name needs quoting there; the plain
    /// range is written otherwise.
    pub(crate) fn file_text(&self) -> Option<String> {
        let plain = match &self.columns {
            Some(TableReference::ColumnReference(c)) => is_plain(c),
            Some(TableReference::RangeReference((a, b))) => is_plain(a) && is_plain(b),
            None => true,
        };
        plain.then(|| self.text())
    }

    /// Reads [`TableRef::text`] back.
    pub(crate) fn parse(text: &str) -> Option<Box<TableRef>> {
        let mut lexer = Lexer::new(
            text,
            LexerMode::A1,
            get_default_locale(),
            get_default_language(),
        );
        match lexer.next_token() {
            TokenType::StructuredReference {
                table_name,
                specifier,
                table_reference,
            } => TableRef::new(&table_name, &specifier, &table_reference),
            _ => None,
        }
    }
}

/// Calls `f` on every reference and range in `node`.
pub(crate) fn visit_references(node: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    match node {
        Node::ReferenceKind { .. } | Node::RangeKind { .. } => f(node),
        Node::OpRangeKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            visit_references(left, f);
            visit_references(right, f);
        }
        Node::FunctionKind { args, .. } | Node::NamedFunctionKind { args, .. } => {
            for arg in args {
                visit_references(arg, f);
            }
        }
        Node::LambdaDefKind { body, .. } => visit_references(body, f),
        Node::LambdaCallKind { lambda, args } => {
            visit_references(lambda, f);
            for arg in args {
                visit_references(arg, f);
            }
        }
        Node::UnaryKind { right, .. } => visit_references(right, f),
        Node::ImplicitIntersection { child, .. } | Node::SpillRangeOperator { child } => {
            visit_references(child, f)
        }
        Node::BooleanKind(_)
        | Node::NumberKind(_)
        | Node::StringKind(_)
        | Node::ErrorKind(_)
        | Node::ParseErrorKind { .. }
        | Node::ArrayKind(_)
        | Node::DefinedNameKind(_)
        | Node::TableNameKind(_)
        | Node::NamedVariableKind { .. }
        | Node::WrongReferenceKind { .. }
        | Node::WrongRangeKind { .. }
        | Node::EmptyArgKind => {}
    }
}

/// The structured reference of a reference or range node.
pub(crate) fn table_of(node: &mut Node) -> Option<&mut Option<Box<TableRef>>> {
    match node {
        Node::ReferenceKind { table, .. } | Node::RangeKind { table, .. } => Some(table),
        _ => None,
    }
}

/// The formula with plain ranges instead of structured references.
pub(crate) fn drop_table_refs(node: &mut Node) {
    visit_references(node, &mut |n| {
        if let Some(table) = table_of(n) {
            *table = None;
        }
    });
}

/// Sheet, first row, first column, last row and last column of a node whose
/// ends are all absolute, as those of structured references are.
pub(crate) fn absolute_area(node: &Node) -> Option<(u32, i32, i32, i32, i32)> {
    match node {
        Node::ReferenceKind {
            sheet_index,
            absolute_row: true,
            absolute_column: true,
            row,
            column,
            ..
        } => Some((*sheet_index, *row, *column, *row, *column)),
        Node::RangeKind {
            sheet_index,
            absolute_row1: true,
            absolute_column1: true,
            row1,
            column1,
            absolute_row2: true,
            absolute_column2: true,
            row2,
            column2,
            ..
        } => Some((*sheet_index, *row1, *column1, *row2, *column2)),
        _ => None,
    }
}
