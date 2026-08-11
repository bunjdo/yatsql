use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::unix::fs::FileExt;

use crate::error::YatSqlError;
use crate::parsers::DEFAULT_BUFFER_SIZE;
use crate::parsers::FileParser;
use crate::types::{FileFormat, RowSlice};

/// Streaming parser for delimited text files (CSV/TSV).
/// Reads the file in chunks into a fixed buffer, splits rows by newline
/// and fields by delimiter, and returns byte-range slices to avoid allocations.
pub struct DelimitedFileParser {
    file: File,
    file_offset: u64,
    buffer: Vec<u8>,
    buffer_fill: usize,
    position: usize,
    delimiter: u8,
    header: Vec<Vec<u8>>,
    header_offset: u64,
    current_row: RowSlice,
    has_headers: bool,
}

impl DelimitedFileParser {
    pub fn open(path: &str, format: FileFormat, has_headers: bool) -> Result<Self, YatSqlError> {
        let file = File::open(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                YatSqlError::FileNotFound(path.to_string())
            } else if error.kind() == std::io::ErrorKind::PermissionDenied {
                YatSqlError::NotReadable(path.to_string())
            } else {
                YatSqlError::Io(error)
            }
        })?;

        Ok(DelimitedFileParser {
            file,
            file_offset: 0,
            buffer: vec![0u8; DEFAULT_BUFFER_SIZE],
            buffer_fill: 0,
            position: 0,
            delimiter: format.delimiter(),
            header: Vec::new(),
            header_offset: 0,
            current_row: RowSlice::new(),
            has_headers,
        })
    }

    /// Load the next chunk from the file.
    fn fill_buffer(&mut self) -> Result<usize, YatSqlError> {
        let bytes_read = self.file.read_at(&mut self.buffer, self.file_offset)?;
        self.file_offset += bytes_read as u64;
        self.buffer_fill = bytes_read;
        self.position = 0;
        Ok(bytes_read)
    }

    /// Find the byte position of the next delimiter or newline starting from `start`.
    fn find_byte(&self, byte: u8, start: usize) -> Option<usize> {
        self.buffer[start..self.buffer_fill]
            .iter()
            .position(|&b| b == byte)
            .map(|pos| start + pos)
    }

    /// Parse a single row from current buffer position into self.current_row.
    /// Returns true if a row was parsed, false if we need more data from the file.
    fn parse_row_slice(&mut self, start: usize) -> Result<bool, YatSqlError> {
        self.current_row.clear();
        let mut field_start = start;

        loop {
            if field_start >= self.buffer_fill {
                return Ok(false);
            }

            match self.find_byte(self.delimiter, field_start) {
                Some(delimiter_position) => {
                    // Check if newline comes before delimiter (end of row).
                    match self.find_byte(b'\n', field_start) {
                        Some(newline_position) if newline_position < delimiter_position => {
                            self.current_row.push(field_start..newline_position);
                            // Handle \r\n
                            let skip = if newline_position > 0
                                && self.buffer[newline_position - 1] == b'\r'
                            {
                                self.current_row.last_mut().unwrap().end -= 1;
                                1
                            } else {
                                0
                            };
                            self.position = newline_position + 1 + skip;
                            return Ok(true);
                        }
                        _ => {
                            self.current_row.push(field_start..delimiter_position);
                            field_start = delimiter_position + 1;
                        }
                    }
                }
                None => {
                    // No delimiter in remainder — check for newline.
                    match self.find_byte(b'\n', field_start) {
                        Some(newline_position) => {
                            self.current_row.push(field_start..newline_position);
                            if newline_position > 0
                                && self.buffer[newline_position - 1] == b'\r'
                            {
                                self.current_row.last_mut().unwrap().end -= 1;
                            }
                            self.position = newline_position + 1;
                            return Ok(true);
                        }
                        None => {
                            return Ok(false);
                        }
                    }
                }
            }
        }
    }

    /// Parse header fields from a line in buffer.
    fn parse_header_fields(&mut self, line_start: usize, line_end: usize) {
        self.header.clear();
        let mut field_start = line_start;
        while field_start < line_end {
            match self.find_byte(self.delimiter, field_start) {
                Some(delimiter_position) if delimiter_position < line_end => {
                    self.header
                        .push(self.buffer[field_start..delimiter_position].to_vec());
                    field_start = delimiter_position + 1;
                }
                _ => {
                    self.header
                        .push(self.buffer[field_start..line_end].to_vec());
                    break;
                }
            }
        }
    }
}

