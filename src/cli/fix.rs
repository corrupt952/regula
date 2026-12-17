use super::*;

pub(super) fn fix(config: &Config, norms: &[Configured], parsed: &Arguments) -> i32 {
    if let Some(path) = &parsed.stdin {
        return fix_stdin(config, norms, parsed, path);
    }
    let (mut changed, mut applied, mut errors, mut warnings, mut unsafe_left) = (0, 0, 0, 0, 0);
    let mut left_unjudged = Unjudged::default();
    let mut failure = None;
    let diff = parsed.diff;
    let options = FixOptions::new(config, parsed);
    let mut reported: BTreeMap<String, usize> = BTreeMap::new();
    let only = match named(config, parsed) {
        Ok(only) => only,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    let mut out = std::io::stdout().lock();
    let listed = for_each_file(
        config,
        norms,
        parsed,
        walked(config, only.as_ref()),
        only.as_ref(),
        passes(
            |path, relative, mode| {
                let text = read_text(path).map_err(|error| (USAGE, format!("regula: {error}")))?;
                Ok(fix_load(path, relative, text, mode, options.diff))
            },
            |norms, file, context| early_check(norms, file, options.generated, context),
            |norms, file, early, index| fix_parsed(norms, file, options, early, index),
        )
        .rechecking(),
        |_, result| {
            let mut fixed = match result {
                Ok(fixed) => fixed,
                Err((code, message)) => {
                    eprintln!("{message}");
                    failure = Some(code);
                    return false;
                }
            };
            if let Some(reason) = &fixed.stopped {
                eprintln!("{reason}");
            }
            if fixed.unreadable {
                errors += 1;
            }
            unsafe_left += fixed.unsafe_left;
            left_unjudged.add(std::mem::take(&mut fixed.unjudged));
            if let Some(patch) = &fixed.diff {
                let _ = write!(out, "{patch}");
                changed += 1;
                applied += fixed.applied;
            }
            if let Some((path, text)) = &fixed.write {
                match write_atomically(path, text) {
                    Ok(()) => {
                        changed += 1;
                        applied += fixed.applied;
                    }
                    Err(error) => {
                        eprintln!("regula: {}: not fixed: {error}", report::one_line(&path.to_string_lossy()));
                        errors += 1;
                    }
                }
            }
            match fixed.left {
                Ok(left) => {
                    for Remaining { line, norm, severity, suppressed } in left {
                        if suppressed {
                            let _ = writeln!(out, "{line}");
                            continue;
                        }
                        let count = reported.entry(norm).or_insert(0);
                        *count += 1;
                        if parsed.max_per_norm.is_none_or(|limit| *count <= limit) {
                            let _ = writeln!(out, "{line}");
                        }
                        match severity {
                            Severity::Error => errors += 1,
                            Severity::Warning => warnings += 1,
                            Severity::Info => {}
                        }
                    }
                    true
                }
                Err(message) => {
                    eprintln!("{message}");
                    failure = Some(FAILED);
                    false
                }
            }
        },
    );
    let listed = match listed {
        Ok(listed) => listed,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    if let Some(code) = failure {
        return code;
    }
    errors += limit_reports(config);
    sdk_note();
    let more = unsafe_more(unsafe_left) + &left_unjudged.clause();
    if diff {
        eprintln!("regula: {listed} files, {changed} would change by {applied} fixes{more}");
        print_timings(parsed);
        return if changed > 0 || errors > 0 { FINDINGS } else { CLEAN };
    }
    withheld_note(parsed.max_per_norm, &reported);
    let _ = writeln!(
        out,
        "{listed} files, {changed} changed by {applied} fixes; {errors} errors, {warnings} warnings left{more}"
    );
    print_timings(parsed);
    fails(parsed.fail_level, errors, warnings)
}

fn unsafe_more(count: usize) -> String {
    if count == 0 { String::new() } else { format!("; {count} more can be fixed with --unsafe") }
}

struct Remaining {
    line: String,
    norm: String,
    severity: Severity,
    suppressed: bool,
}

type Left = Vec<Remaining>;

#[derive(Clone, Copy)]
struct FixOptions<'a> {
    unsafe_fixes: bool,
    diff: bool,
    writes: bool,
    generated: &'a [String],
    show_suppressed: bool,
}

impl<'a> FixOptions<'a> {
    fn new(config: &'a Config, parsed: &Arguments) -> Self {
        Self {
            unsafe_fixes: parsed.unsafe_fixes,
            diff: parsed.diff,
            writes: !parsed.diff && parsed.stdin.is_none(),
            generated: &config.generated,
            show_suppressed: parsed.show_suppressed,
        }
    }
}

struct FixedFile {
    stopped: Option<String>,
    unreadable: bool,
    write: Option<(PathBuf, String)>,
    diff: Option<String>,
    applied: usize,
    unsafe_left: usize,
    unjudged: Vec<String>,
    left: Result<Left, String>,
}

impl FixedFile {
    fn untouched(stopped: Option<String>, unreadable: bool) -> Self {
        Self {
            stopped,
            unreadable,
            write: None,
            diff: None,
            applied: 0,
            unsafe_left: 0,
            unjudged: Vec::new(),
            left: Ok(Vec::new()),
        }
    }
}

fn fix_load(
    path: &Path,
    relative: &str,
    text: Result<String, String>,
    mode: LanguageMode,
    on_disk: bool,
) -> Loaded<FixedFile> {
    match text {
        Ok(text) => Loaded::Parsed(parse_read(path, relative, text, mode, on_disk)),
        Err(reason) => Loaded::Settled(FixedFile::untouched(
            Some(format!(
                "regula: {}: read with errors, so it will not be fixed: {reason}",
                report::one_line(relative)
            )),
            true,
        )),
    }
}

fn fix_parsed(
    norms: &[Configured],
    file: SourceFile,
    options: FixOptions<'_>,
    early: Option<Early>,
    scope: Scope<'_>,
) -> Result<FixedFile, Stop> {
    let FixOptions { unsafe_fixes, diff, writes, generated, show_suppressed } = options;
    let mode = file.read_in();
    let failed = format!("regula: {}: ", file.path);
    let placed = match plan(early, &file, generated, scope) {
        Ok(Plan::Skip) => return Ok(FixedFile::untouched(None, false)),
        Ok(Plan::Placed(placed, _)) => Some(placed),
        Ok(Plan::Full) => None,
        Err(error) => return Err((FAILED, failed + &error)),
    };
    let text = file.text.clone();
    let path = file.location.clone().unwrap_or_else(|| PathBuf::from(&file.path));
    let locked = writes && !writable(&path);
    let fixed = if locked {
        engine::unfixed(norms, file, placed)
    } else {
        engine::fix_file(norms, file, unsafe_fixes, mode, placed)
    }
    .map_err(|error| (FAILED, failed + &error))?;
    let file = &fixed.file;
    let relative = &file.path;
    let stopped = if locked {
        Some(format!("regula: {}: not fixed: the file cannot be written", report::one_line(relative)))
    } else {
        fixed.stopped.as_ref().map(|reason| format!("regula: {}: {reason}", report::one_line(relative)))
    };
    let unsafe_left = if unsafe_fixes {
        0
    } else {
        fixed
            .kept
            .iter()
            .filter(|finding| engine::can_fix(norms, finding, true) && !engine::can_fix(norms, finding, false))
            .count()
    };
    let unjudged = unjudged(norms, file);
    if diff {
        let patch = (file.text != text).then(|| crate::diff::unified(relative, &text, &file.text));
        return Ok(FixedFile {
            diff: patch,
            applied: fixed.applied,
            unsafe_left,
            unjudged,
            ..FixedFile::untouched(stopped, file.has_errors())
        });
    }
    let write = (file.text != text).then(|| (path, file.text.clone()));
    let left = Ok(remaining(norms, &fixed, show_suppressed));
    Ok(FixedFile {
        stopped,
        unreadable: file.has_errors() || locked,
        write,
        diff: None,
        applied: fixed.applied,
        unsafe_left,
        unjudged,
        left,
    })
}

fn remaining(norms: &[Configured], fixed: &engine::Fixed, show_suppressed: bool) -> Left {
    let file = &fixed.file;
    let listed = |finding: &crate::norm::Finding, marker: String| Remaining {
        line: report::text_line(file, finding, engine::can_fix(norms, finding, true)) + &marker,
        norm: finding.norm.clone(),
        severity: finding.severity,
        suppressed: !marker.is_empty(),
    };
    if !show_suppressed {
        return fixed.kept.iter().map(|finding| listed(finding, String::new())).collect();
    }
    let mut all: Vec<(usize, &str, Remaining)> = Vec::new();
    for finding in &fixed.kept {
        all.push((finding.start, finding.norm.as_str(), listed(finding, String::new())));
    }
    for (finding, reason) in &fixed.suppressed {
        let marker = report::suppressed_marker(Some(reason.as_deref()));
        all.push((finding.start, finding.norm.as_str(), listed(finding, marker)));
    }
    all.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    all.into_iter().map(|(_, _, remaining)| remaining).collect()
}

fn fix_stdin(config: &Config, norms: &[Configured], parsed: &Arguments, path: &Path) -> i32 {
    let mut bytes = Vec::new();
    if let Err(error) = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes) {
        eprintln!("regula: standard input: {error}");
        return USAGE;
    }
    let (location, relative) = match stdin_path(config, path) {
        Ok(found) => found,
        Err(error) => {
            eprintln!("regula: {error}");
            return USAGE;
        }
    };
    let mut out = std::io::stdout().lock();
    let unchanged = |out: &mut std::io::StdoutLock<'_>| {
        if !parsed.diff {
            let _ = out.write_all(&bytes);
        }
    };
    let notice = left_out_notice(config, &relative, false);
    let selected = notice.is_none();
    if let Some(notice) = notice {
        eprintln!("{notice}");
    }
    if !selected {
        unchanged(&mut out);
        return CLEAN;
    }
    let text = decode(bytes.clone());
    let options = FixOptions::new(config, parsed);
    let only = Only::files(HashSet::from([relative.clone()]));
    let mut captured = None;
    let mut failure = None;
    let listed = for_each_file(
        config,
        norms,
        parsed,
        stdin_listing(config, true, location, relative.clone()),
        Some(&only),
        passes(
            |path, found, mode| {
                if found == relative {
                    return Ok(fix_load(path, found, text.clone(), mode, false));
                }
                let text = read_text(path).map_err(|error| (USAGE, format!("regula: {error}")))?;
                Ok(fix_load(path, found, text, mode, true))
            },
            |norms, file, context| early_check(norms, file, options.generated, context),
            |norms, file, early, index| {
                if file.path != relative {
                    return Ok(FixedFile::untouched(None, false));
                }
                fix_parsed(norms, file, options, early, index)
            },
        )
        .rechecking()
        .staged(),
        |_, result| {
            match result {
                Ok(fixed) => captured = Some(fixed),
                Err(stop) => failure = Some(stop),
            }
            false
        },
    );
    if let Err(error) = listed {
        eprintln!("regula: {error}");
        unchanged(&mut out);
        return USAGE;
    }
    if let Some((code, message)) = failure {
        eprintln!("{message}");
        unchanged(&mut out);
        return code;
    }
    let Some(mut fixed) = captured else {
        unchanged(&mut out);
        return CLEAN;
    };
    let (mut errors, mut warnings) = (0, 0);
    if let Some(reason) = &fixed.stopped {
        eprintln!("{reason}");
    }
    if fixed.unreadable {
        errors += 1;
    }
    let changed = usize::from(fixed.diff.is_some() || fixed.write.is_some());
    match (&fixed.diff, &fixed.write) {
        (Some(patch), _) => {
            let _ = write!(out, "{patch}");
        }
        (None, _) if parsed.diff => {}
        (None, Some((_, text))) => {
            let _ = out.write_all(text.as_bytes());
        }
        (None, None) => {
            let _ = out.write_all(&bytes);
        }
    }
    let _ = out.flush();
    let left = match fixed.left {
        Ok(left) => left,
        Err(message) => {
            eprintln!("{message}");
            return FAILED;
        }
    };
    let mut reported: BTreeMap<String, usize> = BTreeMap::new();
    for Remaining { line, norm, severity, suppressed } in left {
        if suppressed {
            eprintln!("{line}");
            continue;
        }
        let count = reported.entry(norm).or_insert(0);
        *count += 1;
        if parsed.max_per_norm.is_none_or(|limit| *count <= limit) {
            eprintln!("{line}");
        }
        match severity {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
            Severity::Info => {}
        }
    }
    errors += limit_reports(config);
    sdk_note();
    let mut left_unjudged = Unjudged::default();
    left_unjudged.add(std::mem::take(&mut fixed.unjudged));
    let more = unsafe_more(fixed.unsafe_left) + &left_unjudged.clause();
    if parsed.diff {
        eprintln!("regula: 1 files, {changed} would change by {} fixes{more}", fixed.applied);
        print_timings(parsed);
        return if changed > 0 || errors > 0 { FINDINGS } else { CLEAN };
    }
    withheld_note(parsed.max_per_norm, &reported);
    eprintln!("1 files, {changed} changed by {} fixes; {errors} errors, {warnings} warnings left{more}", fixed.applied);
    print_timings(parsed);
    fails(parsed.fail_level, errors, warnings)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[expect(unsafe_code, reason = "extended attributes are only reachable through the listxattr family")]
