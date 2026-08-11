use std::cmp::Ordering;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};

use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::types::RowSlice;

const FIELD_DELIMITER: u8 = 0;
const MAX_IN_MEMORY_ROWS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

pub struct OrderByEngine {
    inner: Box<dyn QueryEngine>,
    column_index: usize,
    direction: SortDirection,
    sorted_rows: Vec<Vec<u8>>,
    current_index: usize,
    row_buffer: RowSlice,
    current_serialized: Vec<u8>,
    temp_files: Vec<File>,
}

impl OrderByEngine {
    pub fn new(
        inner: Box<dyn QueryEngine>,
        column_index: usize,
        direction: SortDirection,
    ) -> Result<Self, YatSqlError> {
        let mut engine = OrderByEngine {
            inner,
            column_index,
            direction,
            sorted_rows: Vec::new(),
            current_index: 0,
            row_buffer: RowSlice::new(),
            current_serialized: Vec::new(),
            temp_files: Vec::new(),
        };
        engine.collect_and_sort()?;
        if !engine.sorted_rows.is_empty() {
            let raw = engine.sorted_rows[0].clone();
            engine.deserialize_row(&raw);
            engine.current_index = 0;
        }
        Ok(engine)
    }

    fn flush_to_temp(&mut self) -> Result<(), YatSqlError> {
        if self.sorted_rows.is_empty() {
            return Ok(());
        }
        let col_index = self.column_index;
        let direction = self.direction;
        self.sorted_rows.sort_by(|a, b| {
            let a_field = Self::extract_field(a, col_index);
            let b_field = Self::extract_field(b, col_index);
            let ordering = compare_numeric_or_lexical(a_field, b_field);
            match direction {
                SortDirection::Ascending => ordering,
                SortDirection::Descending => ordering.reverse(),
            }
        });

        let mut temp = tempfile::tempfile().map_err(YatSqlError::Io)?;
        for row in &self.sorted_rows {
            temp.write_all(row).map_err(YatSqlError::Io)?;
            temp.write_all(b"\n").map_err(YatSqlError::Io)?;
        }
        temp.seek(SeekFrom::Start(0)).map_err(YatSqlError::Io)?;
        self.temp_files.push(temp);
        self.sorted_rows.clear();
        Ok(())
    }

    fn collect_and_sort(&mut self) -> Result<(), YatSqlError> {
        let buffer_ptr = self.inner.buffer().as_ptr();
        let buffer_len = self.inner.buffer().len();
        loop {
            match self.inner.next_row() {
                Ok(row) => {
                    let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
                    let mut serialized = Vec::new();
                    for (i, range) in row.iter().enumerate() {
                        if i > 0 {
                            serialized.push(FIELD_DELIMITER);
                        }
                        serialized.extend_from_slice(&buffer[range.start..range.end]);
                    }
                    self.sorted_rows.push(serialized);
                    if self.sorted_rows.len() >= MAX_IN_MEMORY_ROWS {
                        self.flush_to_temp()?;
                    }
                }
                Err(YatSqlError::EndOfFile) => break,
                Err(error) => return Err(error),
            }
        }

        if !self.temp_files.is_empty() {
            self.flush_to_temp()?;
            self.load_temp_files()?;
        } else {
            self.sort_in_memory();
        }

        Ok(())
    }

    fn sort_in_memory(&mut self) {
        let col_index = self.column_index;
        let direction = self.direction;
        self.sorted_rows.sort_by(|a, b| {
            let a_field = Self::extract_field(a, col_index);
            let b_field = Self::extract_field(b, col_index);
            let ordering = compare_numeric_or_lexical(a_field, b_field);
            match direction {
                SortDirection::Ascending => ordering,
                SortDirection::Descending => ordering.reverse(),
            }
        });
    }

