use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use jni::roblox::RobloxHandles;
use linker::window::{WaylandWindow, WindowEvent};

use super::DEFAULT_HEADLESS_RUN_SECS;
use super::input::InputBridge;
use super::lifecycle::GameActivityLifecycle;
use super::signal::{ShutdownSignalGuard, shutdown_requested};

const WAYLAND_LOOPER_IDENT: c_int = 1001;

unsafe extern "C" fn mark_wayland_ready(_fd: c_int, _events: c_int, data: *mut c_void) -> c_int {
    if !data.is_null() {
        unsafe { &*data.cast::<AtomicBool>() }.store(true, Ordering::Release);
    }
    1
}

struct LooperFdGuard<'a> {
    fd: c_int,
    _ready: &'a AtomicBool,
}

impl<'a> LooperFdGuard<'a> {
    fn attach(fd: c_int, ready: &'a AtomicBool) -> Result<Self> {
        unsafe {
            linker::shims::add_thread_looper_fd(
                fd,
                WAYLAND_LOOPER_IDENT,
                linker::shims::ALOOPER_EVENT_INPUT,
                Some(mark_wayland_ready),
                (&raw const *ready).cast_mut().cast(),
            )
        }
        .map_err(|e| anyhow!("{e}"))?;
        Ok(Self { fd, _ready: ready })
    }
}

impl Drop for LooperFdGuard<'_> {
    fn drop(&mut self) {
        linker::shims::remove_thread_looper_fd(self.fd);
    }
}

fn loop_timing(run_secs: Option<u64>) -> Result<(Instant, Option<Instant>, Duration)> {
    let started = Instant::now();
    let deadline = run_secs
        .map(|secs| {
            started
                .checked_add(Duration::from_secs(secs.max(1)))
                .ok_or_else(|| anyhow!("--run-secs {secs} exceeds maximum supported duration"))
        })
        .transpose()?;
    let fallback = match run_secs {
        Some(secs) => Duration::from_secs(secs.saturating_sub(1).min(1)),
        None => Duration::from_secs(1),
    };
    Ok((started, deadline, fallback))
}

pub(super) fn run_windowed_loop(
    window: &mut WaylandWindow,
    lifecycle: &mut GameActivityLifecycle,
    input: &mut InputBridge<'_, '_>,
    handles: &RobloxHandles,
    run_secs: Option<u64>,
    debug: bool,
    mut push_init: impl FnMut(bool),
) -> Result<()> {
    let (started, deadline, fallback) = loop_timing(run_secs)?;
    let mut sent_init = false;
    let mut reconciled_initial_focus = window.is_focused();
    let wl_ready = AtomicBool::new(false);
    let wl_fd_guard = LooperFdGuard::attach(window.fd(), &wl_ready)?;
    let signal_guard = ShutdownSignalGuard::install();
    let mut close_requested = false;
    let mut disconnected = false;
    let mut interrupted = false;

    loop {
        if shutdown_requested() {
            interrupted = true;
            break;
        }
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            break;
        }
        input.drain_textbox_commands(&handles.textbox_commands);
        window.set_text_input_active(input.text_input_session());
        let mut events = window.dispatch_pending().map_err(|e| anyhow!("{e}"))?;
        events.extend(window.tick_repeat(Instant::now()));
        for event in &events {
            match event {
                WindowEvent::Resized { width, height, .. } => {
                    lifecycle.on_resize(*width, *height);
                }
                WindowEvent::FocusChanged(focused) => {
                    reconciled_initial_focus = true;
                    lifecycle.on_focus_changed(*focused);
                    input.handle_event(event);
                }
                WindowEvent::CloseRequested => {
                    close_requested = true;
                }
                _ => {
                    input.handle_event(event);
                }
            }
        }
        if close_requested {
            break;
        }
        if !reconciled_initial_focus && linker::shims::egl_swap_count() >= 2 {
            let focused = window.is_focused();
            lifecycle.on_focus_changed(focused);
            if !focused {
                input.handle_event(&WindowEvent::FocusChanged(false));
            }
            reconciled_initial_focus = true;
        }
        if !sent_init {
            let requested = handles.bootstrap_requested.lock().is_ok_and(|g| *g);
            if requested || started.elapsed() >= fallback {
                push_init(requested);
                sent_init = true;
            }
        }
        if sent_init {
            let requested = input.query_pointer_lock_requested();
            if !window.set_pointer_locked(requested) {
                input.set_pointer_locked(false);
            }
        }
        window.set_text_input_active(input.text_input_session());
        if let Err(err) = window.flush() {
            eprintln!("[window] {err}");
            disconnected = true;
            break;
        }
        let Some(read_guard) = window.prepare_read() else {
            continue;
        };
        let repeat_timeout = window.next_repeat_timeout(Instant::now());
        let timeout_ms =
            next_poll_timeout_ms(started, deadline, fallback, sent_init, repeat_timeout);
        if shutdown_requested() {
            drop(read_guard);
            interrupted = true;
            break;
        }
        wl_ready.store(false, Ordering::Release);
        linker::shims::poll_thread_looper(timeout_ms);
        if wl_ready.load(Ordering::Acquire) {
            if let Err(err) = WaylandWindow::read_events(read_guard) {
                eprintln!("[window] {err}");
                disconnected = true;
                break;
            }
        } else {
            drop(read_guard);
        }
    }

    drop(wl_fd_guard);
    // restore default signal handlers before teardown so a second Ctrl+C aborts a wedged shutdown
    drop(signal_guard);
    lifecycle.shutdown(debug);

    if !close_requested
        && !disconnected
        && !interrupted
        && let Some(secs) = run_secs
    {
        anyhow::ensure!(sent_init, "InitParams were not sent within {secs}s");
    }
    if debug {
        let swaps = linker::shims::egl_swap_count();
        println!("[boot] 9/9 windowed run complete (eglSwapBuffers={swaps})");
    }
    Ok(())
}

