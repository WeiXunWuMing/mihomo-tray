//! Native single-instance coordination using Windows named kernel objects.

use anyhow::{bail, Context, Result};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED_0,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ReleaseMutex, ResetEvent, SetEvent, WaitForSingleObject,
};

const MUTEX_NAME: &[u16] = &[
    0x4c, 0x6f, 0x63, 0x61, 0x6c, 0x5c, 0x4d, 0x69, 0x68, 0x6f, 0x6d, 0x6f, 0x44, 0x6f, 0x63, 0x6b,
    0x5f, 0x31, 0x39, 0x37, 0x34, 0x30, 0x32, 0x5f, 0x4d, 0x75, 0x74, 0x65, 0x78, 0,
];
const SHOW_EVENT_NAME: &[u16] = &[
    0x4c, 0x6f, 0x63, 0x61, 0x6c, 0x5c, 0x4d, 0x69, 0x68, 0x6f, 0x6d, 0x6f, 0x44, 0x6f, 0x63, 0x6b,
    0x5f, 0x53, 0x68, 0x6f, 0x77, 0x5f, 0x50, 0x61, 0x6e, 0x65, 0x6c, 0,
];
const SHUTDOWN_EVENT_NAME: &[u16] = &[
    0x4c, 0x6f, 0x63, 0x61, 0x6c, 0x5c, 0x4d, 0x69, 0x68, 0x6f, 0x6d, 0x6f, 0x44, 0x6f, 0x63, 0x6b,
    0x5f, 0x53, 0x68, 0x75, 0x74, 0x64, 0x6f, 0x77, 0x6e, 0,
];
// This object only serializes ownership probes. It is never consulted when
// deciding whether a launcher is the primary.
const HANDOFF_ELECTION_MUTEX_NAME: &[u16] = &[
    0x4c, 0x6f, 0x63, 0x61, 0x6c, 0x5c, 0x4d, 0x69, 0x68, 0x6f, 0x6d, 0x6f, 0x44, 0x6f, 0x63, 0x6b,
    0x5f, 0x48, 0x61, 0x6e, 0x64, 0x6f, 0x66, 0x66, 0x5f, 0x45, 0x6c, 0x65, 0x63, 0x74, 0x69, 0x6f,
    0x6e, 0x5f, 0x31, 0x39, 0x37, 0x34, 0x30, 0x32, 0,
];

// A normal second launch exits as soon as the primary consumes its signal. The
// short grace period closes the race where shutdown starts just after the signal.
// Worker polling checks cancellation between requests, so teardown normally waits
// no longer than one 1.5 s API request plus a bounded discovery probe.
const SECONDARY_GRACE: Duration = Duration::from_millis(250);
const SHUTDOWN_HANDOFF_TIMEOUT: Duration = Duration::from_secs(5);
const HANDOFF_POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchDecision {
    Primary,
    Secondary,
}

// SAFETY: `InstanceLock` exclusively owns these Windows handles; only the thread
// that created or received the guard ever accesses them.
unsafe impl Send for InstanceLock {}

pub struct InstanceLock {
    mutex: HANDLE,
    show_event: HANDLE,
    shutdown_event: HANDLE,
    primary: bool,
    #[cfg(test)]
    drop_hook: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    secondary_start_hook: Option<Box<dyn Fn() + Send>>,
    #[cfg(test)]
    handoff_probe_hook: Option<Box<dyn Fn() + Send>>,
}

impl InstanceLock {
    pub fn acquire() -> Result<(Self, LaunchDecision)> {
        Self::acquire_with_election(
            MUTEX_NAME,
            SHOW_EVENT_NAME,
            SHUTDOWN_EVENT_NAME,
            HANDOFF_ELECTION_MUTEX_NAME,
        )
    }

    #[cfg(test)]
    fn acquire_named(
        mutex_name: &[u16],
        show_event_name: &[u16],
        shutdown_event_name: &[u16],
    ) -> Result<(Self, LaunchDecision)> {
        Self::acquire_named_with_hooks(mutex_name, show_event_name, shutdown_event_name, None, None)
    }

