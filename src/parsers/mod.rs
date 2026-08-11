pub mod delimited;

use crate::error::YatSqlError;
use crate::types::RowSlice;

pub const DEFAULT_BUFFER_SIZE: usize = 1024 * 1024; // 1 MB

/// Common interface for reading tabular data from files.
/// Parsers own their buffer — engines read slices from it.
pub trait FileParser {
    /// Parse and cache the header row, return column names.
    fn parse_header(&mut self) -> Result<&[Vec<u8>], YatSqlError>;

    /// Read the next row into internal buffer, return field byte ranges.
    /// Returns Err(EndOfFile) when no more rows.
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError>;

    /// Rewind to the start (after header). Skips the header line.
    fn rewind(&mut self) -> std::io::Result<()>;

    /// Get the raw buffer for reading field values via slices.
    fn buffer(&self) -> &[u8];

    /// Get a column index by name (header lookup).
    fn column_index(&self, column_name: &[u8]) -> Option<usize>;
}
