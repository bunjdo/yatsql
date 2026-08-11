use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Condvar;

pub struct RingBuffer {
    buffer: UnsafeCell<Vec<u8>>,
    capacity: usize,
    read_pos: UnsafeCell<usize>,
    write_pos: UnsafeCell<usize>,
    filled: UnsafeCell<usize>,
    mu: Mutex<()>,
    not_full: Condvar,
    not_empty: Condvar,
}

unsafe impl Send for RingBuffer {}
unsafe impl Sync for RingBuffer {}

impl RingBuffer {
    pub fn new(capacity: usize) -> Arc<Self> {
        Arc::new(RingBuffer {
            buffer: UnsafeCell::new(vec![0u8; capacity]),
            capacity,
            read_pos: UnsafeCell::new(0),
            write_pos: UnsafeCell::new(0),
            filled: UnsafeCell::new(0),
            mu: Mutex::new(()),
            not_full: Condvar::new(),
            not_empty: Condvar::new(),
        })
    }

    pub fn write(&self, data: &[u8]) {
        let mut guard = self.mu.lock().unwrap();
        let mut offset = 0;
        while offset < data.len() {
            while unsafe { *self.filled.get() } == self.capacity {
                guard = self.not_full.wait(guard).unwrap();
            }
            let available = self.capacity - unsafe { *self.filled.get() };
            let to_write = std::cmp::min(available, data.len() - offset);
            let buf = unsafe { &mut *self.buffer.get() };
            let wp = unsafe { *self.write_pos.get() };
            let end = wp + to_write;
            if end <= self.capacity {
                buf[wp..end].copy_from_slice(&data[offset..offset + to_write]);
            } else {
                let first_part = self.capacity - wp;
                buf[wp..].copy_from_slice(&data[offset..offset + first_part]);
                buf[..end - self.capacity].copy_from_slice(&data[offset + first_part..offset + to_write]);
            }
            unsafe { *self.write_pos.get() = (wp + to_write) % self.capacity; }
            unsafe { *self.filled.get() += to_write; }
            offset += to_write;
            self.not_empty.notify_one();
        }
    }

    pub fn read(&self, buf: &mut [u8]) -> usize {
        let mut guard = self.mu.lock().unwrap();
        while unsafe { *self.filled.get() } == 0 {
            guard = self.not_empty.wait(guard).unwrap();
        }
        let to_read = std::cmp::min(unsafe { *self.filled.get() }, buf.len());
        let rp = unsafe { *self.read_pos.get() };
        let internal_buf = unsafe { &*self.buffer.get() };
        let end = rp + to_read;
        if end <= self.capacity {
            buf[..to_read].copy_from_slice(&internal_buf[rp..end]);
        } else {
            let first_part = self.capacity - rp;
            buf[..first_part].copy_from_slice(&internal_buf[rp..]);
            buf[first_part..to_read].copy_from_slice(&internal_buf[..end - self.capacity]);
        }
        unsafe { *self.read_pos.get() = (rp + to_read) % self.capacity; }
        unsafe { *self.filled.get() -= to_read; }
        self.not_full.notify_one();
        to_read
    }
}
