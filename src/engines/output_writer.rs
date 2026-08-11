use std::fs::File;
use std::io::Write;

use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::types::RowSlice;

/// OutputWriter wraps an upstream engine and writes rows to a file.
/// Writes a header row (column names) as the first line.
pub struct OutputWriter {
    inner: Box<dyn QueryEngine>,
    output_file: File,
    delimiter: u8,
    header_written: bool,
    header_columns: Vec<Vec<u8>>,
}

impl OutputWriter {
    pub fn new(
        inner: Box<dyn QueryEngine>,
        output_path: &str,
        delimiter: u8,
        header_columns: Vec<Vec<u8>>,
    ) -> Result<Self, YatSqlError> {
        let output_file = File::create(output_path).map_err(YatSqlError::Io)?;
        Ok(OutputWriter {
            inner,
            output_file,
            delimiter,
            header_written: false,
            header_columns,
        })
    }

    fn write_header_if_needed(&mut self) -> Result<(), YatSqlError> {
        if self.header_written {
            return Ok(());
        }
        for (i, column) in self.header_columns.iter().enumerate() {
            if i > 0 {
                self.output_file
                    .write_all(&[self.delimiter])
                    .map_err(YatSqlError::Io)?;
            }
            self.output_file
                .write_all(column)
                .map_err(YatSqlError::Io)?;
        }
        self.output_file
            .write_all(b"\n")
            .map_err(YatSqlError::Io)?;
        self.header_written = true;
        Ok(())
    }
}

impl QueryEngine for OutputWriter {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        self.write_header_if_needed()?;
        let row_ptr = self.inner.next_row()? as *const RowSlice;
        let row = unsafe { &*row_ptr };
        self.write_row(row)?;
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

impl OutputWriter {
    fn write_row(&mut self, row: &RowSlice) -> Result<(), YatSqlError> {
        let buffer = self.inner.buffer();
        for (i, field_range) in row.iter().enumerate() {
            if i > 0 {
                self.output_file
                    .write_all(&[self.delimiter])
                    .map_err(YatSqlError::Io)?;
            }
            self.output_file
                .write_all(&buffer[field_range.start..field_range.end])
                .map_err(YatSqlError::Io)?;
        }
        self.output_file
            .write_all(b"\n")
            .map_err(YatSqlError::Io)?;
        Ok(())
    }
}
