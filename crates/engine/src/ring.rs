// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A fixed-size single-producer, single-consumer queue: a MIDI input thread pushes, the render
//! thread pops. Neither side blocks or allocates; a push into a full queue is dropped.
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Ring<T: Copy, const N: usize> {
    buf: [UnsafeCell<T>; N],
    /// Next slot to write; only the producer stores it.
    head: AtomicUsize,
    /// Next slot to read; only the consumer stores it.
    tail: AtomicUsize,
}

// Safety: a slot is written only by the producer before `head` publishes it, and read only by
// the consumer after it observed that `head`; `tail` hands it back the same way.
unsafe impl<T: Copy + Send, const N: usize> Sync for Ring<T, N> {}

impl<T: Copy, const N: usize> Ring<T, N> {
    pub fn new(fill: T) -> Self {
        assert!(N >= 2, "a ring needs at least two slots");
        Ring { buf: std::array::from_fn(|_| UnsafeCell::new(fill)), head: AtomicUsize::new(0), tail: AtomicUsize::new(0) }
    }

    /// Producer side. False when the queue is full and `v` was dropped.
    pub fn push(&self, v: T) -> bool {
        let h = self.head.load(Ordering::Relaxed);
        let next = (h + 1) % N;
        if next == self.tail.load(Ordering::Acquire) {
            return false;
        }
        unsafe { *self.buf[h].get() = v };
        self.head.store(next, Ordering::Release);
        true
    }

    /// `push`, but only while more than `reserve` slots stay free: for streams that can flood the
    /// queue (aftertouch, knobs), so the rare messages that matter (Next, Prev) always fit.
    pub fn push_leaving(&self, v: T, reserve: usize) -> bool {
        let used = (self.head.load(Ordering::Relaxed) + N - self.tail.load(Ordering::Acquire)) % N;
        if N - 1 - used <= reserve {
            return false;
        }
        self.push(v)
    }

    /// Consumer side.
    pub fn pop(&self) -> Option<T> {
        let t = self.tail.load(Ordering::Relaxed);
        if t == self.head.load(Ordering::Acquire) {
            return None;
        }
        let v = unsafe { *self.buf[t].get() };
        self.tail.store((t + 1) % N, Ordering::Release);
        Some(v)
    }
}

/// Several producers into one consumer: each producer thread gets its own `Ring`, the consumer
/// drains them all. `Ring` itself has one producer; sharing one between threads corrupts it.
pub struct Fanin<T: Copy, const N: usize> {
    fill: T,
    rings: Vec<std::sync::Arc<Ring<T, N>>>,
    next: usize,
}

impl<T: Copy, const N: usize> Fanin<T, N> {
    pub fn new(fill: T) -> Self {
        Fanin { fill, rings: Vec::new(), next: 0 }
    }

    /// A ring for one more producer thread. Called before the consumer starts.
    pub fn producer(&mut self) -> std::sync::Arc<Ring<T, N>> {
        let r = std::sync::Arc::new(Ring::new(self.fill));
        self.rings.push(r.clone());
        r
    }

    /// Consumer side: the next value from any producer, taking the rings in turn.
    pub fn pop(&mut self) -> Option<T> {
        if self.rings.is_empty() {
            return None;
        }
        for _ in 0..self.rings.len() {
            let i = self.next;
            self.next = (self.next + 1) % self.rings.len();
            if let Some(v) = self.rings[i].pop() {
                return Some(v);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Ring;

    #[test]
    fn push_leaving_keeps_room_for_what_matters() {
        let r: Ring<u32, 8> = Ring::new(0);
        let mut n = 0;
        while r.push_leaving(1, 2) {
            n += 1;
        }
        assert_eq!(n, 5, "7 usable slots, 2 of them kept free");
        assert!(r.push(9) && r.push(9), "the kept room takes the important ones");
        assert!(!r.push(9));
    }
    use super::*;
    use std::sync::Arc;

    #[test]
    fn fifo_order_and_full_drops() {
        let r: Ring<u32, 4> = Ring::new(0);
        assert!(r.push(1) && r.push(2) && r.push(3));
        assert!(!r.push(4), "capacity is N - 1");
        assert_eq!(r.pop(), Some(1));
        assert!(r.push(4));
        assert_eq!((r.pop(), r.pop(), r.pop(), r.pop()), (Some(2), Some(3), Some(4), None));
    }

    #[test]
    fn crosses_threads_without_loss_or_reorder() {
        let r: Arc<Ring<u32, 64>> = Arc::new(Ring::new(0));
        let p = {
            let r = r.clone();
            std::thread::spawn(move || {
                for i in 0..100_000u32 {
                    while !r.push(i) {
                        std::hint::spin_loop();
                    }
                }
            })
        };
        let mut want = 0u32;
        while want < 100_000 {
            if let Some(v) = r.pop() {
                assert_eq!(v, want);
                want += 1;
            }
        }
        p.join().unwrap();
    }

    #[test]
    fn fanin_takes_several_producers_without_loss_or_reorder() {
        const PER: u32 = 200_000;
        let mut f: Fanin<(u8, u32), 64> = Fanin::new((0, 0));
        let producers: Vec<_> = (0..3u8)
            .map(|id| {
                let r = f.producer();
                std::thread::spawn(move || {
                    for i in 0..PER {
                        while !r.push((id, i)) {
                            std::hint::spin_loop();
                        }
                    }
                })
            })
            .collect();
        let mut want = [0u32; 3];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while want.iter().any(|&w| w < PER) {
            assert!(std::time::Instant::now() < deadline, "lost values: got {want:?}");
            if let Some((id, i)) = f.pop() {
                assert_eq!(i, want[id as usize], "producer {id} out of order");
                want[id as usize] += 1;
            }
        }
        for p in producers {
            p.join().unwrap();
        }
        assert_eq!(f.pop(), None);
    }
}
