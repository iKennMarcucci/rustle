use std::sync::mpsc::{self, Sender};
use std::thread;

use futures::channel::oneshot;

const THREAD_NAME: &str = "rustle-settings";

type Job = Box<dyn FnOnce() + Send>;

pub struct Writer {
    jobs: Sender<Job>,
}

impl Writer {
    /// Starts the thread that writes the settings files one after another.
    ///
    /// # Returns
    /// The writer; its jobs are dropped when the thread could not start.
    pub fn start() -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let _ = thread::Builder::new()
            .name(THREAD_NAME.to_string())
            .spawn(move || {
                while let Ok(job) = inbox.recv() {
                    job();
                }
            });
        Self { jobs }
    }

    /// Queues a job after every job queued before it.
    ///
    /// # Arguments
    /// * `job` - The work, run on the writer thread.
    ///
    /// # Returns
    /// The job's result; it is cancelled when the thread is gone.
    pub fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> oneshot::Receiver<T> {
        let (reply, answer) = oneshot::channel();
        let _ = self.jobs.send(Box::new(move || {
            let _ = reply.send(job());
        }));
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn jobs_run_in_the_order_they_were_queued() {
        let writer = Writer::start();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let replies: Vec<_> = (0..50)
            .map(|index| {
                let seen = seen.clone();
                writer.run(move || seen.lock().unwrap().push(index))
            })
            .collect();
        futures::executor::block_on(futures::future::join_all(replies));
        assert_eq!(*seen.lock().unwrap(), (0..50).collect::<Vec<_>>());
        assert_eq!(futures::executor::block_on(writer.run(|| 7)), Ok(7));
    }
}
