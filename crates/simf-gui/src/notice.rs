//! What is said outside the window: before it opens, as it closes, and when SimF fails.

/// Says `text` where it can be read: on the console, if the program has one or its output goes
/// somewhere, and else in a box. (On Windows, only a debug build has a console of its own.)
pub fn say(text: &str, error: bool) {
    if error {
        eprintln!("{text}");
    } else {
        println!("{text}");
    }
    if !heard(error) {
        show(text, error);
    }
}

/// Whether what is written to the standard error or output goes anywhere.
fn heard(error: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        let handle = if error {
            std::io::stderr().as_raw_handle()
        } else {
            std::io::stdout().as_raw_handle()
        };
        !handle.is_null()
    }
    #[cfg(not(windows))]
    {
        let _ = error;
        true
    }
}

/// The title of the box, which no window of SimF's has.
const TITLE: &str = "SimF message";

fn show(text: &str, error: bool) {
    let level = if error {
        rfd::MessageLevel::Error
    } else {
        rfd::MessageLevel::Info
    };
    rfd::MessageDialog::new()
        .set_title(TITLE)
        .set_level(level)
        .set_description(text)
        .show();
}

/// From now on, a fault that ends SimF is said before it goes, and not only on a console that
/// may not be there. To be called on the window's thread: one that ends another thread is told by
/// who waits for that thread.
pub fn say_faults() {
    let before = std::panic::take_hook();
    let window = std::thread::current().id();
    std::panic::set_hook(Box::new(move |fault| {
        before(fault);
        if std::thread::current().id() != window || heard(true) {
            return;
        }
        let text = format!(
            "SimF has a fault and has to close. What was not saved is lost.\n\n{fault}\n\nPlease \
             tell us, with this text and what you were doing:\n\
             https://github.com/M1STERS/SimF/issues"
        );
        // On a thread of its own: a box runs the window's messages, and the window is broken.
        let shown = std::thread::spawn(move || show(&text, true));
        let _ = shown.join();
    }));
}
