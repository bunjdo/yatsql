use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::types::RowSlice;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ComparisonOperator {
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
}

#[derive(Debug, Clone)]
pub enum FilterCondition {
    Compare {
        column_name: Vec<u8>,
        column_index: usize,
        operator: ComparisonOperator,
        value: Vec<u8>,
    },
    And(Box<FilterCondition>, Box<FilterCondition>),
    Or(Box<FilterCondition>, Box<FilterCondition>),
}

/// FilterEngine wraps an upstream engine and only passes rows matching a condition.
pub struct FilterEngine {
    inner: Box<dyn QueryEngine>,
    condition: FilterCondition,
}

impl FilterEngine {
    pub fn new(inner: Box<dyn QueryEngine>, condition: FilterCondition) -> Self {
        FilterEngine { inner, condition }
    }
}

impl QueryEngine for FilterEngine {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        loop {
            let row_ptr = self.inner.next_row()? as *const RowSlice;
            // Safety: the row reference is into inner's buffer, which lives as long as self.inner.
            let row = unsafe { &*row_ptr };
            if self.evaluate(row) {
                return Ok(row);
            }
        }
    }

    fn rewind(&mut self) -> std::io::Result<()> {
        self.inner.rewind()
    }

    fn buffer(&self) -> &[u8] {
        self.inner.buffer()
    }

    fn header(&self) -> &[Vec<u8>] {
        self.inner.header()
    }
}

impl FilterEngine {
    fn evaluate(&self, row: &RowSlice) -> bool {
        Self::evaluate_condition(&self.condition, row, self.inner.buffer())
    }

    fn evaluate_condition(condition: &FilterCondition, row: &RowSlice, buffer: &[u8]) -> bool {
        match condition {
            FilterCondition::Compare {
                column_index,
                operator,
                value,
                ..
            } => {
                if *column_index >= row.len() {
                    return false;
                }
                let field_range = &row[*column_index];
                let field_value = &buffer[field_range.start..field_range.end];
                Self::compare(field_value, *operator, value)
            }
            FilterCondition::And(left, right) => {
                Self::evaluate_condition(left, row, buffer)
                    && Self::evaluate_condition(right, row, buffer)
            }
            FilterCondition::Or(left, right) => {
                Self::evaluate_condition(left, row, buffer)
                    || Self::evaluate_condition(right, row, buffer)
            }
        }
    }

    fn compare(left: &[u8], operator: ComparisonOperator, right: &[u8]) -> bool {
        match operator {
            ComparisonOperator::Eq => left == right,
            ComparisonOperator::NotEq => left != right,
            ComparisonOperator::Lt => {
                compare_numeric_or_lexical(left, right) == std::cmp::Ordering::Less
            }
            ComparisonOperator::LtEq => {
                compare_numeric_or_lexical(left, right) != std::cmp::Ordering::Greater
            }
            ComparisonOperator::Gt => {
                compare_numeric_or_lexical(left, right) == std::cmp::Ordering::Greater
            }
            ComparisonOperator::GtEq => {
                compare_numeric_or_lexical(left, right) != std::cmp::Ordering::Less
            }
        }
    }
}

fn compare_numeric_or_lexical(left: &[u8], right: &[u8]) -> std::cmp::Ordering {
    let left_str = std::str::from_utf8(left).unwrap_or("");
    let right_str = std::str::from_utf8(right).unwrap_or("");
    if let (Ok(left_num), Ok(right_num)) = (left_str.parse::<f64>(), right_str.parse::<f64>()) {
        left_num
            .partial_cmp(&right_num)
            .unwrap_or(std::cmp::Ordering::Equal)
    } else {
        left.cmp(right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::scan::ScanEngine;
    use crate::error::YatSqlError;
    use crate::parsers::delimited::DelimitedFileParser;
    use crate::types::FileFormat;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn create_temp_file(content: &str) -> (NamedTempFile, String) {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        let path = file.path().to_str().unwrap().to_string();
        (file, path)
    }

    fn build_filter_engine(content: &str, condition: FilterCondition) -> FilterEngine {
        let (_file, path) = create_temp_file(content);
        let parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        let scan = ScanEngine::new(parser).unwrap();
        FilterEngine::new(Box::new(scan), condition)
    }

    /// Helper: extract a field value from a row using a raw buffer pointer.
    fn field_value<'a>(buffer_ptr: *const u8, buffer_len: usize, row: &'a RowSlice, index: usize) -> &'a [u8] {
        let range = row[index].clone();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        &buffer[range]
    }

    #[test]
    fn filter_eq() {
        let mut engine = build_filter_engine(
            "a,b\n1,x\n2,y\n1,z\n",
            FilterCondition::Compare {
                column_name: b"a".to_vec(),
                column_index: 0,
                operator: ComparisonOperator::Eq,
                value: b"1".to_vec(),
            },
        );
        let buffer_ptr = engine.buffer().as_ptr();
        let buffer_len = engine.buffer().len();

        let row = engine.next_row().unwrap();
        assert_eq!(field_value(buffer_ptr, buffer_len, row, 0), b"1");
        assert_eq!(field_value(buffer_ptr, buffer_len, row, 1), b"x");

        let row = engine.next_row().unwrap();
        assert_eq!(field_value(buffer_ptr, buffer_len, row, 0), b"1");
        assert_eq!(field_value(buffer_ptr, buffer_len, row, 1), b"z");

        assert!(matches!(engine.next_row(), Err(YatSqlError::EndOfFile)));
    }

    #[test]
    fn filter_gt_numeric() {
        let mut engine = build_filter_engine(
            "val\n5\n15\n3\n8\n",
            FilterCondition::Compare {
                column_name: b"val".to_vec(),
                column_index: 0,
                operator: ComparisonOperator::Gt,
                value: b"5".to_vec(),
            },
        );
        let buffer_ptr = engine.buffer().as_ptr();
        let buffer_len = engine.buffer().len();

        let row = engine.next_row().unwrap();
        assert_eq!(field_value(buffer_ptr, buffer_len, row, 0), b"15");

        let row = engine.next_row().unwrap();
        assert_eq!(field_value(buffer_ptr, buffer_len, row, 0), b"8");

        assert!(matches!(engine.next_row(), Err(YatSqlError::EndOfFile)));
    }

    #[test]
    fn filter_and() {
        let mut engine = build_filter_engine(
            "x,y\n1,10\n5,20\n3,30\n",
            FilterCondition::And(
                Box::new(FilterCondition::Compare {
                    column_name: b"x".to_vec(),
                    column_index: 0,
                    operator: ComparisonOperator::Gt,
                    value: b"2".to_vec(),
                }),
                Box::new(FilterCondition::Compare {
                    column_name: b"y".to_vec(),
                    column_index: 1,
                    operator: ComparisonOperator::Lt,
                    value: b"25".to_vec(),
                }),
            ),
        );
        let buffer_ptr = engine.buffer().as_ptr();
        let buffer_len = engine.buffer().len();

        let row = engine.next_row().unwrap();
        assert_eq!(field_value(buffer_ptr, buffer_len, row, 0), b"5");

        assert!(matches!(engine.next_row(), Err(YatSqlError::EndOfFile)));
    }

    #[test]
    fn filter_no_match() {
        let mut engine = build_filter_engine(
            "col\n1\n2\n3\n",
            FilterCondition::Compare {
                column_name: b"col".to_vec(),
                column_index: 0,
                operator: ComparisonOperator::Eq,
                value: b"99".to_vec(),
            },
        );

        assert!(matches!(engine.next_row(), Err(YatSqlError::EndOfFile)));
    }
}
