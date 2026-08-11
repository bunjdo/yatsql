use std::collections::HashMap;

use crate::engines::QueryEngine;
use crate::error::YatSqlError;
use crate::types::RowSlice;

#[derive(Debug, Clone)]
pub enum AggregateFunction {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

pub struct GroupByEngine {
    inner: Box<dyn QueryEngine>,
    group_column_indices: Vec<usize>,
    aggregates: Vec<(AggregateFunction, usize)>, // (function, column_index)
    result_rows: Vec<Vec<u8>>,
    current_index: usize,
    current_serialized: Vec<u8>,
    row_buffer: RowSlice,
    output_header: Vec<Vec<u8>>,
}

impl GroupByEngine {
    pub fn new(
        inner: Box<dyn QueryEngine>,
        group_column_indices: Vec<usize>,
        aggregates: Vec<(AggregateFunction, usize)>,
    ) -> Result<Self, YatSqlError> {
        let mut engine = GroupByEngine {
            inner,
            group_column_indices,
            aggregates,
            result_rows: Vec::new(),
            current_index: 0,
            current_serialized: Vec::new(),
            row_buffer: RowSlice::new(),
            output_header: Vec::new(),
        };
        engine.execute()?;
        Ok(engine)
    }

    fn execute(&mut self) -> Result<(), YatSqlError> {
        let buffer_ptr = self.inner.buffer().as_ptr();
        let buffer_len = self.inner.buffer().len();

        // key -> (Vec<(aggregate_values_with_group_keys)>)
        type GroupKey = Vec<u8>;
        type SingleRow = Vec<Vec<u8>>;
        let mut groups: HashMap<GroupKey, Vec<SingleRow>> = HashMap::new();

        loop {
            match self.inner.next_row() {
                Ok(row) => {
                    let buffer = unsafe { std::slice::from_raw_parts(buffer_ptr, buffer_len) };
                    let mut key = Vec::new();
                    for (i, &col_index) in self.group_column_indices.iter().enumerate() {
                        if i > 0 {
                            key.push(0);
                        }
                        key.extend_from_slice(
                            &buffer[row[col_index].start..row[col_index].end],
                        );
                    }
                    let mut row_fields = Vec::new();
                    for range in row.iter() {
                        row_fields.push(buffer[range.start..range.end].to_vec());
                    }
                    groups.entry(key).or_default().push(row_fields);
                }
                Err(YatSqlError::EndOfFile) => break,
                Err(error) => return Err(error),
            }
        }

        for (key, rows) in &groups {
            let mut serialized = key.clone();
            for (agg_fn, col_index) in &self.aggregates {
                serialized.push(0);
                let agg_value = Self::compute_aggregate(agg_fn, rows.as_slice(), *col_index);
                serialized.extend_from_slice(agg_value.as_bytes());
            }
            self.result_rows.push(serialized);
        }

        // Build output header
        let inner_header = self.inner.header();
        for &i in &self.group_column_indices {
            self.output_header.push(inner_header[i].clone());
        }
        for (agg_fn, col_index) in &self.aggregates {
            let col_name = inner_header[*col_index].clone();
            let prefix: &[u8] = match agg_fn {
                AggregateFunction::Count => b"count_",
                AggregateFunction::Sum => b"sum_",
                AggregateFunction::Avg => b"avg_",
                AggregateFunction::Min => b"min_",
                AggregateFunction::Max => b"max_",
            };
            let mut name = prefix.to_vec();
            name.extend_from_slice(&col_name);
            self.output_header.push(name);
        }

        Ok(())
    }

    fn compute_aggregate(agg_fn: &AggregateFunction, rows: &[Vec<Vec<u8>>], col_index: usize) -> String {
        match agg_fn {
            AggregateFunction::Count => rows.len().to_string(),
            AggregateFunction::Sum | AggregateFunction::Avg => {
                let mut sum = 0.0;
                let mut count = 0;
                for row in rows {
                    if let Some(val) = row.get(col_index) {
                        if let Ok(s) = std::str::from_utf8(val) {
                            if let Ok(n) = s.parse::<f64>() {
                                sum += n;
                                count += 1;
                            }
                        }
                    }
                }
                if matches!(agg_fn, AggregateFunction::Avg) && count > 0 {
                    (sum / count as f64).to_string()
                } else {
                    sum.to_string()
                }
            }
            AggregateFunction::Min => {
                let mut min_val: Option<f64> = None;
                for row in rows {
                    if let Some(val) = row.get(col_index) {
                        if let Ok(s) = std::str::from_utf8(val) {
                            if let Ok(n) = s.parse::<f64>() {
                                min_val = Some(min_val.map_or(n, |m| m.min(n)));
                            }
                        }
                    }
                }
                min_val.map_or("0".to_string(), |v| v.to_string())
            }
            AggregateFunction::Max => {
                let mut max_val: Option<f64> = None;
                for row in rows {
                    if let Some(val) = row.get(col_index) {
                        if let Ok(s) = std::str::from_utf8(val) {
                            if let Ok(n) = s.parse::<f64>() {
                                max_val = Some(max_val.map_or(n, |m| m.max(n)));
                            }
                        }
                    }
                }
                max_val.map_or("0".to_string(), |v| v.to_string())
            }
        }
    }
}

impl QueryEngine for GroupByEngine {
    fn next_row(&mut self) -> Result<&RowSlice, YatSqlError> {
        if self.current_index >= self.result_rows.len() {
            return Err(YatSqlError::EndOfFile);
        }
        let raw = &self.result_rows[self.current_index];
        self.current_serialized.clear();
        self.current_serialized.extend_from_slice(raw);
        self.row_buffer.clear();
        let mut start = 0;
        for (i, &byte) in raw.iter().enumerate() {
            if byte == 0 {
                self.row_buffer.push(start..i);
                start = i + 1;
            }
        }
        self.row_buffer.push(start..raw.len());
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
