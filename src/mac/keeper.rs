//! Sous macOS, pas de gardien : les terminaux s'arrêtent avec l'application.

use std::fs::File;
use std::os::unix::net::UnixStream;

pub struct Saved {
    pub link: UnixStream,
    pub pty: File,
    pub pid: i32,
    pub cols: u16,
    pub rows: u16,
    pub agent: u8,
    pub unseen: bool,
    pub screen: Vec<u8>,
}

pub fn adopt(_: &str, _: i32, _: &File) -> Option<UnixStream> {
    None
}
pub fn resume(_: &str) -> Result<Saved, bool> {
    Err(false)
}
pub fn orphans() -> Vec<String> {
    vec![]
}
pub fn leave(_: &UnixStream, _: (usize, usize), _: u8, _: bool, _: &[u8]) {}
pub fn end(_: &UnixStream) {}
pub fn main() {}
