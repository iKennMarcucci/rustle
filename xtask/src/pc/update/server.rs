use std::io::{BufRead, BufReader, Write, copy, sink};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use rustle_windows::sha256;
use serde_json::{Value, json};

use crate::util::{XResult, io_context};

pub const PAUSE: Duration = Duration::from_secs(4);
const PATIENCE: Duration = Duration::from_secs(10);
const ONLY_MACOS: &str = "99.0.0";
const LIST: &str = "/releases.json";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    Whole,
    Slow,
    Cut,
    Silent,
}

#[derive(Clone)]
pub struct Offer {
    pub version: String,
    pub archive: Arc<Vec<u8>>,
    pub signature: Arc<Vec<u8>>,
    pub size: usize,
    pub digest: Option<String>,
    pub pace: Pace,
}

pub struct Server {
    pub address: String,
    asked: Arc<AtomicUsize>,
}

impl Server {
    /// Tells whether anybody has read the list of releases.
    ///
    /// # Returns
    /// True from the first request on.
    pub fn was_asked(&self) -> bool {
        self.asked.load(Ordering::Relaxed) > 0
    }
}

impl Offer {
    /// Offers an archive as a release that says the truth about it.
    ///
    /// # Arguments
    /// * `version` - The version announced.
    /// * `archive` - The archive.
    /// * `signature` - Its signature.
    ///
    /// # Returns
    /// The offer.
    pub fn new(version: &str, archive: Vec<u8>, signature: Vec<u8>) -> Self {
        Self {
            version: version.to_string(),
            size: archive.len(),
            digest: sha256(&archive),
            archive: Arc::new(archive),
            signature: Arc::new(signature),
            pace: Pace::Whole,
        }
    }

    /// Writes the list of releases: this one and a newer one that only has files for macOS.
    ///
    /// # Returns
    /// The list, as GitHub gives it.
    fn releases(&self) -> Value {
        let digest = self
            .digest
            .as_ref()
            .map(|digest| format!("sha256:{digest}"));
        let name = self.name();
        json!([
            {"tag_name": format!("v{ONLY_MACOS}"), "draft": false, "assets": [
                {"name": format!("Rustle-{ONLY_MACOS}-arm64.dmg"), "size": 10, "digest": null},
            ]},
            {"tag_name": format!("v{}", self.version), "draft": false, "assets": [
                {"name": name, "size": self.size, "digest": digest},
                {"name": format!("{name}.p7s"), "size": self.signature.len(), "digest": null},
            ]},
        ])
    }

    /// Names the archive as a release does.
    ///
    /// # Returns
    /// The file name.
    fn name(&self) -> String {
        format!("Rustle-{}-windows-x64.zip", self.version)
    }

    /// Serves the release on this PC alone until the suite ends.
    ///
    /// # Returns
    /// The server.
    ///
    /// # Errors
    /// Returns an error when no port can be opened.
    pub fn serve(self) -> XResult<Server> {
        let listener =
            TcpListener::bind(("127.0.0.1", 0)).map_err(io_context("open a local port"))?;
        let port = listener
            .local_addr()
            .map_err(io_context("read the local port"))?
            .port();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let offer = self.clone();
                let count = Arc::clone(&count);
                thread::spawn(move || offer.answer(stream, &count));
            }
        });
        Ok(Server {
            address: format!("http://127.0.0.1:{port}{LIST}"),
            asked,
        })
    }

    /// Answers one request.
    ///
    /// # Arguments
    /// * `stream` - The connection.
    /// * `asked` - Counts the requests for the list.
    ///
    /// # Errors
    /// Returns an error when the connection breaks.
    fn answer(&self, mut stream: TcpStream, asked: &AtomicUsize) -> std::io::Result<()> {
        stream.set_read_timeout(Some(PATIENCE))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut request = String::new();
        reader.read_line(&mut request)?;
        let mut line = String::new();
        while reader.read_line(&mut line)? > 2 {
            line.clear();
        }
        let archive = format!("/v{}/{}", self.version, self.name());
        let path = request.split(' ').nth(1).unwrap_or_default();
        let (status, body, pace) = if path == LIST {
            asked.fetch_add(1, Ordering::Relaxed);
            if self.pace == Pace::Silent {
                stream.set_read_timeout(None)?;
                return copy(&mut stream, &mut sink()).map(|_| ());
            }
            let list = Arc::new(self.releases().to_string().into_bytes());
            ("200 OK", list, Pace::Whole)
        } else if path == archive {
            ("200 OK", Arc::clone(&self.archive), self.pace)
        } else if path == format!("{archive}.p7s") {
            ("200 OK", Arc::clone(&self.signature), Pace::Whole)
        } else {
            ("404 Not Found", Arc::default(), Pace::Whole)
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        let (first, second) = body.split_at(body.len() / 2);
        stream.write_all(first)?;
        match pace {
            Pace::Whole => stream.write_all(second)?,
            Pace::Slow => {
                thread::sleep(PAUSE);
                stream.write_all(second)?;
            }
            Pace::Cut | Pace::Silent => {}
        }
        stream.shutdown(Shutdown::Write)?;
        copy(&mut stream, &mut sink()).map(|_| ())
    }
}
