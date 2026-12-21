//! FUSET-05: a signal reaches the stop callback (its own test binary, because
//! signal handlers are global to the process).

use std::sync::mpsc;
use std::time::Duration;

#[test]
fn a_signal_calls_the_stop_callback_and_ignored_signals_stay_ignored() {
    // An ignored signal (nohup, SIGINT in a background job) stays ignored.
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };

    let (tx, rx) = mpsc::channel();
    slicefs_cli::signals::install(move |sig| {
        tx.send(sig).unwrap();
        Vec::new()
    })
    .unwrap();

    unsafe { libc::raise(libc::SIGHUP) };
    unsafe { libc::raise(libc::SIGTERM) };
    let got = rx.recv_timeout(Duration::from_secs(5)).expect("the stop callback did not run");
    assert_eq!(got, libc::SIGTERM, "SIGHUP was ignored at start, so SIGTERM comes first");
    // The callback ran once: SIGHUP was raised first, so a handler of it
    // would have come before SIGTERM. SIGHUP stays ignored: `install` put no
    // handler on it. (A second stop signal exits the process; it does not
    // call the callback again.)
    // SAFETY: a zeroed sigaction is a valid value to read the action into.
    let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: reads the action of SIGHUP; the pointers are valid.
    assert_eq!(unsafe { libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut old) }, 0, "sigaction of SIGHUP");
    assert_eq!(old.sa_sigaction, libc::SIG_IGN, "SIGHUP stays ignored");
}
