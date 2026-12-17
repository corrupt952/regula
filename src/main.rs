fn main() {
    #[cfg(unix)]
    #[expect(unsafe_code, reason = "a command-line filter stops quietly when the reader of its output goes away")]
    // SAFETY: SIG_DFL is a valid disposition for SIGPIPE, set before any other thread starts.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(regula::cli::run(&arguments));
}
