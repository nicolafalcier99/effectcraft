//! `effectcraft-cli link-serve`: the command line tool as a Craft Link helper.
//!
//! FilmCraft starts it (or the application's own binary, `EffectCraft` with the serve flag) to
//! show an EffectCraft composition in a timeline with no render in between (a dynamic link).
//! Requests come on standard input, answers go to standard output and nothing else is written
//! there, so this subcommand prints nothing itself: no summary, no JSON document. Log lines and
//! the one line of a failure go to standard error.

use crate::{Args, Failure, usage_err};
use std::process::ExitCode;

/// Serve link requests on standard input and output until FilmCraft says `quit` or closes the
/// input. A failure is one line on standard error and a failing exit code.
pub fn run() -> ExitCode {
    effectcraft_link_host::host::run()
}

/// The `link-serve` arm of the subcommand table. The helper is told everything over its input, so
/// any argument or option is a usage error (which goes to standard error, with exit status 2);
/// that refuses the JSON output option too, whose error document would go to standard output.
/// A helper that failed has already said why on standard error and stopped what it started; the
/// process then ends with status 1 here, because the ordinary error path would say it a second time.
pub(super) fn command(args: &Args) -> Result<(), Failure> {
    if !args.pos.is_empty() || !args.opts.is_empty() || args.project.is_some() {
        return usage_err("link-serve takes no arguments: FilmCraft sends its requests on standard input");
    }
    if run() != ExitCode::SUCCESS {
        std::process::exit(1);
    }
    Ok(())
}