pub(super) fn run_headless_loop(
    lifecycle: &mut GameActivityLifecycle,
    handles: &RobloxHandles,
    run_secs: Option<u64>,
    debug: bool,
    mut push_init: impl FnMut(bool),
) -> Result<()> {
    let (started, deadline, fallback) = loop_timing(run_secs)?;
    let mut sent_init = false;
    let secs = run_secs.unwrap_or(DEFAULT_HEADLESS_RUN_SECS);
    let dl = deadline.expect("headless run always has deadline");
    let signal_guard = ShutdownSignalGuard::install();

    while Instant::now() < dl && !shutdown_requested() {
        if !sent_init {
            let requested = handles.bootstrap_requested.lock().is_ok_and(|g| *g);
            if requested || started.elapsed() >= fallback {
                push_init(requested);
                sent_init = true;
            }
        }
        if shutdown_requested() {
            break;
        }
        let remaining_ms = dl
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(50) as i32;
        linker::shims::poll_thread_looper(remaining_ms.max(1));
    }

    let interrupted = shutdown_requested();
    drop(signal_guard);
    lifecycle.shutdown(debug);
    if !interrupted {
        anyhow::ensure!(sent_init, "InitParams were not sent within {secs}s");
    }

    if debug {
        let swaps = linker::shims::egl_swap_count();
        println!("[boot] 9/9 headless run window complete ({secs}s, eglSwapBuffers={swaps})");
    }
    Ok(())
}

fn next_poll_timeout_ms(
    started: Instant,
    deadline: Option<Instant>,
    fallback: Duration,
    sent_init: bool,
    repeat_timeout: Option<Duration>,
) -> i32 {
    let now = Instant::now();
    let mut cap = Duration::from_millis(50);
    if !sent_init {
        let fallback_left = fallback.saturating_sub(started.elapsed());
        cap = cap.min(fallback_left);
    }
    if let Some(dl) = deadline {
        cap = cap.min(dl.saturating_duration_since(now));
    }
    if let Some(rep) = repeat_timeout {
        cap = cap.min(rep);
    }
    (cap.as_millis().min(50) as i32).max(1)
}
