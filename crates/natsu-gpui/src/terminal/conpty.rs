//! Compatibility with the initial device attributes query from OpenConsole.
use alacritty_terminal::event::Event;

#[derive(Default)]
pub(super) enum Startup {
    #[default]
    Initial,
    AfterWakeup,
    Finished,
}

impl Startup {
    pub(super) fn handle(&mut self, batch: &mut [Event]) {
        for event in batch {
            match (&*self, event) {
                (Self::Finished, _) => break,
                // OpenConsole sends CSI 1 t then CSI c. If the reads split
                // between them, Alacritty emits one redraw before DA1.
                (Self::Initial, Event::Wakeup) => *self = Self::AfterWakeup,
                (_, Event::PtyWrite(reply)) if reply == "\x1b[?6c" => {
                    // Some ConPTY builds wait three seconds on the VT102 answer.
                    // Report VT level 1 without claiming optional features.
                    *reply = "\x1b[?61c".into();
                    *self = Self::Finished;
                }
                _ => *self = Self::Finished,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(startup: &mut Startup, text: &str) -> String {
        let mut event = Event::PtyWrite(text.into());
        startup.handle(std::slice::from_mut(&mut event));
        let Event::PtyWrite(text) = event else {
            panic!("expected a PTY reply");
        };
        text
    }

    #[test]
    fn opening_da1_is_adapted_once_per_terminal() {
        for _ in 0..2 {
            let mut startup = Startup::default();
            assert_eq!(reply(&mut startup, "\x1b[?6c"), "\x1b[?61c");
            assert_eq!(reply(&mut startup, "\x1b[?6c"), "\x1b[?6c");
        }
    }

    #[test]
    fn split_probe_works_across_and_within_batches() {
        let mut startup = Startup::default();
        startup.handle(&mut [Event::Wakeup]);
        assert_eq!(reply(&mut startup, "\x1b[?6c"), "\x1b[?61c");

        let mut batch = [Event::Wakeup, Event::PtyWrite("\x1b[?6c".into())];
        Startup::default().handle(&mut batch);
        assert!(matches!(&batch[1], Event::PtyWrite(s) if s == "\x1b[?61c"));
    }

    #[test]
    fn other_opening_events_leave_normal_protocol_intact() {
        let mut startup = Startup::default();
        startup.handle(&mut [Event::Wakeup, Event::Wakeup]);
        assert_eq!(reply(&mut startup, "\x1b[?6c"), "\x1b[?6c");
        for text in ["\x1b[1;1R", "\x1b[>0;2600;1c", "\x1b[?6cother"] {
            let mut startup = Startup::default();
            assert_eq!(reply(&mut startup, text), text);
            assert_eq!(reply(&mut startup, "\x1b[?6c"), "\x1b[?6c");
        }
    }
}
