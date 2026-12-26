//! Plain TCP connections, for RTT servers and Modbus TCP devices.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::connection::Port;

const IDLE: Duration = Duration::from_millis(5);

/// Not blocking, because short read timeouts are rounded up a lot on Windows.
struct TcpPort(TcpStream);

/// `what` names the other side in error messages.
pub fn open(server: &str, what: &str) -> Result<Box<dyn Port>, String> {
    let addresses = server.to_socket_addrs().map_err(|e| format!("Cannot find {server}: {e}"))?;
    let mut problem = format!("Cannot find {server}");
    // localhost is both IPv6 and IPv4, and servers often listen on one of them.
    for address in addresses {
        match TcpStream::connect_timeout(&address, Duration::from_secs(2)) {
            Ok(stream) => {
                stream.set_nonblocking(true).and_then(|()| stream.set_nodelay(true)).map_err(|e| e.to_string())?;
                return Ok(Box::new(TcpPort(stream)));
            }
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::TimedOut) => {
                problem = format!("No {what} at {server}");
            }
            Err(e) => problem = format!("Cannot connect to {server}: {e}"),
        }
    }
    Err(problem)
}

impl Port for TcpPort {}

impl Read for TcpPort {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let result = self.0.read(buffer);
        if result.as_ref().is_err_and(|e| e.kind() == ErrorKind::WouldBlock) {
            std::thread::sleep(IDLE);
        }
        result
    }
}

impl Write for TcpPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
