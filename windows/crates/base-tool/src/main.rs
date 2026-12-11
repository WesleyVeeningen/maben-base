//! `base-tool`: runs SQL through the same drivers as the app (Sources/BaseTool). Commands arrive with the drivers.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => {
            println!("base-tool {}", base_core::VERSION);
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: base-tool --version");
            ExitCode::from(2)
        }
    }
}
