//! Operating-system boundaries. No shell interpolation of user-supplied paths.
pub mod transport;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

pub fn surface_base() -> Option<&'static str> {
    cfg!(windows).then_some("http://rmtui.localhost/")
}
