//! Ordered background writers for library and addon edits.

pub(super) type DomainWrite = Box<dyn FnOnce() + Send>;

/// One thread that runs its jobs in the order they were sent.
pub(crate) struct Writer {
    pub(super) name: &'static str,
    pub(super) sender: std::sync::Mutex<Option<std::sync::mpsc::Sender<DomainWrite>>>,
}

pub(crate) static DOMAIN_WRITER: Writer = Writer::new("reader-domain-writer");

/// Addon settings wait for addon installs and updates, which can take long;
/// library edits must not queue behind them.
pub(crate) static ADDON_WRITER: Writer = Writer::new("reader-addon-writer");

impl Writer {
    pub(super) const fn new(name: &'static str) -> Self {
        Self {
            name,
            sender: std::sync::Mutex::new(None),
        }
    }
    /// Hand over a job, starting the thread on first use.
    pub(crate) fn send(&self, job: DomainWrite) {
        let mut writer = self.sender.lock().unwrap_or_else(|e| e.into_inner());
        let job = match writer.as_ref() {
            Some(sender) => match sender.send(job) {
                Ok(()) => return,
                Err(std::sync::mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let (sender, receiver) = std::sync::mpsc::channel::<DomainWrite>();
        let spawned = std::thread::Builder::new()
            .name(self.name.into())
            .spawn(move || {
                for job in receiver {
                    job();
                }
            });
        match spawned {
            Ok(_) => {
                let _ = sender.send(job);
                *writer = Some(sender);
            }
            // No thread: store it here rather than lose the edit.
            Err(_) => {
                drop(writer);
                job();
            }
        }
    }
    /// Wait until every job handed over so far has run.
    pub(super) fn wait(&self) {
        if self
            .sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
        {
            return;
        }
        let (done, finished) = std::sync::mpsc::channel();
        self.send(Box::new(move || {
            let _ = done.send(());
        }));
        let _ = finished.recv();
    }
}
