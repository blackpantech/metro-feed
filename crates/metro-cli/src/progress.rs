//! The progress line of commands that fetch many feeds (`refresh`, `import`).
//!
//! The core reports its progress as events on a channel. [`run_with_line`]
//! runs the work on the calling thread and draws one `<label>: 10/50` line
//! from those events on a helper thread, rewriting it in place (`\r`).
//!
//! The caller decides whether a line is appropriate (stderr is a terminal and
//! `--json` is off) by passing a sink or not. Progress is advisory: a write
//! failure stops the line, never the work.

use std::{
    io::Write,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

/// How far the work is, as shown on the progress line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// Items done so far.
    pub completed: usize,
    /// Items to do.
    pub total: usize,
}

/// Run `work`, drawing its progress on `sink` when there is one.
///
/// `work` gets the sender to report its events on, or `None` when nothing is
/// drawn. `step` turns an event into the numbers to show.
pub fn run_with_line<E, T, W>(
    label: &str,
    sink: Option<&mut (dyn Write + Send)>,
    step: fn(&E) -> Step,
    work: W,
) -> T
where
    E: Send,
    W: FnOnce(Option<&Sender<E>>) -> T,
{
    let Some(sink) = sink else {
        return work(None);
    };

    let (sender, receiver) = mpsc::channel();
    thread::scope(|scope| {
        let renderer = scope.spawn(move || draw_line(label, &receiver, step, sink));
        let result = work(Some(&sender));
        // Ends the renderer's receive loop. As this moves the sender into the
        // closure, a panic in `work` drops it too, instead of leaving the
        // scope waiting for the renderer forever.
        drop(sender);
        // A panicked renderer does not fail the work, which is already done.
        let _ = renderer.join();
        result
    })
}

/// Draw the progress line until the sending side is dropped.
///
/// Writes `\r<label>: <completed>/<total>` after each event and a final
/// newline, so the report starts on its own line. Nothing is drawn when there
/// is nothing to do. The first write error stops drawing (the events are still
/// drained so the channel never fills up).
fn draw_line<E>(
    label: &str,
    receiver: &Receiver<E>,
    step: fn(&E) -> Step,
    sink: &mut (dyn Write + Send),
) {
    let mut drawing = true;
    let mut drew = false;
    for event in receiver {
        let Step { completed, total } = step(&event);
        if drawing && total > 0 {
            drawing = write!(sink, "\r{label}: {completed}/{total}")
                .and_then(|()| sink.flush())
                .is_ok();
            drew |= drawing;
        }
    }
    if drew {
        let _ = writeln!(sink);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, ErrorKind};

    use super::*;

    /// Report `total` steps and return a value, like a core function would.
    fn work(events: Option<&Sender<Step>>, total: usize) -> &'static str {
        if let Some(events) = events {
            for completed in 1..=total {
                events.send(Step { completed, total }).unwrap();
            }
        }
        "result"
    }

    #[test]
    fn test_line_is_rewritten_in_place_and_ended() {
        let mut sink = Vec::new();
        let result = run_with_line(
            "Working",
            Some(&mut sink),
            |step| *step,
            |events| work(events, 2),
        );
        assert_eq!(result, "result");
        assert_eq!(
            String::from_utf8(sink).unwrap(),
            "\rWorking: 1/2\rWorking: 2/2\n"
        );
    }

    #[test]
    fn test_nothing_is_drawn_without_events() {
        let mut sink = Vec::new();
        run_with_line(
            "Working",
            Some(&mut sink),
            |step| *step,
            |events| work(events, 0),
        );
        assert_eq!(sink, b"");
    }

    #[test]
    fn test_work_gets_no_sender_without_sink() {
        let has_sender = run_with_line(
            "Working",
            None,
            |step: &Step| *step,
            |events| events.is_some(),
        );
        assert!(!has_sender);
    }

    #[test]
    fn test_broken_sink_does_not_affect_the_work() {
        /// A sink that refuses every write.
        struct Broken;

        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(ErrorKind::BrokenPipe.into())
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(ErrorKind::BrokenPipe.into())
            }
        }

        let result = run_with_line(
            "Working",
            Some(&mut Broken),
            |step| *step,
            |events| work(events, 3),
        );
        assert_eq!(result, "result");
    }

    /// The line drawn before the failure is still on the terminal, so the
    /// report must not start on it.
    #[test]
    fn test_line_is_ended_when_the_sink_fails_midway() {
        /// A sink that keeps what is written and fails its second flush only.
        #[derive(Default)]
        struct FailingOnce {
            written: Vec<u8>,
            flushes: usize,
        }

        impl Write for FailingOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.written.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.flushes += 1;
                if self.flushes == 2 {
                    return Err(ErrorKind::Other.into());
                }
                Ok(())
            }
        }

        let mut sink = FailingOnce::default();
        run_with_line(
            "Working",
            Some(&mut sink),
            |step| *step,
            |events| work(events, 3),
        );
        // Drawing stops at the failure: the third step is not shown.
        assert_eq!(
            String::from_utf8(sink.written).unwrap(),
            "\rWorking: 1/3\rWorking: 2/3\n"
        );
    }
}
