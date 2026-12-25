//! One running wavalyze for files from the command line: a later `wavalyze --reuse FILES` sends
//! its files to the running instance over a local socket and exits.
//!
//! The first instance listens on a Unix socket in `$XDG_RUNTIME_DIR` (else the temp folder). A
//! message is text: a header line, the open mode (`add`, `replace` or `default`), then one
//! command line file argument per line (see [`ReadConfig::to_arg`]), with absolute paths.
//! Unix only; elsewhere every call starts a new instance.

use crate::{model::config::OpenMode, wav::ReadConfig};

// Only the Unix socket uses the message format; elsewhere it is kept for its tests.
#[cfg_attr(not(unix), allow(dead_code))]
const HEADER: &str = "wavalyze open 1";

/// Files a later `wavalyze` call sent.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenMessage {
    /// `None`: the receiver's setting.
    pub mode: Option<OpenMode>,
    pub files: Vec<ReadConfig>,
}

#[cfg_attr(not(unix), allow(dead_code))]
impl OpenMessage {
    fn encode(&self) -> anyhow::Result<String> {
        let mode = match self.mode {
            Some(OpenMode::Add) => "add",
            Some(OpenMode::Replace) => "replace",
            None => "default",
        };
        let mut text = format!("{HEADER}\n{mode}\n");
        for file in &self.files {
            let mut file = file.clone();
            file.filepath = std::path::absolute(&file.filepath)?;
            let arg = file.to_arg();
            anyhow::ensure!(
                !arg.contains('\n'),
                "a file name with a line break: {arg:?}"
            );
            text.push_str(&arg);
            text.push('\n');
        }
        Ok(text)
    }

    fn decode(text: &str) -> anyhow::Result<Self> {
        let mut lines = text.lines();
        anyhow::ensure!(lines.next() == Some(HEADER), "not a wavalyze open message");
        let mode = match lines.next() {
            Some("add") => Some(OpenMode::Add),
            Some("replace") => Some(OpenMode::Replace),
            Some("default") => None,
            other => anyhow::bail!("unknown open mode {other:?}"),
        };
        let files = lines
            .filter(|line| !line.is_empty())
            .map(str::parse)
            .collect::<anyhow::Result<_>>()?;
        Ok(Self { mode, files })
    }
}

#[cfg(unix)]
mod unix {
    use std::{
        io::{Read, Write},
        os::unix::net::{UnixListener, UnixStream},
        path::{Path, PathBuf},
        time::Duration,
    };

    use super::OpenMessage;

    fn socket_path() -> PathBuf {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let user = std::env::var("USER").unwrap_or_default();
        dir.join(format!("wavalyze-{user}.sock"))
    }

    /// Send the files to the running instance. `Ok(false)`: none is running.
    pub fn send_to_running(message: &OpenMessage) -> anyhow::Result<bool> {
        send_to(&socket_path(), message)
    }

    pub(super) fn send_to(path: &Path, message: &OpenMessage) -> anyhow::Result<bool> {
        let Ok(mut stream) = UnixStream::connect(path) else {
            return Ok(false);
        };
        stream.write_all(message.encode()?.as_bytes())?;
        Ok(true)
    }

    /// The socket this instance listens on; removed when dropped.
    #[derive(Debug)]
    pub struct Listener {
        path: PathBuf,
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// Listen for files from later calls, unless another instance already does. Each message
    /// goes to `on_message`, on a background thread.
    pub fn listen(on_message: impl Fn(OpenMessage) + Send + 'static) -> Option<Listener> {
        listen_at(socket_path(), on_message)
    }

    pub(super) fn listen_at(
        path: PathBuf,
        on_message: impl Fn(OpenMessage) + Send + 'static,
    ) -> Option<Listener> {
        if UnixStream::connect(&path).is_ok() {
            tracing::info!("Another wavalyze listens on {}", path.display());
            return None;
        }
        // A socket left by an instance that did not exit cleanly.
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(listener) => listener,
            Err(e) => {
                tracing::warn!("Cannot listen on {}: {e}", path.display());
                return None;
            }
        };
        tracing::info!("Listening for files on {}", path.display());
        std::thread::Builder::new()
            .name("instance listener".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else {
                        continue;
                    };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut text = String::new();
                    if let Err(e) = stream.read_to_string(&mut text) {
                        tracing::warn!("Reading files from another wavalyze: {e}");
                        continue;
                    }
                    // Another instance checking whether this one listens.
                    if text.is_empty() {
                        continue;
                    }
                    match OpenMessage::decode(&text) {
                        Ok(message) => on_message(message),
                        Err(e) => tracing::warn!("Files from another wavalyze: {e:#}"),
                    }
                }
            })
            .ok()?;
        Some(Listener { path })
    }
}

#[cfg(unix)]
pub use unix::{Listener, listen, send_to_running};

#[cfg(not(unix))]
mod other {
    use super::OpenMessage;

    #[derive(Debug)]
    pub struct Listener;

    pub fn send_to_running(_message: &OpenMessage) -> anyhow::Result<bool> {
        tracing::warn!("Opening in the running wavalyze is not supported here");
        Ok(false)
    }

    pub fn listen(_on_message: impl Fn(OpenMessage) + Send + 'static) -> Option<Listener> {
        None
    }
}

#[cfg(not(unix))]
pub use other::{Listener, listen, send_to_running};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_with_absolute_paths() {
        let message = OpenMessage {
            mode: Some(OpenMode::Replace),
            files: vec![
                "a.wav:1:10-20".parse().unwrap(),
                "/x/b.wav".parse().unwrap(),
            ],
        };
        let decoded = OpenMessage::decode(&message.encode().unwrap()).unwrap();
        assert_eq!(decoded.mode, Some(OpenMode::Replace));
        assert!(decoded.files[0].filepath.is_absolute());
        assert!(decoded.files[0].filepath.ends_with("a.wav"));
        assert_eq!(decoded.files[0].ch_ixs, Some(vec![1]));
        assert_eq!(
            decoded.files[1].filepath,
            std::path::PathBuf::from("/x/b.wav")
        );
        assert!(OpenMessage::decode("something else\nadd\n").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_later_call_sends_its_files_to_the_listening_instance() {
        let dir = std::path::PathBuf::from("target/test_output/instance");
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::path::absolute(dir.join("test.sock")).unwrap();
        let message = OpenMessage {
            mode: None,
            files: vec!["/x/a.wav".parse().unwrap()],
        };
        assert!(
            !unix::send_to(&path, &message).unwrap(),
            "nobody listens yet"
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = unix::listen_at(path.clone(), move |message| tx.send(message).unwrap());
        assert!(listener.is_some());
        assert!(
            unix::listen_at(path.clone(), |_| {}).is_none(),
            "only one instance listens"
        );
        assert!(unix::send_to(&path, &message).unwrap());
        let received = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(received, message);
        drop(listener);
        assert!(!path.exists(), "the socket is removed on exit");
    }
}
