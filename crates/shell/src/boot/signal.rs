use std::mem::MaybeUninit;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_shutdown_signal(_sig: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::Release);
}

pub(super) fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::Acquire)
}

fn install_signal(sig: libc::c_int) -> Option<libc::sigaction> {
    let mut prev = MaybeUninit::<libc::sigaction>::zeroed();
    if unsafe { libc::sigaction(sig, ptr::null(), prev.as_mut_ptr()) } != 0 {
        return None;
    }
    let prev = unsafe { prev.assume_init() };
    if prev.sa_sigaction == libc::SIG_IGN {
        return None;
    }

    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = (handle_shutdown_signal as *const ()).addr();
    // omit SA_RESTART so blocking epoll_wait in ALooper wakes immediately with EINTR
    action.sa_flags = 0;
    unsafe { libc::sigemptyset(&raw mut action.sa_mask) };

    if unsafe { libc::sigaction(sig, &raw const action, ptr::null_mut()) } == 0 {
        Some(prev)
    } else {
        None
    }
}

fn restore_signal(sig: libc::c_int, prev: Option<libc::sigaction>) {
    if let Some(prev) = prev {
        let _ = unsafe { libc::sigaction(sig, &raw const prev, ptr::null_mut()) };
    }
}

pub(super) struct ShutdownSignalGuard {
    prev_int: Option<libc::sigaction>,
    prev_term: Option<libc::sigaction>,
}

impl ShutdownSignalGuard {
    pub(super) fn install() -> Self {
        SHUTDOWN_REQUESTED.store(false, Ordering::Release);
        Self {
            prev_int: install_signal(libc::SIGINT),
            prev_term: install_signal(libc::SIGTERM),
        }
    }
}

impl Drop for ShutdownSignalGuard {
    fn drop(&mut self) {
        restore_signal(libc::SIGINT, self.prev_int.take());
        restore_signal(libc::SIGTERM, self.prev_term.take());
    }
}

#[cfg(test)]
pub(super) static SIGNAL_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn guard_sets_flag_on_sigterm_and_restores_previous_action() {
        let _lock = SIGNAL_TEST_LOCK.lock().unwrap();
        let mut before = MaybeUninit::<libc::sigaction>::zeroed();
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGTERM, ptr::null(), before.as_mut_ptr()) },
            0
        );
        let before = unsafe { before.assume_init() };

        {
            let _guard = ShutdownSignalGuard::install();
            assert!(!shutdown_requested());
            assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
            assert!(shutdown_requested());
        }

        let mut after = MaybeUninit::<libc::sigaction>::zeroed();
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGTERM, ptr::null(), after.as_mut_ptr()) },
            0
        );
        let after = unsafe { after.assume_init() };
        assert_eq!(after.sa_sigaction, before.sa_sigaction);
    }

    #[test]
    fn guard_preserves_ignored_signal_disposition() {
        let _lock = SIGNAL_TEST_LOCK.lock().unwrap();
        let mut prev = MaybeUninit::<libc::sigaction>::zeroed();
        let mut ign: libc::sigaction = unsafe { std::mem::zeroed() };
        ign.sa_sigaction = libc::SIG_IGN;
        unsafe { libc::sigemptyset(&raw mut ign.sa_mask) };
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGTERM, &raw const ign, prev.as_mut_ptr()) },
            0
        );
        let prev = unsafe { prev.assume_init() };

        {
            let guard = ShutdownSignalGuard::install();
            assert!(guard.prev_term.is_none());
            assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
            assert!(!shutdown_requested());
        }

        assert_eq!(
            unsafe { libc::sigaction(libc::SIGTERM, &raw const prev, ptr::null_mut()) },
            0
        );
    }

    #[test]
    fn sigterm_interrupts_blocking_looper_poll() {
        let _lock = SIGNAL_TEST_LOCK.lock().unwrap();
        let _guard = ShutdownSignalGuard::install();

        std::thread::spawn(|| {
            linker::shims::prepare_thread_looper().unwrap();
            let target = unsafe { libc::pthread_self() };
            let sender = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                unsafe { libc::pthread_kill(target, libc::SIGTERM) };
            });

            let start = Instant::now();
            let _ = linker::shims::poll_thread_looper(5_000);
            let elapsed = start.elapsed();
            sender.join().unwrap();

            assert!(shutdown_requested());
            assert!(
                elapsed < Duration::from_secs(2),
                "expected signal to interrupt epoll_wait quickly, took {elapsed:?}"
            );
        })
        .join()
        .unwrap();
    }
}
