// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Ctrl+C, for real. A test of its own process: the handler is process-wide,
//! and so is the shutdown it asks for.
#![cfg(unix)]

use kerror::ShutdownReason;

#[test]
fn a_signal_before_anything_else_asks_for_a_shutdown_and_says_why() {
    kerror::install_signal_handlers();
    assert!(!kerror::shutdown_requested());
    // SAFETY: the handler installed above only stores to atomics.
    unsafe { libc::raise(libc::SIGINT) };
    assert!(kerror::shutdown_requested());
    assert!(kerror::poll_shutdown());
    assert_eq!(kerror::shutdown_reason(), Some(ShutdownReason::Signal));
}
