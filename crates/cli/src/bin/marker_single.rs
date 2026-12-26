use marker_cli::{options, run, single};

fn main() -> std::process::ExitCode {
    run(options::marker_single, single::run)
}