impl FileParser for DelimitedFileParser {
    fn parse_header(&mut self) -> Result<&[Vec<u8>], YatSqlError> {
        if !self.has_headers {
            // Generate default column names by reading the first data row and counting fields.
            self.fill_buffer()?;
            let newline_position = self
                .find_byte(b'\n', 0)
                .ok_or_else(|| YatSqlError::InvalidFormat("Empty file".to_string()))?;

            // Count fields in the first line to determine column count.
            let field_count = self.buffer[0..newline_position]
                .iter()
                .filter(|&&b| b == self.delimiter)
                .count()
                + 1;

            self.header = (1..=field_count)
                .map(|i| format!("column{}", i).into_bytes())
                .collect();

            // First data line starts at position 0, not after header.
            self.position = 0;
            self.header_offset = 0;

            return Ok(&self.header);
        }

        self.fill_buffer()?;
        let newline_position = self
            .find_byte(b'\n', 0)
            .ok_or_else(|| YatSqlError::InvalidFormat("No header row found".to_string()))?;

        self.parse_header_fields(0, newline_position);

        // Account for \r\n
        if newline_position > 0 && self.buffer[newline_position - 1] == b'\r' {
            self.position = newline_position + 2;
        } else {
            self.position = newline_position + 1;
        }
        self.header_offset = self.position as u64;

        if self.header.is_empty() {
            return Err(YatSqlError::InvalidFormat(
                "Empty header row".to_string(),
            ));
        }

        Ok(&self.header)
    }

    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        loop {
            if self.position >= self.buffer_fill {
                let bytes_read = self.fill_buffer()?;
                if bytes_read == 0 {
                    return Err(YatSqlError::EndOfFile);
                }
            }

            if self.parse_row_slice(self.position)? {
                if self.current_row.is_empty() {
                    continue; // skip empty lines
                }
                return Ok(&self.current_row);
            }

            // Row didn't fit in current buffer — need more data.
            // But our row-slice approach can't cross buffer boundaries.
            // For phase 1, we error out on rows longer than the buffer.
            let bytes_read = self.fill_buffer()?;
            if bytes_read == 0 {
                // End of file with no trailing newline — emit what we have.
                if self.position < self.buffer_fill {
                    self.current_row.clear();
                    self.current_row.push(self.position..self.buffer_fill);
                    self.position = self.buffer_fill;
                    return Ok(&self.current_row);
                }
                return Err(YatSqlError::EndOfFile);
            }
        }
    }

    fn rewind(&mut self) -> std::io::Result<()> {
        self.file.seek(SeekFrom::Start(self.header_offset))?;
        self.file_offset = self.header_offset;
        self.buffer_fill = 0;
        self.position = 0;
        Ok(())
    }

    fn buffer(&self) -> &[u8] {
        &self.buffer
    }

    fn column_index(&self, column_name: &[u8]) -> Option<usize> {
        self.header
            .iter()
            .position(|header| header.as_slice() == column_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn create_temp_csv(content: &str) -> (NamedTempFile, String) {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        let path = file.path().to_str().unwrap().to_string();
        (file, path)
    }

    #[test]
    fn parse_header_csv() {
        let (_file, path) = create_temp_csv("name,age,city\nAlice,30,NYC\n");
        let mut parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        let header = parser.parse_header().unwrap();
        assert_eq!(header.len(), 3);
        assert_eq!(header[0], b"name");
        assert_eq!(header[1], b"age");
        assert_eq!(header[2], b"city");
    }

    #[test]
    fn parse_header_tsv() {
        let (_file, path) = create_temp_csv("col1\tcol2\tcol3\nv1\tv2\tv3\n");
        let mut parser = DelimitedFileParser::open(&path, FileFormat::Tsv, true).unwrap();
        let header = parser.parse_header().unwrap();
        assert_eq!(header.len(), 3);
        assert_eq!(header[0], b"col1");
    }

    #[test]
    fn column_index_lookup() {
        let (_file, path) = create_temp_csv("alpha,beta,gamma\n1,2,3\n");
        let mut parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        parser.parse_header().unwrap();
        assert_eq!(parser.column_index(b"alpha"), Some(0));
        assert_eq!(parser.column_index(b"beta"), Some(1));
        assert_eq!(parser.column_index(b"gamma"), Some(2));
        assert_eq!(parser.column_index(b"delta"), None);
    }

    #[test]
    fn read_rows() {
        let (_file, path) = create_temp_csv("x,y\n1,2\n3,4\n5,6\n");
        let mut parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        parser.parse_header().unwrap();

        let buffer_ptr = parser.buffer().as_ptr();
        let buffer_len = parser.buffer().len();

        let row = parser.next_row().unwrap();
        assert_eq!(row.len(), 2);
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"1");
        assert_eq!(&buffer[row[1].clone()], b"2");

        let row = parser.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"3");
        assert_eq!(&buffer[row[1].clone()], b"4");

        let row = parser.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"5");
        assert_eq!(&buffer[row[1].clone()], b"6");

        assert!(matches!(parser.next_row(), Err(YatSqlError::EndOfFile)));
    }

    #[test]
    fn read_tsv_rows() {
        let (_file, path) = create_temp_csv("a\tb\tc\nx\ty\tz\n");
        let mut parser = DelimitedFileParser::open(&path, FileFormat::Tsv, true).unwrap();
        parser.parse_header().unwrap();

        let buffer_ptr = parser.buffer().as_ptr();
        let buffer_len = parser.buffer().len();

        let row = parser.next_row().unwrap();
        assert_eq!(row.len(), 3);
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[1].clone()], b"y");
    }

    #[test]
    fn rewind_and_reread() {
        let (_file, path) = create_temp_csv("k\n1\n2\n3\n");
        let mut parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        parser.parse_header().unwrap();

        // First pass
        for _ in 0..3 {
            assert!(parser.next_row().is_ok());
        }
        assert!(matches!(parser.next_row(), Err(YatSqlError::EndOfFile)));

        // Rewind
        parser.rewind().unwrap();

        // Second pass should read same rows
        let buffer_ptr = parser.buffer().as_ptr();
        let buffer_len = parser.buffer().len();
        let row = parser.next_row().unwrap();
        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
        assert_eq!(&buffer[row[0].clone()], b"1");
    }

    #[test]
    fn file_not_found() {
        let result = DelimitedFileParser::open("/nonexistent/path.csv", FileFormat::Csv, true);
        assert!(matches!(result, Err(YatSqlError::FileNotFound(_))));
    }

    #[test]
    fn empty_header() {
        let (_file, path) = create_temp_csv("\n1,2\n");
        let mut parser = DelimitedFileParser::open(&path, FileFormat::Csv, true).unwrap();
        assert!(matches!(
            parser.parse_header(),
            Err(YatSqlError::InvalidFormat(_))
        ));
    }
}
