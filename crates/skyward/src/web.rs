//! Web requests run away from the UI. Stopping cuts the connection and
//! dropping the worker waits until it no longer touches shared storage.

use anyhow::Result;
use skyward_net::http::{self, Servers};
use skyward_net::web::{self, Opened};
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub enum Task {
    Open(String),
    Save { url: String, dir: PathBuf },
}

pub enum Event {
    Opened(Result<Opened, String>),
    Progress(u64, Option<u64>),
    Saved(Result<PathBuf, String>),
}

pub struct Worker {
    stop: Arc<AtomicBool>,
    agent: ureq::Agent,
    worker: skyward_sys::worker::Worker<Event>,
}

impl Worker {
    pub fn start(task: Task, servers: Servers) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let agent = http::agent(servers);
        let (stopping, using) = (stop.clone(), agent.clone());
        let worker = skyward_sys::worker::Worker::start("web", move |tell| match task {
            Task::Open(url) => {
                let answer = web::open(&using, &url, &stopping).map_err(|e| format!("{e:#}"));
                tell.tell(Event::Opened(answer));
            }
            Task::Save { url, dir } => {
                let mut told = Instant::now() - Duration::from_millis(200);
                let mut last = (0, None);
                let answer = web::save(&using, &url, &dir, &stopping, &mut |done, total| {
                    last = (done, total);
                    if told.elapsed() >= Duration::from_millis(200) {
                        told = Instant::now();
                        tell.tell(Event::Progress(done, total));
                    }
                }).and_then(|path| {
                    skyward_files::inherit_file(&path, skyward_files::Ownership::Shared)?;
                    Ok(path)
                }).map_err(|e| format!("{e:#}"));
                tell.tell(Event::Progress(last.0, last.1));
                tell.tell(Event::Saved(answer));
            }
        })?;
        Ok(Self { stop, agent, worker })
    }

    pub fn fd(&self) -> RawFd {
        self.worker.fd()
    }

    pub fn events(&self) -> Vec<Event> {
        self.worker.events()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.agent.clone().shutdown();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}
