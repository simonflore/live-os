// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What a panic does. The release profile unwinds (so the live app can catch a panic in its
//! brain thread and keep the sound playing), and every other thread keeps the old rule: a
//! panic aborts the whole process, so the supervisor or the host manager restarts it instead
//! of leaving it running without the thread that died.

use std::cell::Cell;

thread_local! {
    /// How many `catch` calls this thread is inside.
    static CATCHING: Cell<u32> = const { Cell::new(0) };
}

/// Installs a panic hook that prints the panic and aborts the process, unless the panicking
/// thread is named in `caught` and the panic happens inside `catch`, which takes it. A panic on
/// such a thread outside `catch` (before or after its caught loop) is caught by nothing: it
/// aborts and is reported as unhandled, like any other.
pub fn abort_unless_caught(caught: &'static [&'static str]) {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        print(info);
        let name = std::thread::current().name().map(str::to_owned);
        let survives = survives(name.as_deref(), caught, catching());
        report(info, name.as_deref().unwrap_or(""), survives);
        if !survives {
            std::process::abort();
        }
    }));
}

/// `std::panic::catch_unwind`, telling the hook that this thread takes the panic.
pub fn catch<R>(f: impl FnOnce() -> R) -> std::thread::Result<R> {
    struct Out;
    impl Drop for Out {
        fn drop(&mut self) {
            CATCHING.with(|c| c.set(c.get().saturating_sub(1)));
        }
    }
    CATCHING.with(|c| c.set(c.get() + 1));
    let _out = Out;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
}

/// This thread is inside `catch`.
pub fn catching() -> bool {
    CATCHING.with(|c| c.get() > 0)
}

/// A panic is taken (the process goes on) only on a thread named in `caught`, inside `catch`.
fn survives(thread: Option<&str>, caught: &[&str], catching: bool) -> bool {
    catching && thread.is_some_and(|n| caught.contains(&n))
}

/// The panic as a report (docs/reporting.md): queued if the player said yes to crash reports,
/// and, for a process about to abort, a note that tells whoever reaps it (superd, the plugin
/// host manager) that the panic was reported already. File I/O on the panicking thread: fine,
/// it is either the brain (not real-time) or a thread whose process aborts right after.
fn report(info: &std::panic::PanicHookInfo<'_>, thread: &str, survives: bool) {
    use crate::reports::{self, Kind, Report};
    let msg = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(panic without a message)".into());
    let process = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let mut r = Report::new(Kind::Panic, &process, &msg);
    r.thread = thread.to_string();
    r.place = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
    r.handled = survives;
    let _ = reports::queue(&reports::root(), &r);
    if !survives {
        reports::leave_panic(&reports::run_dir(), std::process::id(), &r);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_panic_survives_only_inside_a_catch_on_a_named_thread() {
        assert!(super::survives(Some("brain"), &["brain"], true));
        // The brain thread outside its caught loop: nothing catches it, so it is no handled panic.
        assert!(!super::survives(Some("brain"), &["brain"], false));
        assert!(!super::survives(Some("other"), &["brain"], true));
        assert!(!super::survives(None, &["brain"], true));
        assert!(!super::catching());
        assert!(super::catch(super::catching).unwrap());
        assert!(!super::catching());
        // Nested: the outer catch still holds after the inner one ends.
        assert!(super::catch(|| super::catch(|| ()).is_ok() && super::catching()).unwrap());
        assert!(!super::catching());
    }

    #[test]
    fn a_named_thread_can_catch_its_panic() {
        // Only the caught side: the abort side would end the test process.
        super::abort_unless_caught(&["caught"]);
        let r = std::thread::Builder::new()
            .name("caught".into())
            .spawn(|| super::catch(|| panic!("boom")).is_err())
            .unwrap()
            .join()
            .unwrap();
        assert!(r);
    }
}
