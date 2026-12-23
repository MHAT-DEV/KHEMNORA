//! Shared helpers for integration tests that talk to a local HTTP stub.

use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// Waits until a freshly bound loopback listener accepts connections.
///
/// WSL2 can refuse the first connect attempts right after `listen()` even
/// though the listener is valid; the same probe succeeds on Windows and in a
/// VMware Ubuntu VM. Stub servers ignore these empty probe connections, so
/// retrying here waits for the platform instead of hiding a product failure.
pub fn wait_for_listener(address: SocketAddr) {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(5);
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        match TcpStream::connect_timeout(&address, Duration::from_millis(200)) {
            Ok(stream) => {
                drop(stream);
                return;
            }
            Err(error) => {
                if Instant::now() >= deadline {
                    panic!(
                        "local stub at {address} never accepted a connection after {attempts} attempts in {:?}: {error}",
                        started.elapsed()
                    );
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
