// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every enumeration in the two committed draft schemas lists the items its
//! table in the text lists, in order, and none is empty (FerroTASK #918).

// NOTE: an integration test always has cfg(test); the module carries it so the
// test-scoped relaxations of clippy.toml reach the helpers.
#[cfg(test)]
mod enumerations {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// Each enumeration table of `text` by name, with the items its rows list:
    /// the first cell of a `|` row, or every entry of a `2+|` list row.
    fn tables(text: &str, out: &mut BTreeMap<String, Vec<String>>) {
        let mut current: Option<(String, bool)> = None;
        for line in text.lines() {
            if let Some(name) = line
                .strip_prefix("2+h|*")
                .and_then(|r| r.strip_suffix("* enumeration"))
            {
                out.insert(name.to_owned(), Vec::new());
                current = Some((name.to_owned(), false));
                continue;
            }
            let Some((name, described)) = current.as_mut() else {
                continue;
            };
            if line.starts_with("|===") || line.starts_with("2+h|") || line.starts_with("4+h|") {
                current = None;
                continue;
            }
            let cells: Vec<&str> = if let Some(list) = line.strip_prefix("2+|") {
                if !*described {
                    *described = true;
                    continue;
                }
                list.split(',').collect()
            } else if let Some(rest) = line.strip_prefix('|') {
                rest.split(" |").take(1).collect()
            } else {
                continue;
            };
            let items = out
                .get_mut(name.as_str())
                .expect("the table should have been opened");
            items.extend(cells.iter().map(|c| c.trim().trim_matches('`').to_owned()));
        }
    }

    /// The part of a schema this suite reads.
    #[derive(Debug, serde::Deserialize)]
    struct Schema {
        class_definitions: BTreeMap<String, Definition>,
    }

    /// A class definition, of which an enumeration carries its item names.
    #[derive(Debug, serde::Deserialize)]
    struct Definition {
        #[serde(rename = "_type")]
        kind: Option<String>,
        item_names: Option<Vec<String>>,
    }

    fn schema_enumerations(schema: &Path) -> BTreeMap<String, Vec<String>> {
        let schema: Schema = serde_json::from_str(&read(schema)).expect("the schema should parse");
        schema
            .class_definitions
            .into_iter()
            .filter(|(_, d)| d.kind.as_deref() == Some("P_BMM_ENUMERATION_STRING"))
            .map(|(name, d)| {
                let items = d
                    .item_names
                    .expect("an enumeration should carry item names");
                (name, items)
            })
            .collect()
    }

    fn check(texts: &[PathBuf], schema: &str) {
        let mut expected = BTreeMap::new();
        for text in texts {
            tables(&read(text), &mut expected);
        }
        assert!(
            !expected.is_empty(),
            "{schema}: the text holds enumeration tables"
        );
        let actual = schema_enumerations(&repo().join(schema));
        for (name, items) in &actual {
            assert!(!items.is_empty(), "{schema}: {name} lists no item");
        }
        for (name, items) in &expected {
            assert!(
                !items.is_empty(),
                "{schema}: the table of {name} lists no item"
            );
        }
        assert_eq!(
            actual, expected,
            "{schema}: the enumerations differ from their tables"
        );
    }

    #[test]
    fn the_proc_enumerations_list_their_tables_items() {
        check(
            &[repo().join("docs/drafts/proc/openehr_proc.adoc")],
            "docs/drafts/proc/openehr_proc_2.0.0-draft.bmm.json",
        );
    }

    #[test]
    fn the_cds_enumerations_list_their_tables_items() {
        let dir = repo().join("docs/drafts/cds");
        let mut chapters: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("the CDS chapters directory reads")
            .map(|e| e.expect("a directory entry reads").path())
            .filter(|p| {
                p.extension().is_some_and(|e| e == "adoc")
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("master"))
            })
            .collect();
        chapters.sort();
        check(
            &chapters,
            "docs/drafts/cds/openehr_cds_3.0.0-draft.bmm.json",
        );
    }
}
