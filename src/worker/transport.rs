//! Nonblocking protocol I/O. One deadline covers serialization, writes and reads;
//! no helper thread can outlive a retired worker.
use super::stopped;
use anyhow::Result;
use serde_json::Value;
use std::{
    io::{self, BufWriter, Read, Write},
    os::fd::{AsRawFd, RawFd},
    process::{ChildStdin, ChildStdout},
    time::{Duration, Instant},
};

const MAX_LINE: usize = 16 * 1024 * 1024;

pub(super) struct Deadline {
    start: Instant,
    timeout: Duration,
}

impl Deadline {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            start: Instant::now(),
            timeout,
        }
    }

    fn remaining(&self) -> io::Result<Duration> {
        let remaining = self.timeout.saturating_sub(self.start.elapsed());
        if remaining.is_zero() {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Worker request deadline exceeded",
            ))
        } else {
            Ok(remaining)
        }
    }

    fn wait(&self, fd: RawFd, events: libc::c_short) -> io::Result<()> {
        loop {
            let remaining = self.remaining()?;
            let wait = remaining.min(Duration::from_secs(5));
            let mut descriptor = libc::pollfd {
                fd,
                events,
                revents: 0,
            };
            let millis = wait.as_millis().max(1).min(i32::MAX as u128) as i32;
            let ready = unsafe { libc::poll(&mut descriptor, 1, millis) };
            if ready > 0 {
                if descriptor.revents & libc::POLLNVAL != 0 {
                    return Err(io::Error::other("Worker pipe is closed"));
                }
                // HUP/ERR are handled by the following read/write, including
                // draining bytes already buffered when a worker exits.
                return Ok(());
            }
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            } else if remaining > Duration::from_secs(5) {
                eprintln!(
                    "{}",
                    serde_json::json!({"heartbeat":true,"request_elapsed_seconds":self.start.elapsed().as_secs(),"request_deadline_seconds":self.timeout.as_secs()})
                );
            }
        }
    }
}

pub(super) struct Transport {
    input: ChildStdin,
    output: ChildStdout,
    buffered: Vec<u8>,
}

fn nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Transport {
    pub(super) fn new(input: ChildStdin, output: ChildStdout) -> io::Result<Self> {
        nonblocking(input.as_raw_fd())?;
        nonblocking(output.as_raw_fd())?;
        Ok(Self {
            input,
            output,
            buffered: Vec::new(),
        })
    }

    pub(super) fn request(&mut self, value: &Value, deadline: &Deadline) -> Result<Value> {
        let result = (|| -> Result<()> {
            let mut writer = BufWriter::with_capacity(
                64 * 1024,
                DeadlineWriter {
                    input: &mut self.input,
                    deadline,
                },
            );
            serde_json::to_writer(&mut writer, value)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
            Ok(())
        })();
        result.map_err(|error| stopped(&format!("Worker transport failed: {error}")))?;
        self.read(deadline)
    }

    pub(super) fn read(&mut self, deadline: &Deadline) -> Result<Value> {
        let bytes = self
            .read_line(deadline)
            .map_err(|error| stopped(&format!("Worker read failed: {error}")))?;
        let value = serde_json::from_slice(&bytes).map_err(|error| {
            stopped(&format!(
                "Worker sent an invalid protocol response: {error}"
            ))
        })?;
        deadline
            .remaining()
            .map_err(|error| stopped(&format!("Worker read failed: {error}")))?;
        Ok(value)
    }

    fn read_line(&mut self, deadline: &Deadline) -> io::Result<Vec<u8>> {
        loop {
            deadline.remaining()?;
            if let Some(end) = self.buffered.iter().position(|byte| *byte == b'\n') {
                if end + 1 > MAX_LINE {
                    return Err(io::Error::other("Worker response too large"));
                }
                let tail = self.buffered.split_off(end + 1);
                return Ok(std::mem::replace(&mut self.buffered, tail));
            }
            if self.buffered.len() > MAX_LINE {
                return Err(io::Error::other("Worker response too large"));
            }
            let mut bytes = [0; 64 * 1024];
            match self.output.read(&mut bytes) {
                Ok(0) if !self.buffered.is_empty() => {
                    return Ok(std::mem::take(&mut self.buffered));
                }
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Worker exited before responding",
                    ));
                }
                Ok(count) => self.buffered.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    deadline.wait(self.output.as_raw_fd(), libc::POLLIN)?
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

struct DeadlineWriter<'a> {
    input: &'a mut ChildStdin,
    deadline: &'a Deadline,
}

impl Write for DeadlineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            self.deadline.remaining()?;
            match self.input.write(bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.deadline.wait(self.input.as_raw_fd(), libc::POLLOUT)?
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.deadline.remaining()?;
        self.input.flush()
    }
}
