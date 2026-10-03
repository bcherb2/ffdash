//! Process exit codes for subcommands. Extend, never renumber.

pub(crate) const SUCCESS: i32 = 0;
/// A job failed, a scan/IO error, or a check found a problem.
pub(crate) const FAILURE: i32 = 1;
/// Bad flags, unknown/unreadable profile, bad profile file.
pub(crate) const USAGE: i32 = 2;
/// No video files / no pending jobs.
pub(crate) const NOTHING_TO_DO: i32 = 3;
/// Another ffdash run holds the tree's lock (EX_TEMPFAIL).
pub(crate) const LOCKED: i32 = 75;
