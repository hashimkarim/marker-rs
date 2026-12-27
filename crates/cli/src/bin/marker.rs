use marker_cli::{batch, options, run};

fn main() -> std::process::ExitCode {
    run(options::marker, batch::run)
}
