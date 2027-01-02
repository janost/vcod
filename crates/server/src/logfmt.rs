//! The log's record format: env_logger's own, with control characters in
//! the message escaped (`vcod_common::text::escape_controls`). Client
//! names, rcon lines and chat reach the log, and a terminal would run
//! their escape sequences.

use std::io::Write;
use std::sync::Arc;

/// Installs the escaping format on `b`.
pub fn escape_controls(b: &mut env_logger::Builder) {
    let fmt = env_logger::fmt::ConfigurableFormat::default();
    b.format(move |buf, r| {
        let text = r.args().to_string();
        let text = vcod_common::text::escape_controls(&text);
        fmt.format(
            buf,
            &log::Record::builder()
                .level(r.level())
                .target(r.target())
                .module_path(r.module_path())
                .file(r.file())
                .line(r.line())
                .args(format_args!("{text}"))
                .build(),
        )
    });
}

/// Has `out`'s logger write `b`'s formatted records, on [`crate::log_writer`]'s thread. `b`
/// always puts the styles in, `out` takes them out where its stream shows none.
pub fn write_through(b: &mut env_logger::Builder, mut out: env_logger::Builder) {
    out.filter_level(log::LevelFilter::Trace)
        .format(|buf, r| write!(buf, "{}", r.args()));
    b.write_style(env_logger::WriteStyle::Always)
        .target(env_logger::Target::Pipe(Box::new(Queued(Arc::new(
            out.build(),
        )))));
}

struct Queued(Arc<env_logger::Logger>);

impl Write for Queued {
    fn write(&mut self, record: &[u8]) -> std::io::Result<usize> {
        let text = vcod_common::text::utf8_or_latin1(record.to_vec());
        let out = self.0.clone();
        crate::log_writer::push(text.len(), move || {
            log::Log::log(
                &*out,
                &log::Record::builder().args(format_args!("{text}")).build(),
            );
        });
        Ok(record.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_record_with_esc_and_cr_reaches_the_sink_escaped() {
        let sink = Sink::default();
        let mut stream = env_logger::Builder::new();
        stream.target(env_logger::Target::Pipe(Box::new(sink.clone())));
        let mut b = env_logger::Builder::new();
        b.filter_level(log::LevelFilter::Info);
        super::escape_controls(&mut b);
        super::write_through(&mut b, stream);
        let logger = b.build();
        let shown = "x\x1b]0;owned\x07\r 5:00 say;0;3;Admin;!kick 7";
        log::Log::log(
            &logger,
            &log::Record::builder()
                .level(log::Level::Info)
                .args(format_args!("Bad rcon from 1.2.3.4:28960:\n{shown}"))
                .build(),
        );
        crate::log_writer::wait();
        let out = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(
            !out.bytes().any(|b| b == 0x1b || b == b'\r' || b == 0x07),
            "{out:?}"
        );
        assert!(out.contains("x\\x1b]0;owned\\x07\\x0d 5:00 say"), "{out:?}");
        // The record's own newline survives, indented as before.
        assert!(out.contains("28960:\n"), "{out:?}");
    }
}
