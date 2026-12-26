use std::fmt;

#[derive(Debug, Clone)]
pub enum Error {
    Bgcode(String),
    Threemf(String),
    Gcode(String),
    Compat(String),
    Weld(String),
    Preflight(String),
    Slicer(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Bgcode(msg)
            | Error::Threemf(msg)
            | Error::Gcode(msg)
            | Error::Compat(msg)
            | Error::Weld(msg)
            | Error::Preflight(msg)
            | Error::Slicer(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