    #[cfg(test)]
    fn acquire_named_with_hooks(
        mutex_name: &[u16],
        show_event_name: &[u16],
        shutdown_event_name: &[u16],
        secondary_start_hook: Option<Box<dyn Fn() + Send>>,
        handoff_probe_hook: Option<Box<dyn Fn() + Send>>,
    ) -> Result<(Self, LaunchDecision)> {
        let election_name =
            Self::election_name_for_test(mutex_name, show_event_name, shutdown_event_name);
        let (mut lock, decision) =
            Self::create_with_election(mutex_name, show_event_name, shutdown_event_name)?;
        lock.secondary_start_hook = secondary_start_hook;
        lock.handoff_probe_hook = handoff_probe_hook;
        if decision == LaunchDecision::Primary {
            return Ok((lock, decision));
        }
        lock.finish_secondary(mutex_name, &election_name)
    }

    #[cfg(test)]
    fn election_name_for_test(
        mutex_name: &[u16],
        show_event_name: &[u16],
        shutdown_event_name: &[u16],
    ) -> Vec<u16> {
        // Keep concurrently running tests in separate election namespaces.
        let component = |name: &[u16]| {
            String::from_utf16_lossy(name)
                .trim_end_matches('\0')
                .replace('\\', "_")
        };
        format!(
            "Local\\MihomoDock_Test_Election_{}_{}_{}",
            component(mutex_name),
            component(show_event_name),
            component(shutdown_event_name)
        )
        .encode_utf16()
        .chain(Some(0))
        .collect()
    }

    fn acquire_with_election(
        mutex_name: &[u16],
        show_event_name: &[u16],
        shutdown_event_name: &[u16],
        election_name: &[u16],
    ) -> Result<(Self, LaunchDecision)> {
        let (lock, decision) =
            Self::create_with_election(mutex_name, show_event_name, shutdown_event_name)?;
        if decision == LaunchDecision::Primary {
            return Ok((lock, decision));
        }
        lock.finish_secondary(mutex_name, election_name)
    }

