use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::types::RowSlice;

/// LimitEngine wraps an upstream engine and stops after a fixed number of rows.
pub struct LimitEngine {
    inner: Box<dyn QueryEngine>,
    remaining: u64,
}

impl LimitEngine {
    pub fn new(inner: Box<dyn QueryEngine>, limit: u64) -> Self {
        LimitEngine {
            inner,
            remaining: limit,
        }
    }
}

impl QueryEngine for LimitEngine {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        if self.remaining == 0 {
            return Err(YatSqlError::EndOfFile);
        }
        let row_ptr = self.inner.next_row()? as *const RowSlice;
        let row = unsafe { &*row_ptr };
        self.remaining -= 1;
        Ok(row)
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
    fn limit_basic() {
        let (_file, path) = create_temp_file("col\n1\n2\n3\n4\n5\n");
        let parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        let scan = ScanEngine::new(parser).unwrap();
        let mut engine = LimitEngine::new(Box::new(scan), 3);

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
}
