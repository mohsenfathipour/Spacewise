//! "What changed since event id N?" from the volume's FSEvents journal.
//!
//! macOS keeps this journal even while the app isn't running, so a scan can record the
//! current event id and the next one can ask which folders changed in between.

use fsevent_sys as fse;
use fsevent_sys::core_foundation as cf;
use std::collections::HashSet;
use std::ffi::{c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

extern "C" {
    fn CFRunLoopRunInMode(mode: cf::CFStringRef, seconds: f64, return_after_source_handled: u8) -> i32;
}

pub enum Changes {
    /// Folders whose contents changed (FSEvents reports directories).
    Dirs(HashSet<PathBuf>),
    /// History is missing or events were dropped: only a full scan is reliable.
    Everything(&'static str),
}

pub fn current_id() -> u64 {
    unsafe { fse::FSEventsGetCurrentEventId() }
}

struct Collector {
    dirs: HashSet<PathBuf>,
    done: bool,
    everything: Option<&'static str>,
    until: u64,
}

extern "C" fn callback(
    _stream: fse::FSEventStreamRef,
    info: *mut c_void,
    n: usize,
    paths: *mut c_void,
    flags: *const fse::FSEventStreamEventFlags,
    ids: *const fse::FSEventStreamEventId,
) {
    let c = unsafe { &mut *(info as *mut Collector) };
    let paths = paths as *const *const std::os::raw::c_char;
    for i in 0..n {
        let f = unsafe { *flags.add(i) };
        let id = unsafe { *ids.add(i) };
        if f & fse::kFSEventStreamEventFlagHistoryDone != 0 {
            c.done = true;
            continue;
        }
        if f & (fse::kFSEventStreamEventFlagUserDropped | fse::kFSEventStreamEventFlagKernelDropped) != 0 {
            c.everything = Some("events were dropped");
        }
        if f & fse::kFSEventStreamEventFlagEventIdsWrapped != 0 {
            c.everything = Some("event ids wrapped");
        }
        if f & fse::kFSEventStreamEventFlagRootChanged != 0 {
            c.everything = Some("home folder moved");
        }
        if id > c.until {
            continue; // happened after this scan started; the next scan will see it
        }
        let p = unsafe { CStr::from_ptr(*paths.add(i)) }.to_string_lossy().into_owned();
        c.dirs.insert(PathBuf::from(p.trim_end_matches('/')));
    }
}

/// Directories under `root` that changed between `since` and now. Blocks until the journal
/// has been replayed (or `timeout`).
/// `until` is the id the new scan records (taken before calling this), so nothing falls between scans.
pub fn changed_since(root: &Path, since: u64, until: u64, timeout: Duration) -> Changes {
    if since == 0 {
        return Changes::Everything("no earlier scan");
    }
    let mut c = Collector { dirs: HashSet::new(), done: false, everything: None, until };
    unsafe {
        let Ok(cpath) = CString::new(root.as_os_str().as_encoded_bytes()) else {
            return Changes::Everything("bad path");
        };
        let s = cf::CFStringCreateWithCString(cf::kCFAllocatorDefault, cpath.as_ptr(), cf::kCFStringEncodingUTF8);
        let arr = cf::CFArrayCreateMutable(cf::kCFAllocatorDefault, 1, &cf::kCFTypeArrayCallBacks);
        cf::CFArrayAppendValue(arr, s);
        cf::CFRelease(s);
        let ctx = fse::FSEventStreamContext {
            version: 0,
            info: &mut c as *mut Collector as *mut c_void,
            retain: None,
            release: None,
            copy_description: None,
        };
        let stream = fse::FSEventStreamCreate(
            cf::kCFAllocatorDefault,
            callback,
            &ctx,
            arr,
            since,
            0.0,
            fse::kFSEventStreamCreateFlagNoDefer,
        );
        cf::CFRelease(arr);
        if stream.is_null() {
            return Changes::Everything("could not open the FSEvents journal");
        }
        let rl = cf::CFRunLoopGetCurrent();
        fse::FSEventStreamScheduleWithRunLoop(stream, rl, cf::kCFRunLoopDefaultMode);
        if fse::FSEventStreamStart(stream) == 0 {
            fse::FSEventStreamInvalidate(stream);
            fse::FSEventStreamRelease(stream);
            return Changes::Everything("could not start the FSEvents stream");
        }
        let start = Instant::now();
        while !c.done && start.elapsed() < timeout {
            CFRunLoopRunInMode(cf::kCFRunLoopDefaultMode, 0.1, 0);
        }
        fse::FSEventStreamStop(stream);
        fse::FSEventStreamInvalidate(stream);
        fse::FSEventStreamRelease(stream);
    }
    if let Some(why) = c.everything {
        return Changes::Everything(why);
    }
    if !c.done {
        return Changes::Everything("timed out reading the FSEvents journal");
    }
    Changes::Dirs(c.dirs)
}

/// Map changed directories to scan units relative to `root`: "", "A" or "A/B".
pub fn units(root: &Path, dirs: &HashSet<PathBuf>) -> HashSet<String> {
    let data_prefix = Path::new("/System/Volumes/Data");
    dirs.iter()
        .filter_map(|d| {
            let d = d.strip_prefix(data_prefix).map(|x| Path::new("/").join(x)).unwrap_or_else(|_| d.clone());
            let rel = d.strip_prefix(root).ok()?;
            let parts: Vec<String> = rel.components().take(2).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            Some(parts.join("/"))
        })
        .collect()
}
