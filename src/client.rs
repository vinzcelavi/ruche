//! The client side of the daemon's socket.

use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;

use crate::protocol::{ClientMessage, ServerMessage, read_frame, write_frame};

pub struct Connection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Connection {
    pub fn connect(socket_path: &Path) -> io::Result<Connection> {
        let stream = UnixStream::connect(socket_path)?;
        Ok(Connection {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
        })
    }

    pub fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        write_frame(&mut self.writer, message)
    }

    /// Blocks for the next message; `Ok(None)` when the daemon hung up.
    pub fn recv(&mut self) -> io::Result<Option<ServerMessage>> {
        read_frame(&mut self.reader)
    }

    /// The underlying stream, to set timeouts or shut it down.
    pub fn stream(&self) -> &UnixStream {
        &self.writer
    }
}
