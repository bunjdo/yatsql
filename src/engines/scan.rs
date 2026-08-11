use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crate::engines::ring_buffer::RingBuffer;
use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::parsers::FileParser;
use crate::types::RowSlice;

const BUFFER_CAPACITY: usize = 1024 * 1024 * 4;

pub struct ScanEngine {
    header: Vec<Vec<u8>>,
    buffer: Arc<RingBuffer>,
    worker: Option<JoinHandle<()>>,
    current_serialized: Vec<u8>,
    row_buffer: RowSlice,
    done: bool,
}

impl ScanEngine {
    pub fn new<P: FileParser + Send + 'static>(mut parser: P) -> Result<Self, YatSqlError> {
        let header = parser.parse_header()?.to_vec();
        let ring = RingBuffer::new(BUFFER_CAPACITY);
        let ring_clone = ring.clone();

        let worker = thread::spawn(move || {
            let buffer_ptr = parser.buffer().as_ptr();
            let buffer_len = parser.buffer().len();
            loop {
                match parser.next_row() {
                    Ok(row) => {
                        let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
                        let mut serialized = Vec::new();
                        for (i, range) in row.iter().enumerate() {
                            if i > 0 {
                                serialized.push(0);
                            }
                            serialized.extend_from_slice(&buffer[range.start..range.end]);
                        }
                        let len = serialized.len() as u32;
                        ring_clone.write(&len.to_le_bytes());
                        ring_clone.write(&serialized);
                    }
                    Err(YatSqlError::EndOfFile) => {
                        let len: u32 = 0;
                        ring_clone.write(&len.to_le_bytes());
                        break;
                    }
                    Err(_) => {
                        let len: u32 = 0;
                        ring_clone.write(&len.to_le_bytes());
                        break;
                    }
                }
            }
        });

        Ok(ScanEngine {
            header,
            buffer: ring,
            worker: Some(worker),
            current_serialized: vec![0u8; 1024 * 16],
            row_buffer: RowSlice::new(),
            done: false,
        })
    }

    pub fn column_index(&self, column_name: &[u8]) -> Option<usize> {
        self.header.iter().position(|h| h.as_slice() == column_name)
    }
}

impl QueryEngine for ScanEngine {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        if self.done {
            return Err(YatSqlError::EndOfFile);
        }

        let mut len_buf = [0u8; 4];
        self.buffer.read(&mut len_buf);
        let len = u32::from_le_bytes(len_buf);

        if len == 0 {
            self.done = true;
            return Err(YatSqlError::EndOfFile);
        }

        let len = len as usize;
        if self.current_serialized.len() < len {
            self.current_serialized.resize(len, 0);
        }
        self.buffer.read(&mut self.current_serialized[..len]);

        self.row_buffer.clear();
        let mut start = 0;
        for (i, &byte) in self.current_serialized[..len].iter().enumerate() {
            if byte == 0 {
                self.row_buffer.push(start..i);
                start = i + 1;
            }
        }
        self.row_buffer.push(start..len);

        Ok(&self.row_buffer)
    }

    fn rewind(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::new(std::io::ErrorKind::Other, "ScanEngine does not support rewind"))
    }

    fn buffer(&self) -> &[u8] {
        &self.current_serialized
    }

    fn header(&self) -> &[Vec<u8>] {
        &self.header
    }
}

impl Drop for ScanEngine {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
