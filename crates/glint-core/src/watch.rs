//! Minimal FSEvents binding: watch directory trees and get batches of
//! changed paths on a background thread.
//!
//! Raw FFI against CoreServices keeps the dependency tree empty; the stream
//! runs on its own thread's run loop and stops when the [`Watcher`] drops.

use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

type CFRef = *const c_void;
type CFIndex = isize;

#[repr(C)]
struct FSEventStreamContext {
    version: CFIndex,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

type Callback = extern "C" fn(CFRef, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[link(name = "CoreServices", kind = "framework")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: CFRef;
    static kCFTypeArrayCallBacks: c_void;
    fn CFStringCreateWithCString(alloc: CFRef, s: *const c_char, encoding: u32) -> CFRef;
    fn CFArrayCreate(alloc: CFRef, values: *const CFRef, n: CFIndex, callbacks: *const c_void) -> CFRef;
    fn CFRelease(r: CFRef);
    fn CFRunLoopGetCurrent() -> CFRef;
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRef);
    fn FSEventStreamCreate(
        alloc: CFRef,
        cb: Callback,
        ctx: *const FSEventStreamContext,
        paths: CFRef,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> CFRef;
    fn FSEventStreamSetExclusionPaths(stream: CFRef, paths: CFRef) -> u8;
    fn FSEventStreamScheduleWithRunLoop(stream: CFRef, rl: CFRef, mode: CFRef);
    fn FSEventStreamStart(stream: CFRef) -> u8;
    fn FSEventStreamStop(stream: CFRef);
    fn FSEventStreamInvalidate(stream: CFRef);
    fn FSEventStreamRelease(stream: CFRef);
}

const UTF8: u32 = 0x0800_0100;
const SINCE_NOW: u64 = u64::MAX;
const FLAG_NO_DEFER: u32 = 0x02;
const FLAG_FILE_EVENTS: u32 = 0x10;

/// Per-event flags (a subset).
pub mod flags {
    pub const MUST_SCAN_SUBDIRS: u32 = 0x01;
    pub const ITEM_CREATED: u32 = 0x100;
    pub const ITEM_REMOVED: u32 = 0x200;
    pub const ITEM_RENAMED: u32 = 0x800;
    pub const ITEM_IS_DIR: u32 = 0x20000;
}

pub struct Event {
    pub path: PathBuf,
    pub flags: u32,
}

type Handler = Box<dyn FnMut(Vec<Event>) + Send>;

/// Stops its stream and thread on drop.
pub struct Watcher {
    run_loop: usize,
    thread: Option<JoinHandle<()>>,
}

extern "C" fn trampoline(_: CFRef, info: *mut c_void, n: usize, paths: *mut c_void, fl: *const u32, _: *const u64) {
    // SAFETY: FSEvents hands back the `info` we registered (a live `Handler`)
    // and `n` C strings and flags.
    unsafe {
        let handler = &mut *(info as *mut Handler);
        let paths = paths as *const *const c_char;
        let events = (0..n)
            .map(|i| Event {
                path: PathBuf::from(CStr::from_ptr(*paths.add(i)).to_string_lossy().into_owned()),
                flags: *fl.add(i),
            })
            .collect();
        handler(events);
    }
}

fn cf_array(paths: &[PathBuf]) -> CFRef {
    let strings: Vec<CFRef> = paths
        .iter()
        .filter_map(|p| CString::new(p.to_string_lossy().as_bytes()).ok())
        .map(|c| unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) })
        .collect();
    let array = unsafe {
        CFArrayCreate(std::ptr::null(), strings.as_ptr(), strings.len() as CFIndex, &kCFTypeArrayCallBacks)
    };
    for s in strings {
        unsafe { CFRelease(s) };
    }
    array
}

impl Watcher {
    /// Watch `roots` recursively (minus `exclude`, at most 8 of them),
    /// reporting individual files. `latency` is FSEvents' coalescing window.
    pub fn new(
        roots: Vec<PathBuf>,
        exclude: Vec<PathBuf>,
        file_events: bool,
        latency: f64,
        handler: impl FnMut(Vec<Event>) + Send + 'static,
    ) -> Option<Watcher> {
        let roots: Vec<PathBuf> = roots.into_iter().filter(|r| r.exists()).collect();
        if roots.is_empty() {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel::<usize>();
        let thread = std::thread::Builder::new()
            .name("glint-fsevents".into())
            .spawn(move || {
                let mut handler: Box<Handler> = Box::new(Box::new(handler));
                let ctx = FSEventStreamContext {
                    version: 0,
                    info: &mut *handler as *mut Handler as *mut c_void,
                    retain: std::ptr::null(),
                    release: std::ptr::null(),
                    copy_description: std::ptr::null(),
                };
                let flags = FLAG_NO_DEFER | if file_events { FLAG_FILE_EVENTS } else { 0 };
                unsafe {
                    let paths = cf_array(&roots);
                    let stream = FSEventStreamCreate(std::ptr::null(), trampoline, &ctx, paths, SINCE_NOW, latency, flags);
                    CFRelease(paths);
                    if stream.is_null() {
                        let _ = tx.send(0);
                        return;
                    }
                    if !exclude.is_empty() {
                        let ex = cf_array(&exclude[..exclude.len().min(8)]);
                        FSEventStreamSetExclusionPaths(stream, ex);
                        CFRelease(ex);
                    }
                    let rl = CFRunLoopGetCurrent();
                    FSEventStreamScheduleWithRunLoop(stream, rl, kCFRunLoopDefaultMode);
                    if FSEventStreamStart(stream) == 0 {
                        FSEventStreamInvalidate(stream);
                        FSEventStreamRelease(stream);
                        let _ = tx.send(0);
                        return;
                    }
                    let _ = tx.send(rl as usize);
                    CFRunLoopRun();
                    FSEventStreamStop(stream);
                    FSEventStreamInvalidate(stream);
                    FSEventStreamRelease(stream);
                }
                drop(handler);
            })
            .ok()?;
        match rx.recv() {
            Ok(rl) if rl != 0 => Some(Watcher { run_loop: rl, thread: Some(thread) }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // CFRunLoopStop is thread-safe; the thread then tears the stream down.
        unsafe { CFRunLoopStop(self.run_loop as CFRef) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Map an event path (always the real, resolved path) back to how the user
/// spelled the root, e.g. `/private/var/…` → `/var/…`.
pub fn respell(path: &Path, roots: &[(PathBuf, PathBuf)]) -> Option<PathBuf> {
    roots.iter().find_map(|(real, spelled)| path.strip_prefix(real).ok().map(|rest| spelled.join(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn reports_created_files() {
        let root = std::env::temp_dir().join(format!("glint-watch-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let real = root.canonicalize().unwrap();
        let (tx, rx) = channel();
        let w = Watcher::new(vec![real.clone()], vec![], true, 0.01, move |evs| {
            for e in evs {
                let _ = tx.send(e);
            }
        })
        .expect("stream starts");
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(root.join("hello.txt"), "x").unwrap();
        let got = (0..50).find_map(|_| {
            let e = rx.recv_timeout(Duration::from_millis(100)).ok()?;
            (e.path.ends_with("hello.txt") && e.flags & flags::ITEM_CREATED != 0).then_some(())
        });
        drop(w);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(got.is_some(), "saw the create event");
    }
}
