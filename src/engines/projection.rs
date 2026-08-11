use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::types::RowSlice;

/// ProjectionEngine selects a subset of columns from each row.
pub struct ProjectionEngine {
    inner: Box<dyn QueryEngine>,
    column_indices: Vec<usize>,
    projected_row: RowSlice,
    projected_header: Vec<Vec<u8>>,
}

impl ProjectionEngine {
    pub fn new(inner: Box<dyn QueryEngine>, column_indices: Vec<usize>) -> Self {
        let projected_row = vec![0..0; column_indices.len()];
        let projected_header = column_indices
            .iter()
            .map(|&i| inner.header()[i].clone())
            .collect();
        ProjectionEngine {
            inner,
            column_indices,
            projected_row,
            projected_header,
        }
    }
}

impl QueryEngine for ProjectionEngine {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        let row_ptr = self.inner.next_row()? as *const RowSlice;
        // Safety: row reference is into inner's buffer, which lives as long as self.inner.
        let row = unsafe { &*row_ptr };
        for (i, &col_index) in self.column_indices.iter().enumerate() {
            self.projected_row[i] = row[col_index].clone();
        }
        Ok(&self.projected_row)
    }

    fn rewind(&mut self) -> std::io::Result<()> {
        self.inner.rewind()
    }

    fn buffer(&self) -> &[u8] {
        self.inner.buffer()
    }

    fn header(&self) -> &[Vec<u8>] {
        &self.projected_header
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::QueryEngine;
    use crate::parsers::delimited::DelimitedFileParser;
    use crate::engines::scan::ScanEngine;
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
    fn project_columns() {
        let (_file, path) = create_temp_file("a,b,c\n1,2,3\n4,5,6\n");
        let parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        let scan = ScanEngine::new(parser).unwrap();
        let mut engine = ProjectionEngine::new(Box::new(scan), vec![2, 0]); // c, a

        let buffer_ptr = engine.buffer().as_ptr();
        let buffer_len = engine.buffer().len();

        let row = engine.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(row.len(), 2);
        assert_eq!(&buffer[row[0].clone()], b"3"); // c
        assert_eq!(&buffer[row[1].clone()], b"1"); // a

        let row = engine.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"6");
        assert_eq!(&buffer[row[1].clone()], b"4");
    }
}
