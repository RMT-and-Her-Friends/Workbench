mod requirements;
mod runtime;
pub mod transport;

pub use requirements::{Assessment, Environment, Platform, host_info};
pub use runtime::{Node, installed_program, runnable};

include!(concat!(env!("OUT_DIR"), "/host-contract.rs"));
