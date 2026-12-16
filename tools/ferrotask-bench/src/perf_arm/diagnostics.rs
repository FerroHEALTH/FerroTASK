// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What the arm leaves for a reader of a failed gate: the statements the
//! run made since the arm published its values, by calls, and the server's
//! warnings and errors. A statement is `pg_stat_statements`' normalised
//! text, so it carries no value, and every value the arm seeds is
//! synthetic. No specification governs the arm: our own design.

use std::path::Path;

use ferrotask_store::store::Store;

use super::ArmError;

/// The statements written, the most called first.
const STATEMENTS: i64 = 40;

/// The server log lines written, the last ones.
const LOG_LINES: usize = 200;

/// Writes `statements.tsv` and `server-warnings.log` into `out`, reading
/// the statements through `owner` and the log from the arm's `dir`.
pub(super) async fn write(owner: &Store, dir: &Path, out: &Path) -> Result<(), ArmError> {
    statements(owner, out, "statements.tsv").await?;
    let log = std::fs::read_to_string(dir.join("server.log"))?;
    std::fs::write(out.join("server-warnings.log"), warnings(&log))?;
    Ok(())
}

/// Writes the statements counted since the last reset, read through
/// `owner`, to the file `name` in `out`.
pub(super) async fn statements(owner: &Store, out: &Path, name: &str) -> Result<(), ArmError> {
    std::fs::create_dir_all(out)?;
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT s.calls, r.rolname::text, s.query FROM pg_stat_statements s \
         JOIN pg_roles r ON r.oid = s.userid \
         WHERE s.dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
         ORDER BY s.calls DESC LIMIT $1",
    )
    .bind(STATEMENTS)
    .fetch_all(owner.pool())
    .await?;
    std::fs::write(out.join(name), table(&rows))?;
    Ok(())
}

/// The rows as tab-separated lines of calls, role and statement, each
/// statement on one line.
fn table(rows: &[(i64, String, String)]) -> String {
    let mut lines = vec![String::from("calls\trole\tstatement")];
    lines.extend(rows.iter().map(|(calls, role, query)| {
        let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
        format!("{calls}\t{role}\t{query}")
    }));
    lines.join("\n") + "\n"
}

/// The last [`LOG_LINES`] lines of `log` at level `WARN` or `ERROR`.
fn warnings(log: &str) -> String {
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("WARN") || line.contains("ERROR"))
        .collect();
    let skipped = lines.len().saturating_sub(LOG_LINES);
    lines
        .into_iter()
        .skip(skipped)
        .flat_map(|line| [line, "\n"])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{table, warnings};

    #[test]
    fn a_statement_is_written_on_one_line_with_its_calls_and_role() {
        assert_eq!(
            "calls\trole\tstatement\n7\ttask_app\tSELECT a FROM b WHERE c = $1\n",
            table(&[(
                7,
                "task_app".to_owned(),
                "SELECT a\n  FROM b\n WHERE c = $1".to_owned()
            )])
        );
    }

    #[test]
    fn only_warnings_and_errors_of_the_server_log_are_kept() {
        assert_eq!(
            " WARN refused\n ERROR failed\n",
            warnings(" INFO started\n WARN refused\n DEBUG x\n ERROR failed\n")
        );
    }
}
