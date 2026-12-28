//! mtop, a system monitor for Apple Silicon.

// Some states only ever come from real hardware.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod app;
mod cli;
mod config;
mod control;
mod demo;
mod filter;
mod fmt;
mod history;
mod json;
#[cfg(target_os = "macos")]
mod mac;
mod model;
mod run;
mod source;
mod svg;
mod table;
mod term;
mod theme;
mod ui;

use std::process::ExitCode;

fn main() -> ExitCode {
    // Closing the reading end of `mtop --json | head` shouldn't be an error.
    if std::env::args_os().len() > 1 {
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    }
    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(cli::Command::Run(args)) => args,
        Ok(cli::Command::Print(text)) => {
            print!("{text}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("mtop: {e}\nTry mtop --help");
            return ExitCode::from(2);
        }
    };
    match run::run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mtop: {e}");
            ExitCode::FAILURE
        }
    }
}