fn copy_extended_attributes(from: &Path, to: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(from), Ok(to)) =
        (std::ffi::CString::new(from.as_os_str().as_bytes()), std::ffi::CString::new(to.as_os_str().as_bytes()))
    else {
        return false;
    };
    #[cfg(target_os = "macos")]
    // SAFETY: from is NUL-terminated and the buffer pointer is either null with size 0 or writable for size bytes.
    let list = |buffer: *mut libc::c_char, size: usize| unsafe { libc::listxattr(from.as_ptr(), buffer, size, 0) };
    #[cfg(target_os = "linux")]
    // SAFETY: from is NUL-terminated and the buffer pointer is either null with size 0 or writable for size bytes.
    let list = |buffer: *mut libc::c_char, size: usize| unsafe { libc::listxattr(from.as_ptr(), buffer, size) };
    let Ok(size) = usize::try_from(list(std::ptr::null_mut(), 0)) else { return false };
    if size == 0 {
        return true;
    }
    let mut names = vec![0u8; size];
    let Ok(size) = usize::try_from(list(names.as_mut_ptr().cast(), names.len())) else { return false };
    let bytes = &names[..size.min(names.len())];
    for name in bytes.split(|&byte| byte == 0).filter(|name| !name.is_empty()) {
        let Ok(name) = std::ffi::CString::new(name) else { return false };
        #[cfg(target_os = "macos")]
        // SAFETY: both strings are NUL-terminated and the value pointer is null with size 0 or writable for size.
        let get = |value: *mut libc::c_void, size: usize| unsafe {
            libc::getxattr(from.as_ptr(), name.as_ptr(), value, size, 0, 0)
        };
        #[cfg(target_os = "linux")]
        // SAFETY: both strings are NUL-terminated and the value pointer is null with size 0 or writable for size.
        let get = |value: *mut libc::c_void, size: usize| unsafe {
            libc::getxattr(from.as_ptr(), name.as_ptr(), value, size)
        };
        let Ok(length) = usize::try_from(get(std::ptr::null_mut(), 0)) else { return false };
        let mut value = vec![0u8; length];
        let Ok(length) = usize::try_from(get(value.as_mut_ptr().cast(), value.len())) else { return false };
        #[cfg(target_os = "macos")]
        // SAFETY: both strings are NUL-terminated and value holds at least length initialized bytes.
        let set =
            unsafe { libc::setxattr(to.as_ptr(), name.as_ptr(), value.as_ptr().cast(), length.min(value.len()), 0, 0) };
        #[cfg(target_os = "linux")]
        // SAFETY: both strings are NUL-terminated and value holds at least length initialized bytes.
        let set =
            unsafe { libc::setxattr(to.as_ptr(), name.as_ptr(), value.as_ptr().cast(), length.min(value.len()), 0) };
        if set != 0 {
            return false;
        }
    }
    true
}

