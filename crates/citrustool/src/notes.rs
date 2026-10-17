//! Notes for the user (the lines the CLI prints to stderr). Inside [`capture`] they are collected
//! instead, so that a front end can show them.

use std::cell::RefCell;

thread_local! {
    static CAPTURES: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
}

/// Prints `line` to stderr, or adds it to the innermost [`capture`] on this thread.
pub fn note(line: impl Into<String>) {
    let line = line.into();
    let printed = CAPTURES.with(|captures| match captures.borrow_mut().last_mut() {
        Some(lines) => {
            lines.push(line.clone());
            false
        }
        None => true,
    });
    if printed {
        eprintln!("{line}");
    }
}

/// Whether notes on this thread are being collected by [`capture`].
pub fn is_capturing() -> bool {
    CAPTURES.with(|captures| !captures.borrow().is_empty())
}

/// Runs `f` and returns its result with the notes it made on this thread, in order.
pub fn capture<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            CAPTURES.with(|captures| captures.borrow_mut().pop());
        }
    }
    CAPTURES.with(|captures| captures.borrow_mut().push(Vec::new()));
    let pop = Pop;
    let result = f();
    let notes = CAPTURES.with(|captures| captures.borrow_mut().last_mut().map(std::mem::take));
    drop(pop);
    (result, notes.unwrap_or_default())
}
