//! Notes a check run prints on stderr beside its results.
//!
//! A run whose inputs have not changed since the previous one is
//! answered from that run's stored results. What it said on stderr is
//! part of what the user was told, so a note goes through here: [`say`]
//! prints it and keeps it for the stored run to print again, and
//! [`say_once`] prints one that describes this run only (a file that
//! could not be read, a runtime that did not answer) and marks the run
//! as one whose results must not be stored.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
static TRANSIENT: AtomicBool = AtomicBool::new(false);

/// Print `note` on stderr; a run answered from this one's stored
/// results prints it again.
pub fn say(note: impl Into<String>) {
    let note = note.into();
    eprintln!("{note}");
    if let Ok(mut said) = SAID.lock() {
        said.push(note);
    }
}

/// Print `note` on stderr. It describes something that may not hold on
/// the next run, so this run's results are not stored.
pub fn say_once(note: impl AsRef<str>) {
    eprintln!("{}", note.as_ref());
    TRANSIENT.store(true, Ordering::Relaxed);
}

/// The notes [`say`] printed since position `from` (see [`mark`]), in
/// order.
pub fn said_since(from: usize) -> Vec<String> {
    SAID.lock()
        .map(|said| said.get(from..).unwrap_or_default().to_vec())
        .unwrap_or_default()
}

/// How many notes [`say`] has printed so far.
pub fn mark() -> usize {
    SAID.lock().map(|said| said.len()).unwrap_or(0)
}

/// Whether [`say_once`] printed anything in this process.
pub fn said_something_once() -> bool {
    TRANSIENT.load(Ordering::Relaxed)
}
