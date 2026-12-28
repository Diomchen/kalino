//! A TCP connection whose reads wait a while at most, and leave it as it was when nothing came: the one way Kalino
//! polls a socket (the ears' gateway and the core's side of it). Polled is the way of the system built for.
//!
//! On Linux and macOS that is the socket's own read timeout (Timed: SO_RCVTIMEO, TcpStream::set_read_timeout), and a
//! read that timed out is harmless. On Windows it is not: Microsoft's documentation says a blocking receive that timed
//! out leaves the connection in an indeterminate state, to be closed; when bytes come as the time runs out, the
//! receive takes them and fails with os error 997 (an overlapped operation in progress), and they are lost. There the
//! socket is non-blocking (Waiting): a receive that finds nothing says so at once and leaves nothing pending, and a
//! read tries again until its wait is up. Reading on a thread of its own through a second handle of the socket
//! (try_clone) was tried first: on the Windows test machine the ears then heard no turns for minutes.

use std::cell::Cell;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

/// The way this system's sockets are polled.
#[cfg(windows)]
pub type Polled = Waiting;
#[cfg(not(windows))]
pub type Polled = Timed;

/// A connection read by the socket's own read timeout, as Kalino has always read one on Linux and macOS.
pub struct Timed(TcpStream);

impl Timed {
    /// `socket`, each read waiting `wait` at most (None: until something comes or the connection ends).
    pub fn new(socket: TcpStream, wait: Option<Duration>) -> io::Result<Timed> {
        let _ = socket.set_read_timeout(wait);
        Ok(Timed(socket))
    }

    /// How long a read waits from now on (None: until something comes).
    pub fn set_wait(&mut self, wait: Option<Duration>) {
        let _ = self.0.set_read_timeout(wait);
    }

    /// How long a write may take (None: as long as it takes).
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(timeout)
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

const TRY: Duration = Duration::from_millis(1);       // how often a read or a write that would block is tried again

/// A connection set non-blocking and read and written on the caller's thread (see the module): a read that finds
/// nothing tries again every TRY until its wait is up, then is WouldBlock; a write that would block tries again until it
/// is written, or its timeout is up (TimedOut). No timeout is ever set on the socket itself.
pub struct Waiting {
    socket: TcpStream,
    wait: Option<Duration>,
    write_timeout: Cell<Option<Duration>>,
}

impl Waiting {
    /// `socket`, each read waiting `wait` at most (None: until something comes or the connection ends), each write as
    /// long as the socket's write timeout was (which is taken off it).
    pub fn new(socket: TcpStream, wait: Option<Duration>) -> io::Result<Waiting> {
        let write_timeout = socket.write_timeout()?;
        socket.set_read_timeout(None)?;
        socket.set_write_timeout(None)?;
        socket.set_nonblocking(true)?;
        Ok(Waiting { socket, wait, write_timeout: Cell::new(write_timeout) })
    }

    /// How long a read waits from now on (None: until something comes).
    pub fn set_wait(&mut self, wait: Option<Duration>) {
        self.wait = wait;
    }

    /// How long a write may take (None: as long as it takes).
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.write_timeout.set(timeout);
        Ok(())
    }
}

/// `step` tried until it does not find the socket would block, once more every TRY; past `within`, `late` instead. An
/// error of the kind a read that found nothing has is the socket's own error, never taken for that: it is another.
fn again(within: Option<Duration>, late: io::ErrorKind, mut step: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
    let until = within.map(|w| Instant::now() + w);
    loop {
        match step() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(io::Error::other(e.to_string())),
            done => return done,
        }
        if until.is_some_and(|u| Instant::now() >= u) {
            return Err(late.into());
        }
        thread::sleep(TRY);
    }
}

impl Read for Waiting {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let socket = &self.socket;
        again(self.wait, io::ErrorKind::WouldBlock, || (&*socket).read(buf))
    }
}

impl Write for Waiting {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let socket = &self.socket;
        again(self.write_timeout.get(), io::ErrorKind::TimedOut, || (&*socket).write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.socket).flush()
    }
}
