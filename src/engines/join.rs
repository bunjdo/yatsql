use std::collections::HashMap;

use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::types::RowSlice;

pub struct JoinEngine {
    left: Box<dyn QueryEngine>,
    right: Box<dyn QueryEngine>,
    left_key_index: usize,
    right_key_index: usize,
    joined_rows: Vec<Vec<u8>>,
    current_index: usize,
    current_serialized: Vec<u8>,
    row_buffer: RowSlice,
    output_header: Vec<Vec<u8>>,
}

impl JoinEngine {
    pub fn new(
        left: Box<dyn QueryEngine>,
        right: Box<dyn QueryEngine>,
        left_key_index: usize,
        right_key_index: usize,
    ) -> Result<Self, YatSqlError> {
        let mut engine = JoinEngine {
            left,
            right,
            left_key_index,
            right_key_index,
            joined_rows: Vec::new(),
            current_index: 0,
            current_serialized: Vec::new(),
            row_buffer: RowSlice::new(),
            output_header: Vec::new(),
        };
        engine.execute()?;
        if !engine.joined_rows.is_empty() {
            let raw = engine.joined_rows[0].clone();
            engine.deserialize_row(&raw);
            engine.current_index = 0;
        }
        Ok(engine)
    }

    fn execute(&mut self) -> Result<(), YatSqlError> {
        let right_ptr = self.right.buffer().as_ptr();
        let right_len = self.right.buffer().len();
        let mut right_map: HashMap<Vec<u8>, Vec<Vec<Vec<u8>>>> = HashMap::new();
        loop {
            match self.right.next_row() {
                Ok(row) => {
                    let buffer = unsafe { std::slice::from_raw_parts(right_ptr, right_len) };
                    let key = buffer[row[self.right_key_index].start..row[self.right_key_index].end].to_vec();
                    let row_data: Vec<Vec<u8>> = row.iter()
                        .map(|r| buffer[r.start..r.end].to_vec())
                        .collect();
                    right_map.entry(key).or_default().push(row_data);
                }
                Err(YatSqlError::EndOfFile) => break,
                Err(error) => return Err(error),
            }
        }

        let left_ptr = self.left.buffer().as_ptr();
        let left_len = self.left.buffer().len();
        loop {
            match self.left.next_row() {
                Ok(row) => {
                    let buffer = unsafe { std::slice::from_raw_parts(left_ptr, left_len) };
                    let key = buffer[row[self.left_key_index].start..row[self.left_key_index].end].to_vec();
                    if let Some(right_rows) = right_map.get(&key) {
                        for right_row in right_rows {
                            let mut serialized = Vec::new();
                            for range in row.iter() {
                                if !serialized.is_empty() { serialized.push(0); }
                                serialized.extend_from_slice(&buffer[range.start..range.end]);
                            }
                            for field in right_row {
                                serialized.push(0);
                                serialized.extend_from_slice(field);
                            }
                            self.joined_rows.push(serialized);
                        }
                    }
                }
                Err(YatSqlError::EndOfFile) => break,
                Err(error) => return Err(error),
            }
        }

        self.output_header.extend_from_slice(self.left.header());
        self.output_header.extend_from_slice(self.right.header());
        Ok(())
    }

    fn deserialize_row(&mut self, raw: &[u8]) {
        self.row_buffer.clear();
        self.current_serialized.clear();
        self.current_serialized.extend_from_slice(raw);
        let mut start = 0;
        for (i, &byte) in raw.iter().enumerate() {
            if byte == 0 {
                self.row_buffer.push(start..i);
                start = i + 1;
            }
        }
        self.row_buffer.push(start..raw.len());
    }
}

impl QueryEngine for JoinEngine {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        if self.current_index >= self.joined_rows.len() {
            return Err(YatSqlError::EndOfFile);
        }
        let raw = self.joined_rows[self.current_index].clone();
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
        &self.output_header
    }
}
