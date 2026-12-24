use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock, PoisonError};

type Write = Box<dyn FnOnce() + Send>;

fn writer() -> Option<Sender<Write>> {
    static WRITER: OnceLock<Option<Mutex<Sender<Write>>>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (writes, receiver) = channel::<Write>();
        let spawned = std::thread::Builder::new().name("behind".into()).spawn(move || receiver.into_iter().for_each(|write| write()));
        spawned.is_ok().then(|| Mutex::new(writes))
    });
    writer.as_ref().map(|writer| writer.lock().unwrap_or_else(PoisonError::into_inner).clone())
}

pub fn write(write: impl FnOnce() + Send + 'static) {
    match writer() {
        Some(writer) => {
            let _ = writer.send(Box::new(write));
        }
        None => write(),
    }
}

pub fn finish() {
    let (done, wait) = channel();
    write(move || {
        let _ = done.send(());
    });
    let _ = wait.recv();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn writes_run_in_order_and_hold_nobody_up() {
        let written = std::sync::Arc::new(Mutex::new(Vec::new()));
        let started = Instant::now();
        for i in 0..3u32 {
            let written = written.clone();
            write(move || {
                std::thread::sleep(Duration::from_millis(100));
                written.lock().unwrap().push(i);
            });
        }
        assert!(started.elapsed() < Duration::from_millis(100));
        finish();
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert_eq!(*written.lock().unwrap(), [0, 1, 2]);
    }
}
