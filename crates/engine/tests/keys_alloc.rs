// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The keys router does not allocate after `Router::new`: it runs on the render thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use engine::keys::Router;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
            }
        });
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
            }
        });
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static A: Counting = Counting;


#[test]
fn route_does_not_allocate() {
    let mut r = Router::new(&[vec![0, 1], vec![2], vec![1, 3], vec![4]]);
    let mut sink = 0usize;
    let mut out = |s: usize, m: [u8; 3]| sink = sink.wrapping_add(s + m[1] as usize);
    COUNTING.with(|c| c.set(true));
    for i in 0..10_000u32 {
        let n = (i % 128) as u8;
        let ch = (i % 16) as u8;
        let msg = match i % 7 {
            0 => [0x90 | ch, n, 100],
            1 => [0x80 | ch, n, 0],
            2 => [0xB0 | ch, 64, if i % 2 == 0 { 127 } else { 0 }],
            3 => [0xE0 | ch, 0, n],
            4 => [0xB0 | ch, 1, n],
            5 => [0xA0 | ch, n, 10],
            _ => [0x90 | ch, n, 0],
        };
        r.route(msg, &mut out);
        if i % 997 == 0 {
            r.next(&mut out);
        }
        if i % 1499 == 0 {
            r.panic(&mut out);
        }
    }
    COUNTING.with(|c| c.set(false));
    assert_eq!(ALLOCS.with(|a| a.get()), 0, "the router allocated");
    assert!(sink > 0);
}
