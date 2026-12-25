//! Why a join, or the connection it made, ended: one sentence a player can
//! act on, the same in every game.

/// The `Display` is for the error popup, which localizes an `EXE_*` key. The
/// detail it leaves out ([`JoinError::BadData`]'s) goes to the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinError {
    /// No answer to the challenge or the connect from this address.
    NoAnswer(String),
    /// This address took the connect and sent no gamestate.
    NoGamestate(String),
    /// The server went on waiting for the authorize server's word on the key.
    KeyNotChecked,
    /// `cl_timeout` without a packet.
    TimedOut,
    /// The server acknowledges no reliable command.
    Overflow,
    /// What did not parse, for the log.
    BadData(String),
    Download {
        file: String,
        why: String,
    },
    /// Each file that landed brought another one to fetch.
    FilesChanging,
    /// The server's (or the engine's) own text or key.
    Refused(String),
}

impl JoinError {
    pub fn download(file: impl Into<String>, why: impl std::fmt::Display) -> Self {
        JoinError::Download {
            file: file.into(),
            why: why.to_string(),
        }
    }
}

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JoinError::NoAnswer(address) => write!(
                f,
                "{address} does not answer. The server may be down, the address wrong or a \
                 firewall in the way."
            ),
            JoinError::NoGamestate(address) => write!(
                f,
                "{address} accepted the connection but sent no game data. Try again."
            ),
            JoinError::KeyNotChecked => f.write_str(
                "The server could not check your CD key. Try again later or pick another server.",
            ),
            JoinError::TimedOut => f.write_str("EXE_ERR_SERVER_TIMEOUT"),
            JoinError::Overflow => {
                f.write_str("Connection lost: the server stopped answering commands.")
            }
            JoinError::BadData(_) => f.write_str(
                "The server sent data vcod cannot read. Please report this with the log.",
            ),
            JoinError::Download { file, why } => {
                write!(
                    f,
                    "Could not download {file}: {}.",
                    why.trim_end_matches('.')
                )
            }
            JoinError::FilesChanging => {
                f.write_str("The server's files keep changing; the download never finished.")
            }
            JoinError::Refused(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for JoinError {}
