//! pablock binary: CLI entry point (`pablock ui` opens the native window).

mod cli;
mod gui;

use std::io::IsTerminal;

use clap::{CommandFactory, Parser};

fn main() {
    let args = cli::Cli::parse();
    let result = match args.cmd {
        None if !std::io::stdin().is_terminal() => gui::run().map(|_| 0),
        None => {
            let _ = cli::Cli::command().print_help();
            Ok(0)
        }
        Some(cli::Cmd::Ui) => gui::run().map(|_| 0),
        Some(_) => cli::run(args),
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            cli::print_error(&e);
            std::process::exit(1);
        }
    }
}
