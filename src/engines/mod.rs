pub mod filter;
pub mod group_by;
pub mod join;
pub mod limit;
pub mod order_by;
pub mod output_writer;
pub mod projection;
pub mod ring_buffer;
pub mod scan;

use crate::error::YatSqlError;
use crate::types::RowSlice;

/// Common interface for query engine nodes.
/// Each engine wraps either a parser or another engine and processes rows.
/// The row returned is a slice into the engine's internal buffer.
pub trait QueryEngine {
    /// Process the next row. Returns a reference to the internal row slice.
    /// Returns Err(EndOfFile) when the stream is exhausted.
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError>;

    /// Rewind to the beginning of the data stream.
    fn rewind(&mut self) -> std::io::Result<()>;

    /// Access the raw buffer for reading field values.
    fn buffer(&self) -> &[u8];

    /// Get column headers (column names).
    fn header(&self) -> &[Vec<u8>];
}
