//! Process exit codes for subcommands. Extend, never renumber.
//!
//! [`TABLE`] is the documented contract: `ffdash --help` renders it and a
//! test checks the README carries every row.

pub(crate) const SUCCESS: i32 = 0;
/// A job failed, a scan/IO error, or a check found a problem.
pub(crate) const FAILURE: i32 = 1;
/// Bad flags, unknown/unreadable profile, bad profile file.
pub(crate) const USAGE: i32 = 2;
/// No video files / no pending jobs.
pub(crate) const NOTHING_TO_DO: i32 = 3;
/// Another ffdash run holds the tree's lock (EX_TEMPFAIL).
pub(crate) const LOCKED: i32 = 75;

/// Every exit code (as written in docs) and its meaning.
pub(crate) const TABLE: &[(&str, &str)] = &[
    ("0", "success"),
    (
        "1",
        "failure: a job failed, scan/IO error, doctor not ready, invalid profile in validate, import/export conflict",
    ),
    (
        "2",
        "usage: bad flags, unknown or unreadable profile, bad --profile-file, invalid profile name or file",
    ),
    (
        "3",
        "nothing to do: no video files or no pending jobs (encode, encode-one)",
    ),
    (
        "75",
        "another ffdash run holds the lock (encode, encode-one)",
    ),
    (
        "128+N",
        "terminated by signal N: 129 HUP, 130 INT, 143 TERM",
    ),
];

/// `ffdash --help` footer listing [`TABLE`].
pub(crate) fn help_text() -> String {
    let mut text = String::from("Exit codes:\n");
    for (code, meaning) in TABLE {
        text.push_str(&format!("  {:<6} {}\n", code, meaning));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_codes_are_unique_and_match_the_constants() {
        let codes: Vec<&str> = TABLE.iter().map(|(c, _)| *c).collect();
        let mut unique = codes.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), codes.len());
        let constants = [SUCCESS, FAILURE, USAGE, NOTHING_TO_DO, LOCKED];
        let numeric: Vec<i32> = codes.iter().filter_map(|c| c.parse().ok()).collect();
        assert_eq!(numeric, constants);
        assert_eq!(codes.last(), Some(&"128+N"));
        assert_eq!(ffdash::engine::signals::exit_code(15), 143);
    }

    #[test]
    fn readme_documents_every_row() {
        let readme = include_str!("../README.md");
        for (code, meaning) in TABLE {
            let row = format!("| `{}` | {} |", code, meaning);
            assert!(readme.contains(&row), "README.md lacks the row: {row}");
        }
    }
}
