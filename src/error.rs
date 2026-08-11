use std::fmt;
use std::io;

#[derive(Debug)]
pub enum YatSqlError {
    Io(io::Error),
    EndOfFile,
    ColumnNotFound(String),
    ParseError(String),
    InvalidFormat(String),
    FileNotFound(String),
    NotReadable(String),
}

impl fmt::Display for YatSqlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            YatSqlError::Io(error) => write!(f, "I/O error: {}", error),
            YatSqlError::EndOfFile => write!(f, "End of file reached"),
            YatSqlError::ColumnNotFound(message) => write!(f, "Column not found: {}", message),
            YatSqlError::ParseError(message) => write!(f, "Parse error: {}", message),
            YatSqlError::InvalidFormat(message) => write!(f, "Invalid format: {}", message),
            YatSqlError::FileNotFound(path) => write!(f, "File not found: {}", path),
            YatSqlError::NotReadable(path) => write!(f, "File not readable: {}", path),
        }
    }
}

impl std::error::Error for YatSqlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            YatSqlError::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for YatSqlError {
    fn from(error: io::Error) -> Self {
        YatSqlError::Io(error)
    }
}