    fn create_with_election(
        mutex_name: &[u16],
        show_event_name: &[u16],
        shutdown_event_name: &[u16],
    ) -> Result<(Self, LaunchDecision)> {
        // Create and hold both events before the mutex can make us a secondary.
        // Otherwise a second process could signal an event that only it owns;
        // when it exits, that signal is destroyed before the primary opens it.
        let show_event =
            unsafe { CreateEventW(std::ptr::null(), 1, 0, show_event_name.as_ptr().cast()) };
        let mut create_error = unsafe { GetLastError() };
        if show_event.is_null() {
            return Err(std::io::Error::from_raw_os_error(create_error as i32))
                .context("无法创建唤醒事件");
        }
        let shutdown_event =
            unsafe { CreateEventW(std::ptr::null(), 1, 0, shutdown_event_name.as_ptr().cast()) };
        create_error = unsafe { GetLastError() };
        if shutdown_event.is_null() {
            let error = std::io::Error::from_raw_os_error(create_error as i32);
            unsafe {
                CloseHandle(show_event);
            }
            return Err(error).context("无法创建退出事件");
        }

        let (mutex, decision) = unsafe {
            SetLastError(0);
            let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr().cast());
            // Read the result before any other call: even a seemingly harmless
            // helper can overwrite the thread's last-error value on Windows.
            let create_error = GetLastError();
            if mutex.is_null() {
                CloseHandle(show_event);
                CloseHandle(shutdown_event);
                return Err(std::io::Error::from_raw_os_error(create_error as i32))
                    .context("无法创建单实例互斥量");
            }
            let decision = if create_error == ERROR_ALREADY_EXISTS {
                LaunchDecision::Secondary
            } else {
                LaunchDecision::Primary
            };
            (mutex, decision)
        };
        let lock = Self {
            mutex,
            show_event,
            shutdown_event,
            primary: decision == LaunchDecision::Primary,
            #[cfg(test)]
            drop_hook: None,
            #[cfg(test)]
            secondary_start_hook: None,
            #[cfg(test)]
            handoff_probe_hook: None,
        };
        if decision == LaunchDecision::Primary {
            // A surviving secondary may still hold a handle to the old shutdown
            // event. Do not reset `show_event`: it may contain the launch request
            // that caused this process to take over.
            unsafe {
                ResetEvent(lock.shutdown_event);
            }
            return Ok((lock, decision));
        }
        Ok((lock, decision))
    }

    /// Publish shutdown before any blocking teardown. A second launch that sees
    /// this marker waits for the old mutex to disappear and becomes the primary,
    /// instead of sending a wake-up that the old UI loop cannot consume.
    pub fn begin_shutdown(&self) -> Result<()> {
        let signaled = unsafe { SetEvent(self.shutdown_event) };
        if signaled == 0 {
            return Err(std::io::Error::last_os_error()).context("无法发布退出状态");
        }
        Ok(())
    }

    fn finish_secondary(
        mut self,
        mutex_name: &[u16],
        election_name: &[u16],
    ) -> Result<(Self, LaunchDecision)> {
        let signaled = unsafe { SetEvent(self.show_event) };
        if signaled == 0 {
            return Err(std::io::Error::last_os_error()).context("无法唤醒正在运行的 Mihomo Dock");
        }
        #[cfg(test)]
        if let Some(hook) = self.secondary_start_hook.as_deref() {
            hook();
        }

        let started = Instant::now();
        loop {
            let shutdown = unsafe { WaitForSingleObject(self.shutdown_event, 0) };
            if shutdown == WAIT_FAILED {
                return Err(std::io::Error::last_os_error()).context("无法检查退出状态");
            }
            if shutdown == WAIT_OBJECT_0 {
                // Drop the outgoing handle and enter handoff while the marker is
                // signaled. The test gates use this exact point.
                return self.await_primary_release(mutex_name, election_name);
            }
            // The primary UI resets the manual-reset event only after consuming
            // and acting on the request. Until then the wake remains pending.
            let shown = unsafe { WaitForSingleObject(self.show_event, 0) };
            if shown == WAIT_FAILED {
                return Err(std::io::Error::last_os_error()).context("无法检查唤醒状态");
            }
            if shown == WAIT_TIMEOUT {
                return Ok((self, LaunchDecision::Secondary));
            }
            if started.elapsed() >= SECONDARY_GRACE {
                // The primary can crash or exit during the grace period. Recheck
                // ownership before acknowledging: if the old mutex is gone, keep
                // this launch alive as the replacement primary.
                let decision = if self
                    .probe_primary(mutex_name)
                    .context("无法检查单实例互斥量")?
                {
                    LaunchDecision::Primary
                } else {
                    LaunchDecision::Secondary
                };
                return Ok((self, decision));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Drop the old handle before probing. Only a create that reports a new
    /// object grants primary ownership; an existing-object probe is closed
    /// immediately and never retained by a secondary.
    fn probe_primary(&mut self, mutex_name: &[u16]) -> std::io::Result<bool> {
        self.close_mutex();
        unsafe {
            SetLastError(0);
            let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr().cast());
            let create_error = GetLastError();
            if mutex.is_null() {
                return Err(std::io::Error::from_raw_os_error(create_error as i32));
            }
            self.mutex = mutex;
            if create_error == ERROR_ALREADY_EXISTS {
                self.close_mutex();
                return Ok(false);
            }

            self.primary = true;
            // Do not reset `show_event`: it may contain the launch request that
            // caused this process to take over.
            ResetEvent(self.shutdown_event);
            Ok(true)
        }
    }

    /// Close and clear the owned mutex handle before any work that can fail.
    fn close_mutex(&mut self) {
        let old = std::mem::replace(&mut self.mutex, std::ptr::null_mut());
        if !old.is_null() {
            unsafe {
                CloseHandle(old);
            }
        }
    }

    fn close_events(&mut self) {
        let shutdown = std::mem::replace(&mut self.shutdown_event, std::ptr::null_mut());
        let show = std::mem::replace(&mut self.show_event, std::ptr::null_mut());
        if !shutdown.is_null() {
            unsafe {
                CloseHandle(shutdown);
            }
        }
        if !show.is_null() {
            unsafe {
                CloseHandle(show);
            }
        }
    }

    /// Serialize only the short ownership probe. Waiting secondaries must never
    /// recreate the outgoing mutex: a temporary handle could keep a replacement
    /// primary's ownership race alive after that secondary has already exited.
    /// One waiter at a time probes after dropping its own handle, so the winner
    /// always receives the handle it created.
    fn await_primary_release(
        mut self,
        mutex_name: &[u16],
        election_name: &[u16],
    ) -> Result<(Self, LaunchDecision)> {
        let deadline = Instant::now() + SHUTDOWN_HANDOFF_TIMEOUT;
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                bail!("原 Mihomo Dock 仍在退出，请稍后重试");
            };
            // The election mutex is a separate kernel object, not the instance
            // mutex. A zero-timeout acquisition here serializes one probe at a
            // time; if another waiter holds it, sleep briefly outside the probe.
            let Some(election) = HandoffElection::acquire(election_name, Duration::ZERO)? else {
                std::thread::sleep(remaining.min(HANDOFF_POLL_INTERVAL));
                continue;
            };
            if Instant::now() >= deadline {
                bail!("原 Mihomo Dock 仍在退出，请稍后重试");
            }
            let became_primary = self
                .probe_primary(mutex_name)
                .context("无法重试单实例互斥量")?;
            if became_primary {
                return Ok((self, LaunchDecision::Primary));
            }
            #[cfg(test)]
            if let Some(hook) = self.handoff_probe_hook.as_deref() {
                hook();
            }
            // A surviving secondary may still hold a handle to the old shutdown
            // event. Do not reset `show_event`: it may contain the launch request
            // that caused this process to take over.
            let shutdown = unsafe { WaitForSingleObject(self.shutdown_event, 0) };
            if shutdown == WAIT_TIMEOUT {
                // Another launcher already took over and reset the marker.
                return Ok((self, LaunchDecision::Secondary));
            }
            if shutdown == WAIT_FAILED {
                return Err(std::io::Error::last_os_error()).context("无法检查退出状态");
            }
            // Keep `show_event` signaled: this launch requested the panel, and
            // the new primary's wake waiter must deliver it after startup. Do not
            // hold the election lock while waiting for the outgoing primary.
            drop(election);
            let remaining = deadline.saturating_duration_since(Instant::now());
            std::thread::sleep(remaining.min(HANDOFF_POLL_INTERVAL));
        }
    }

    /// Polled by the UI thread; no extra message pump or blocking worker is needed.
    pub fn poll_show_request(&self) -> Result<bool> {
        let wait = unsafe { WaitForSingleObject(self.show_event, 0) };
        if wait == WAIT_FAILED {
            return Err(std::io::Error::last_os_error()).context("无法检查唤醒状态");
        }
        let signaled = wait == WAIT_OBJECT_0;
        if signaled {
            unsafe {
                ResetEvent(self.show_event);
            }
        }
        Ok(signaled)
    }
}