fn writable(path: &Path) -> bool {
    let resolved = std::fs::canonicalize(path);
    let path = resolved.as_deref().unwrap_or(path);
    std::fs::OpenOptions::new().write(true).open(path).is_ok()
}

fn write_in_place(path: &Path, text: &str) -> std::io::Result<()> {
    let original = std::fs::read(path)?;
    if let Some((probe, mut file)) = temporary_beside(path)? {
        let room = file.write_all(text.as_bytes()).and_then(|()| file.sync_all());
        drop(file);
        let _ = std::fs::remove_file(&probe);
        room?;
    }
    let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
    let written =
        file.write_all(text.as_bytes()).and_then(|()| file.set_len(text.len() as u64)).and_then(|()| file.sync_all());
    if written.is_err() {
        let _ = std::io::Seek::rewind(&mut file)
            .and_then(|_| file.write_all(&original))
            .and_then(|()| file.set_len(original.len() as u64));
    }
    written
}

fn temporary_beside(path: &Path) -> std::io::Result<Option<(PathBuf, std::fs::File)>> {
    use std::io::ErrorKind;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "missing file name"))?;
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut temporary_name = name.to_os_string();
        temporary_name.push(format!(".regula-tmp-{}-{sequence}", std::process::id()));
        let temporary = path.with_file_name(temporary_name);
        match std::fs::File::create_new(&temporary) {
            Ok(file) => return Ok(Some((temporary, file))),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return Ok(None),
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    let resolved = std::fs::canonicalize(path);
    let path = resolved.as_deref().unwrap_or(path);
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.as_ref().is_some_and(|metadata| metadata.nlink() > 1) {
            return write_in_place(path, text);
        }
    }
    let Some((temporary, mut file)) = temporary_beside(path)? else {
        return match metadata {
            Some(_) => write_in_place(path, text),
            None => std::fs::write(path, text),
        };
    };
    if let Err(error) = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    let kept = metadata.as_ref().is_none_or(|metadata| keeps_metadata(path, &temporary, &file, metadata));
    drop(file);
    if !kept {
        let _ = std::fs::remove_file(&temporary);
        return write_in_place(path, text);
    }
    let renamed = std::fs::rename(&temporary, path);
    if renamed.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    renamed
}

fn keeps_metadata(path: &Path, temporary: &Path, file: &std::fs::File, metadata: &std::fs::Metadata) -> bool {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if !copy_extended_attributes(path, temporary) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owned = file.metadata().is_ok_and(|own| own.uid() == metadata.uid() && own.gid() == metadata.gid());
        if !owned && std::os::unix::fs::fchown(file, Some(metadata.uid()), Some(metadata.gid())).is_err() {
            return false;
        }
    }
    let _ = (path, temporary);
    file.set_permissions(metadata.permissions()).is_ok()
}
