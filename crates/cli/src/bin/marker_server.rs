use marker_cli::{options, run, server};

fn main() -> std::process::ExitCode {
    run(options::marker_server, server::run_server)
}