    fn load_temp_files(&mut self) -> Result<(), YatSqlError> {
        let col_index = self.column_index;
        let direction = self.direction;

        for temp_file in &mut self.temp_files {
            temp_file.seek(SeekFrom::Start(0)).map_err(YatSqlError::Io)?;
            let mut reader = BufReader::new(&*temp_file);
            let mut line = String::new();
            while reader.read_line(&mut line).map_err(YatSqlError::Io)? > 0 {
                let trimmed = line.trim_end().to_string();
                if !trimmed.is_empty() {
                    self.sorted_rows.push(trimmed.into_bytes());
                }
                line.clear();
            }
        }

        self.sorted_rows.sort_by(|a, b| {
            let a_field = Self::extract_field(a, col_index);
            let b_field = Self::extract_field(b, col_index);
            let ordering = compare_numeric_or_lexical(a_field, b_field);
            match direction {
                SortDirection::Ascending => ordering,
                SortDirection::Descending => ordering.reverse(),
            }
        });

        Ok(())
    }

    fn extract_field(row: &[u8], index: usize) -> &[u8] {
        let mut field_start = 0;
        let mut current = 0;
        for &byte in row {
            if byte == FIELD_DELIMITER {
                if current == index {
                    return &row[field_start..field_start + current];
                }
                field_start += current + 1;
                current = 0;
                continue;
            }
            current += 1;
        }
        &row[field_start..]
    }

    fn deserialize_row(&mut self, raw: &[u8]) {
        self.row_buffer.clear();
        self.current_serialized.clear();
        self.current_serialized.extend_from_slice(raw);
        let mut start = 0;
        for (i, &byte) in raw.iter().enumerate() {
            if byte == FIELD_DELIMITER {
                self.row_buffer.push(start..i);
                start = i + 1;
            }
        }
        self.row_buffer.push(start..raw.len());
    }
}

impl QueryEngine for OrderByEngine {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        if self.current_index >= self.sorted_rows.len() {
            return Err(YatSqlError::EndOfFile);
        }
        let raw = self.sorted_rows[self.current_index].clone();
        self.deserialize_row(&raw);
        self.current_index += 1;
        Ok(&self.row_buffer)
    }

    fn rewind(&mut self) -> std::io::Result<()> {
        self.current_index = 0;
        Ok(())
    }

    fn buffer(&self) -> &[u8] {
        &self.current_serialized
    }

    fn header(&self) -> &[Vec<u8>] {
        self.inner.header()
    }
}

fn compare_numeric_or_lexical(left: &[u8], right: &[u8]) -> Ordering {
    let left_str = std::str::from_utf8(left).unwrap_or("");
    let right_str = std::str::from_utf8(right).unwrap_or("");
    if let (Ok(left_num), Ok(right_num)) = (left_str.parse::<f64>(), right_str.parse::<f64>()) {
        left_num
            .partial_cmp(&right_num)
            .unwrap_or(Ordering::Equal)
    } else {
        left.cmp(right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::scan::ScanEngine;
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

    #[test]
    fn order_by_ascending() {
        let (_file, path) = create_temp_file("val\n3\n1\n2\n");
        let parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        let scan = ScanEngine::new(parser).unwrap();
        let mut engine =
            OrderByEngine::new(Box::new(scan), 0, SortDirection::Ascending).unwrap();

        let buffer_ptr = engine.buffer().as_ptr();
        let buffer_len = engine.buffer().len();

        let row = engine.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"1");

        let row = engine.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"2");

        let row = engine.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"3");

        assert!(matches!(engine.next_row(), Err(YatSqlError::EndOfFile)));
    }

    #[test]
    fn order_by_descending() {
        let (_file, path) = create_temp_file("val\n1\n3\n2\n");
        let parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        let scan = ScanEngine::new(parser).unwrap();
        let mut engine =
            OrderByEngine::new(Box::new(scan), 0, SortDirection::Descending).unwrap();

        let buffer_ptr = engine.buffer().as_ptr();
        let buffer_len = engine.buffer().len();

        let row = engine.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"3");
    }
}
