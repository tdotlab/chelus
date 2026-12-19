fn main() {
    // Fast-path internal background shell worker before clap or config parsing.
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 4 && args[1] == "__job-worker" {
        std::process::exit(chelus::tools::jobs::run_worker(&args[2], &args[3]));
    }
    std::process::exit(chelus::cli::run());
}
