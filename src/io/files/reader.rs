use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use crate::io::constants::{BUFFERS_COUNT, BUFFER_SIZE};
use crate::io::error::IoError;

struct ReadTask {
    buffer: Vec<u8>,
    offset: u64,
    seq: u64,
}

struct ReadResult {
    buffer: Vec<u8>,
    bytes_read: usize,
    seq: u64,
}

pub struct FileReader {
    file_size: u64,
    buffer_size: usize,
    next_offset: u64,
    next_seq: u64,
    expected_seq: u64,
    task_sender: Option<Sender<ReadTask>>,
    result_receiver: Receiver<ReadResult>,
    workers: Vec<JoinHandle<()>>,
    pending_results: usize,
    out_of_order: HashMap<u64, ReadResult>,
}

impl FileReader {
    pub fn open(
        path: &str,
        buffer_size: usize,
        buffers_count: usize,
    ) -> Result<Self, IoError> {
        let file = File::open(path)?;
        let file_size = file.metadata()?.len();

        let (sender, receiver) = ordered_channel::bounded::<Vec<u8>>(buffers_count);

        let (task_sender, task_receiver) = mpsc::channel::<ReadTask>();
        let (result_sender, result_receiver) = mpsc::channel::<ReadResult>();

        let task_receiver = std::sync::Arc::new(std::sync::Mutex::new(task_receiver));

        let mut workers = Vec::with_capacity(buffers_count);
        for _ in 0..buffers_count {
            let file = file.try_clone()?;
            let task_rx = task_receiver.clone();
            let result_tx = result_sender.clone();

            let handle = thread::spawn(move || {
                loop {
                    let task = {
                        let rx = task_rx.lock().unwrap();
                        rx.recv()
                    };

                    match task {
                        Ok(mut task) => {
                            let bytes_read = file
                                .read_at(&mut task.buffer, task.offset)
                                .unwrap_or(0);

                            if result_tx
                                .send(ReadResult {
                                    buffer: task.buffer,
                                    bytes_read,
                                    seq: task.seq,
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
            workers.push(handle);
        }

        let mut reader = FileReader {
            file_size,
            buffer_size,
            next_offset: 0,
            next_seq: 0,
            expected_seq: 0,
            task_sender: Some(task_sender),
            result_receiver,
            workers,
            pending_results: 0,
            out_of_order: HashMap::new(),
        };

        for _ in 0..buffers_count {
            if !reader.dispatch_next_read() {
                break;
            }
        }

        Ok(reader)
    }

    fn dispatch_next_read(&mut self) -> bool {
        if self.next_offset >= self.file_size {
            return false;
        }

        let Some(ref sender) = self.task_sender else {
            return false;
        };

        let buffer = vec![0u8; self.buffer_size];
        let task = ReadTask {
            buffer,
            offset: self.next_offset,
            seq: self.next_seq,
        };

        self.next_offset += self.buffer_size as u64;
        self.next_seq += 1;
        self.pending_results += 1;

        sender.send(task).is_ok()
    }

    fn get_next_result(&mut self) -> Option<ReadResult> {
        if let Some(result) = self.out_of_order.remove(&self.expected_seq) {
            return Some(result);
        }

        while self.pending_results > 0 {
            match self.result_receiver.recv() {
                Ok(result) => {
                    if result.seq == self.expected_seq {
                        return Some(result);
                    }
                    self.out_of_order.insert(result.seq, result);
                }
                Err(_) => {
                    self.pending_results = 0;
                    return None;
                }
            }
        }
        None
    }
}

impl Iterator for FileReader {
    type Item = Result<Vec<u8>, IoError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.pending_results == 0 {
            return None;
        }

        let result = self.get_next_result()?;
        self.pending_results -= 1;
        self.expected_seq += 1;

        self.dispatch_next_read();

        if result.bytes_read == 0 {
            return self.next();
        }

        let mut buffer = result.buffer;
        buffer.truncate(result.bytes_read);
        Some(Ok(buffer))
    }
}

impl Drop for FileReader {
    fn drop(&mut self) {
        self.task_sender.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn create_temp_file(content: &[u8]) -> NamedTempFile {
        let mut file = NamedTempFile::new().expect("Failed to create temp file");
        file.write_all(content).expect("Failed to write to temp file");
        file
    }

    #[test]
    fn test_read_small_file() {
        let content = b"Hello, World!";
        let file = create_temp_file(content);
        let path = file.path().to_str().unwrap();

        let reader = FileReader::open(path, 64, 2).unwrap();
        let chunks: Vec<_> = reader.map(|r| r.unwrap()).collect();

        assert_eq!(chunks.len(), 1);
        assert_eq!(&chunks[0], content);
    }

    #[test]
    fn test_read_chunked() {
        let content = b"0123456789ABCDEF";
        let file = create_temp_file(content);
        let path = file.path().to_str().unwrap();

        let reader = FileReader::open(path, 4, 2).unwrap();
        let chunks: Vec<_> = reader.map(|r| r.unwrap()).collect();

        assert_eq!(chunks.len(), 4);
        assert_eq!(&chunks[0], b"0123");
        assert_eq!(&chunks[1], b"4567");
        assert_eq!(&chunks[2], b"89AB");
        assert_eq!(&chunks[3], b"CDEF");
    }

    #[test]
    fn test_read_empty_file() {
        let file = create_temp_file(b"");
        let path = file.path().to_str().unwrap();

        let reader = FileReader::open(path, 64, 2).unwrap();
        let chunks: Vec<_> = reader.collect::<Vec<_>>();

        assert_eq!(chunks.len(), 0);
    }

    #[test]
    fn test_buffer_ownership_transfer() {
        let content = b"test data for ownership";
        let file = create_temp_file(content);
        let path = file.path().to_str().unwrap();

        let reader = FileReader::open(path, 64, 2).unwrap();

        for chunk in reader {
            let owned_buffer = chunk.unwrap();
            assert!(!owned_buffer.is_empty());
        }
    }

    #[test]
    fn test_with_default_options() {
        let content = b"test";
        let file = create_temp_file(content);
        let path = file.path().to_str().unwrap();

        let reader = FileReader::open(path, BUFFER_SIZE, BUFFERS_COUNT).unwrap();
        let chunks: Vec<_> = reader.map(|r| r.unwrap()).collect();

        assert_eq!(chunks.len(), 1);
        assert_eq!(&chunks[0], content);
    }
}
