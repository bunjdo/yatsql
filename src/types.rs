#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileFormat {
    Csv,
    Tsv,
}

impl FileFormat {
    pub fn delimiter(&self) -> u8 {
        match self {
            FileFormat::Csv => b',',
            FileFormat::Tsv => b'\t',
        }
    }

    pub fn from_path(path: &str) -> Self {
        if path.ends_with(".tsv") || path.ends_with(".tab") {
            FileFormat::Tsv
        } else {
            FileFormat::Csv
        }
    }
}

/// A row from a file is represented as a slice of byte ranges into the raw buffer.
/// Each range points to a field value within the buffer.
pub type RowSlice = Vec<std::ops::Range<usize>>;