/// A named, recursively acquired Windows mutex used only to serialize ownership
/// probes. Holding this object never grants primary ownership.
struct HandoffElection {
    mutex: HANDLE,
}

impl HandoffElection {
    fn acquire(name: &[u16], timeout: Duration) -> Result<Option<Self>> {
        unsafe {
            SetLastError(0);
            let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr().cast());
            let error = GetLastError();
            if mutex.is_null() {
                return Err(std::io::Error::from_raw_os_error(error as i32))
                    .context("无法串行化单实例交接");
            }
            // A bounded wait keeps every launcher inside the handoff deadline even
            // when another waiter is between probes. WAIT_TIMEOUT is contention,
            // not a failure or ownership grant.
            let timeout = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
            let wait = WaitForSingleObject(mutex, timeout);
            match wait {
                WAIT_OBJECT_0 | WAIT_ABANDONED_0 => Ok(Some(Self { mutex })),
                WAIT_TIMEOUT => {
                    CloseHandle(mutex);
                    Ok(None)
                }
                _ => {
                    let error = GetLastError();
                    CloseHandle(mutex);
                    Err(std::io::Error::from_raw_os_error(error as i32))
                        .context("无法等待单实例交接锁")
                }
            }
        }
    }
}

impl Drop for HandoffElection {
    fn drop(&mut self) {
        unsafe {
            // Release before closing so the next waiter can make progress even
            // when this probe found an existing primary. Closing the last handle
            // also releases abandoned ownership.
            ReleaseMutex(self.mutex);
            CloseHandle(self.mutex);
            self.mutex = std::ptr::null_mut();
        }
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if self.primary {
            // Cover every uncoordinated exit path, including event-loop errors and
            // startup failures after the lock was acquired. Publish while the mutex
            // is still owned so a concurrent launcher waits for this teardown.
            unsafe {
                let signaled = SetEvent(self.shutdown_event);
                if signaled == 0 {
                    let error = GetLastError();
                    eprintln!(
                        "Mihomo Dock 无法发布退出状态：{}",
                        std::io::Error::from_raw_os_error(error as i32)
                    );
                }
            }
        }
        // A secondary's Drop must never signal shutdown: the primary may have
        // reset the marker and taken another launch in the meantime. Both roles
        // must, however, release every handle they own.

        // Release ownership before destroying either event. A launcher that
        // arrives here becomes the new primary rather than signalling an event
        // with no consumer and losing its request in a 250 ms secondary exit.
        self.close_mutex();
        #[cfg(test)]
        if let Some(hook) = self.drop_hook.take() {
            hook();
        }
        // Keep our event handles until ownership is gone. Any launcher that
        // took over here uses these same objects; closing the mutex first
        // prevents the previous events-before-mutex lost-launch window.
        self.close_events();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_names_are_nul_terminated() {
        for name in [
            MUTEX_NAME,
            SHOW_EVENT_NAME,
            SHUTDOWN_EVENT_NAME,
            HANDOFF_ELECTION_MUTEX_NAME,
        ] {
            assert_eq!(name.last(), Some(&0));
            assert!(!name[..name.len() - 1].contains(&0));
        }
    }

    #[test]
    fn exposes_distinct_launch_decisions() {
        assert_ne!(LaunchDecision::Primary, LaunchDecision::Secondary);
    }

    #[test]
    fn keeps_raw_windows_sys_behavior_regression() {
        use std::ffi::c_void;

        #[link(name = "kernel32")]
        extern "system" {
            #[link_name = "CreateMutexW"]
            fn raw_create_mutex_w(
                attributes: *const c_void,
                initial_owner: i32,
                name: *const u16,
            ) -> *mut c_void;
            #[link_name = "GetLastError"]
            fn raw_get_last_error() -> u32;
            #[link_name = "CloseHandle"]
            fn raw_close_handle(handle: *mut c_void) -> i32;
            #[link_name = "SetLastError"]
            fn raw_set_last_error(error: u32);
        }

        let (raw_name, sys_name, _) = unique_names("RawCompare");
        unsafe {
            raw_set_last_error(0);
            let raw_first = raw_create_mutex_w(std::ptr::null(), 0, raw_name.as_ptr());
            let raw_first_error = raw_get_last_error();
            raw_set_last_error(0);
            let raw_second = raw_create_mutex_w(std::ptr::null(), 0, raw_name.as_ptr());
            let raw_second_error = raw_get_last_error();
            assert!(!raw_first.is_null());
            assert!(!raw_second.is_null());
            assert_eq!(raw_first_error, 0);
            assert_eq!(raw_second_error, ERROR_ALREADY_EXISTS);

            SetLastError(0);
            let sys_first = CreateMutexW(std::ptr::null(), 0, sys_name.as_ptr());
            let sys_first_error = GetLastError();
            SetLastError(0);
            let sys_second = CreateMutexW(std::ptr::null(), 0, sys_name.as_ptr());
            let sys_second_error = GetLastError();
            assert!(!sys_first.is_null());
            assert!(!sys_second.is_null());
            assert_eq!(sys_first_error, 0);
            assert_eq!(sys_second_error, ERROR_ALREADY_EXISTS);

            let _ = raw_close_handle(raw_first);
            let _ = raw_close_handle(raw_second);
            CloseHandle(sys_first);
            CloseHandle(sys_second);
        }
    }

    fn unique_names(suffix: &str) -> (Vec<u16>, Vec<u16>, Vec<u16>) {
        static NEXT_TEST_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let test_id = NEXT_TEST_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let prefix = format!(
            "Local\\MihomoDock_Test_{}_{test_id}_{suffix}",
            std::process::id()
        );
        let encode = |name: String| name.encode_utf16().chain(Some(0)).collect();
        (
            encode(format!("{prefix}_Mutex")),
            encode(format!("{prefix}_Show")),
            encode(format!("{prefix}_Shutdown")),
        )
    }

    #[test]
    fn creates_unique_lock_and_signals_second_launch() {
        let (mutex_name, show_name, shutdown_name) = unique_names("Active");
        let (first, decision) =
            InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
        assert_eq!(decision, LaunchDecision::Primary);
        let (second, decision) =
            InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
        assert_eq!(decision, LaunchDecision::Secondary);
        assert!(first.poll_show_request().unwrap());
        assert!(
            !first.poll_show_request().unwrap(),
            "the signal must be consumed once"
        );
        drop(second);
    }

    #[test]
    fn launch_during_primary_drop_becomes_replacement_primary() {
        let (mutex_name, show_name, shutdown_name) = unique_names("DropRace");
        let (mut first, decision) =
            InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
        assert_eq!(decision, LaunchDecision::Primary);

        let (observed_tx, observed_rx) = std::sync::mpsc::channel();
        let (acquired_tx, acquired_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        first.drop_hook = Some(Box::new(move || {
            // The hook runs after mutex ownership is released but before the
            // event objects are destroyed. A launcher in this teardown window
            // must become the primary and retain its wake request.
            let second_mutex = mutex_name.clone();
            let second_show = show_name.clone();
            let second_shutdown = shutdown_name.clone();
            std::thread::spawn(move || {
                let (lock, decision) =
                    InstanceLock::acquire_named(&second_mutex, &second_show, &second_shutdown)
                        .unwrap();
                let _ = acquired_tx.send(decision);
                release_rx.recv().unwrap();
                drop(lock);
                let _ = done_tx.send(());
            });
            let decision = acquired_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let _ = observed_tx.send(decision);
        }));
        drop(first);

        assert_eq!(
            observed_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("the teardown launch must complete"),
            LaunchDecision::Primary
        );
        release_tx.send(()).unwrap();
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn secondary_takes_over_while_primary_is_shutting_down() {
        let (mutex_name, show_name, shutdown_name) = unique_names("Handoff");
        let (first, decision) =
            InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
        assert_eq!(decision, LaunchDecision::Primary);
        first.begin_shutdown().unwrap();

        let thread_mutex = mutex_name.clone();
        let thread_show = show_name.clone();
        let thread_shutdown = shutdown_name.clone();
        let second = std::thread::spawn(move || {
            InstanceLock::acquire_named(&thread_mutex, &thread_show, &thread_shutdown)
        });
        std::thread::sleep(Duration::from_millis(100));
        drop(first);

        let (replacement, decision) = second.join().unwrap().unwrap();
        assert_eq!(decision, LaunchDecision::Primary);
        assert!(
            replacement.poll_show_request().unwrap(),
            "the takeover must preserve the second launch's show request"
        );
        assert!(!replacement.poll_show_request().unwrap());
    }

    #[test]
    fn coordinated_drop_handoff_preserves_wake_request() {
        let (mutex_name, show_name, shutdown_name) = unique_names("DropHandoff");
        let (first, decision) =
            InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
        assert_eq!(decision, LaunchDecision::Primary);

        let thread_mutex = mutex_name.clone();
        let thread_show = show_name.clone();
        let thread_shutdown = shutdown_name.clone();
        let second = std::thread::spawn(move || {
            InstanceLock::acquire_named(&thread_mutex, &thread_show, &thread_shutdown)
        });
        std::thread::sleep(Duration::from_millis(50));
        // Deliberately omit begin_shutdown: every primary Drop path is a
        // coordinated shutdown too, otherwise an event-loop error loses a wake.
        drop(first);

        let (replacement, decision) = second.join().unwrap().unwrap();
        assert_eq!(decision, LaunchDecision::Primary);
        assert!(replacement.poll_show_request().unwrap());
    }

    #[test]
    fn death_during_secondary_grace_becomes_primary() {
        let (mutex_name, show_name, shutdown_name) = unique_names("GraceDeath");
        let (mut first, decision) =
            InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
        assert_eq!(decision, LaunchDecision::Primary);

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let thread_mutex = mutex_name.clone();
        let thread_show = show_name.clone();
        let thread_shutdown = shutdown_name.clone();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let second = std::thread::spawn(move || {
            let result = InstanceLock::acquire_named_with_hooks(
                &thread_mutex,
                &thread_show,
                &thread_shutdown,
                Some(Box::new(move || {
                    let _ = entered_tx.send(());
                    release_rx.recv().unwrap();
                })),
                None,
            );
            let _ = result_tx.send(result);
        });

        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the secondary must enter the grace period");
        // Simulate an abrupt primary death without running Drop or setting the
        // shutdown marker, then let the grace-period ownership probe run.
        first.close_mutex();
        assert!(first.mutex.is_null());
        release_tx.send(()).unwrap();

        let (replacement, decision) = result_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("the grace-period probe must finish")
            .unwrap();
        assert_eq!(decision, LaunchDecision::Primary);
        assert!(replacement.poll_show_request().unwrap());
        assert!(!replacement.poll_show_request().unwrap());
        drop(replacement);
        drop(first);
        second.join().unwrap();
    }

    #[test]
    fn simultaneous_handoff_waiters_elect_one_primary() {
        const WAITERS: usize = 4;
        const ATTEMPTS: usize = 6;

        for attempt in 0..ATTEMPTS {
            let (mutex_name, show_name, shutdown_name) =
                unique_names(&format!("Simultaneous{attempt}"));
            let (first, decision) =
                InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
            assert_eq!(decision, LaunchDecision::Primary);
            first.begin_shutdown().unwrap();

            let (probe_tx, probe_rx) = std::sync::mpsc::channel();
            let start_barrier = std::sync::Arc::new(std::sync::Barrier::new(WAITERS + 1));
            let mut workers = Vec::new();
            for _ in 0..WAITERS {
                let mutex = mutex_name.clone();
                let show = show_name.clone();
                let shutdown = shutdown_name.clone();
                let probe_tx = probe_tx.clone();
                let start_barrier = start_barrier.clone();
                let announced = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let hook_announced = announced.clone();
                workers.push(std::thread::spawn(move || {
                    InstanceLock::acquire_named_with_hooks(
                        &mutex,
                        &show,
                        &shutdown,
                        Some(Box::new(move || {
                            start_barrier.wait();
                        })),
                        Some(Box::new(move || {
                            if !hook_announced.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                let _ = probe_tx.send(());
                            }
                        })),
                    )
                }));
            }

            start_barrier.wait();
            for _ in 0..WAITERS {
                probe_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("every waiter must probe before the handoff");
            }
            drop(first);

            let results: Vec<_> = workers
                .into_iter()
                .map(|worker| worker.join().unwrap().unwrap())
                .collect();
            let (primary, secondary_count) = results.into_iter().fold(
                (None, 0usize),
                |(primary, secondary_count), (lock, decision)| match decision {
                    LaunchDecision::Primary => {
                        assert!(primary.is_none(), "only one waiter can become primary");
                        (Some(lock), secondary_count)
                    }
                    LaunchDecision::Secondary => {
                        assert!(
                            lock.mutex.is_null(),
                            "non-winning waiters must close probe handles"
                        );
                        (primary, secondary_count + 1)
                    }
                },
            );
            assert_eq!(secondary_count, WAITERS - 1);
            let primary = primary.unwrap();
            assert_eq!(
                unsafe { WaitForSingleObject(primary.shutdown_event, 0) },
                WAIT_TIMEOUT,
                "the replacement primary must reset the shutdown marker"
            );
            assert!(primary.poll_show_request().unwrap());
            assert!(!primary.poll_show_request().unwrap());
        }
    }

    #[test]
    fn secondary_drop_closes_owned_mutex_handle() {
        let (mutex_name, show_name, shutdown_name) = unique_names("SecondaryDrop");
        let (first, decision) =
            InstanceLock::acquire_named(&mutex_name, &show_name, &shutdown_name).unwrap();
        assert_eq!(decision, LaunchDecision::Primary);

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let thread_mutex = mutex_name.clone();
        let thread_show = show_name.clone();
        let thread_shutdown = shutdown_name.clone();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let second_thread = std::thread::spawn(move || {
            let result = InstanceLock::acquire_named_with_hooks(
                &thread_mutex,
                &thread_show,
                &thread_shutdown,
                Some(Box::new(move || {
                    let _ = entered_tx.send(());
                    release_rx.recv().unwrap();
                })),
                None,
            );
            let _ = result_tx.send(result);
        });

        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the secondary must enter the grace period");
        assert!(first.poll_show_request().unwrap());
        release_tx.send(()).unwrap();
        let (second, decision) = result_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the secondary must acknowledge the consumed wake")
            .unwrap();
        assert_eq!(decision, LaunchDecision::Secondary);
        drop(second);

        let surviving = unsafe {
            SetLastError(0);
            let handle = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr().cast());
            let error = GetLastError();
            assert!(!handle.is_null());
            assert_eq!(error, ERROR_ALREADY_EXISTS);
            handle
        };
        drop(first);
        unsafe {
            CloseHandle(surviving);
        }
        let recreated = unsafe {
            SetLastError(0);
            let handle = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr().cast());
            let error = GetLastError();
            assert!(!handle.is_null());
            assert_ne!(error, ERROR_ALREADY_EXISTS);
            handle
        };
        unsafe {
            CloseHandle(recreated);
        }
        second_thread.join().unwrap();
    }
}
