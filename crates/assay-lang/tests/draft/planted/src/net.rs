//! A public module with a function that uses the network and the clock.

pub fn ping(host: &str) -> bool {
    let started = std::time::Instant::now();
    let ok = std::net::TcpStream::connect((host, 80)).is_ok();
    let _ = started.elapsed();
    ok
}

pub fn pure(a: u32, b: u32) -> u32 {
    a + b
}

/// Its only `std` type is in a signature.
pub fn wait(d: &std::time::Instant) -> bool {
    d.elapsed().as_secs() > 0
}

/// Taken by value: the tests pass a reference, so it is a comment.
pub fn take(host: String) -> bool {
    !host.is_empty()
}
