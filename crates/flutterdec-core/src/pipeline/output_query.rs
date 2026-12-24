// Reading back what `flutterdec decompile` wrote.

/// Why a question about an output directory could not be answered.
#[derive(Debug)]
pub enum OutputQueryError {
    IndexInvalid { path: PathBuf, detail: String },
    FunctionNotFound,
    FunctionAmbiguous { matches: Vec<u64> },
    SourceMismatch { path: PathBuf, function_id: u64 },
}

impl std::fmt::Display for OutputQueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IndexInvalid { path, detail } => write!(
                f,
                "{} is not an index this version of flutterdec can read: {detail}",
                path.display()
            ),
            Self::FunctionNotFound => write!(
                f,
                "no function in the output matches; list what it holds with `flutterdec functions`"
            ),
            Self::FunctionAmbiguous { matches } => {
                const LISTED: usize = 10;
                write!(f, "{} functions match, choose one:", matches.len())?;
                for id in matches.iter().take(LISTED) {
                    write!(f, " id:{id}")?;
                }
                if matches.len() > LISTED {
                    write!(f, " and {} more", matches.len() - LISTED)?;
                }
                Ok(())
            }
            Self::SourceMismatch { path, function_id } => write!(
                f,
                "{} does not hold id:{function_id} where index.json says it does; it changed after \
                 `decompile` wrote it, so run `decompile` again",
                path.display()
            ),
        }
    }
}

impl std::error::Error for OutputQueryError {}

fn output_query_error_category(error: &OutputQueryError) -> &'static str {
    match error {
        OutputQueryError::IndexInvalid { .. } => "output_index_invalid",
        OutputQueryError::FunctionNotFound => "function_not_found",
        OutputQueryError::FunctionAmbiguous { .. } => "function_ambiguous",
        OutputQueryError::SourceMismatch { .. } => "output_source_mismatch",
    }
}

/// Which functions to list. An empty filter matches every function.
///
/// `name`, `class` and `library` match any part of the value, ignoring case.
#[derive(Debug, Clone, Default)]
pub struct FunctionFilter {
    pub name: Option<String>,
    pub class: Option<String>,
    pub library: Option<String>,
    /// The whole package name, so `app` does not also select `app_links`.
    pub package: Option<String>,
}

impl FunctionFilter {
    fn matches(&self, entry: &LayoutEntry) -> bool {
        fn contains(wanted: &Option<String>, values: &[Option<&str>]) -> bool {
            wanted.as_ref().is_none_or(|wanted| {
                let wanted = wanted.to_lowercase();
                values
                    .iter()
                    .flatten()
                    .any(|value| value.to_lowercase().contains(&wanted))
            })
        }
        contains(&self.name, &entry_names(entry))
            && contains(&self.class, &[entry.class.as_deref()])
            && contains(&self.library, &[entry.library.as_deref()])
            && self.package.as_ref().is_none_or(|package| {
                entry.library.as_deref().and_then(package_from_library_uri)
                    == Some(package.as_str())
            })
    }

    fn names_exactly(&self, entry: &LayoutEntry) -> bool {
        self.name.as_ref().is_some_and(|wanted| {
            entry_names(entry)
                .iter()
                .flatten()
                .any(|name| name.eq_ignore_ascii_case(wanted))
        })
    }
}

fn entry_names(entry: &LayoutEntry) -> [Option<&str>; 3] {
    [
        Some(entry.name.as_str()),
        entry.model_name.as_deref(),
        entry.declared_name.as_deref(),
    ]
}

/// The functions one `decompile` run wrote.
#[derive(Debug)]
pub struct DecompileOutput {
    root: PathBuf,
    entries: Vec<LayoutEntry>,
}

impl DecompileOutput {
    pub fn open(root: &Path) -> Result<Self> {
        #[derive(serde::Deserialize)]
        struct Index {
            schema_version: u32,
            entries: Vec<LayoutEntry>,
        }

        let path = root.join("index.json");
        let bytes = read_input("index of a decompile output directory", &path)?;
        let invalid = |detail: String| OutputQueryError::IndexInvalid {
            path: path.clone(),
            detail,
        };
        let index: Index =
            serde_json::from_slice(&bytes).map_err(|err| invalid(err.to_string()))?;
        if !matches!(index.schema_version, 1 | 2) {
            let detail = format!("unsupported schema_version {}", index.schema_version);
            return Err(invalid(detail).into());
        }
        Ok(Self {
            root: root.to_path_buf(),
            entries: index.entries,
        })
    }

    pub fn function_count(&self) -> usize {
        self.entries.len()
    }

    /// Every match in index order, except that functions whose whole name is
    /// the one asked for come first.
    pub fn find(&self, filter: &FunctionFilter) -> Vec<&LayoutEntry> {
        let mut found: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| filter.matches(entry))
            .collect();
        found.sort_by_key(|entry| !filter.names_exactly(entry));
        found
    }

    pub fn function(&self, target: FunctionTarget) -> Result<&LayoutEntry, OutputQueryError> {
        let has_id = |entry: &LayoutEntry, id: u64| entry.function_id == id;
        let has_va = |entry: &LayoutEntry, va: u64| entry.entry_va == format!("0x{va:x}");
        let found: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| match target {
                FunctionTarget::FunctionId(id) => has_id(entry, id),
                FunctionTarget::EntryVa(va) => has_va(entry, va),
                FunctionTarget::Any(value) => has_id(entry, value) || has_va(entry, value),
            })
            .collect();
        match found.as_slice() {
            [] => Err(OutputQueryError::FunctionNotFound),
            [entry] => Ok(entry),
            _ => Err(OutputQueryError::FunctionAmbiguous {
                matches: found.iter().map(|entry| entry.function_id).collect(),
            }),
        }
    }

    /// The pseudocode of one function, without the rest of its library file.
    pub fn source(&self, entry: &LayoutEntry) -> Result<String> {
        let path = safe_join(&self.root, &entry.path)?;
        let bytes = read_input("recovered source", &path)?;
        let text = String::from_utf8_lossy(&bytes);
        let (Some(start), Some(end)) = (entry.line_start, entry.line_end) else {
            return Ok(text.into_owned());
        };
        let lines: Vec<&str> = text.lines().collect();
        let header = start.checked_sub(2).and_then(|index| lines.get(index));
        let body = start.checked_sub(1).and_then(|first| lines.get(first..end));
        match (header, body) {
            (Some(header), Some(body))
                if header.starts_with(&composed_header_prefix(entry.function_id)) =>
            {
                Ok(terminated(&body.join("\n")))
            }
            _ => Err(OutputQueryError::SourceMismatch {
                path,
                function_id: entry.function_id,
            }
            .into()),
        }
    }
}

#[cfg(test)]
mod output_query_tests {
    use super::*;

    fn entry(id: u64, name: &str, class: Option<&str>, library: Option<&str>) -> LayoutEntry {
        LayoutEntry {
            function_id: id,
            path: "lib/a.dart".to_string(),
            name: name.to_string(),
            model_name: Some(name.to_string()),
            name_provenance: Some(Provenance::Exact),
            name_is_composed: false,
            class: class.map(str::to_string),
            library: library.map(str::to_string),
            entry_va: format!("0x{:x}", id * 0x10),
            function_provenance: Some(Provenance::Derived),
            class_provenance: None,
            library_provenance: None,
            placement: Placement::Model,
            collision: false,
            detail_path: String::new(),
            line_start: None,
            line_end: None,
            declared_name: None,
        }
    }

    fn output(entries: Vec<LayoutEntry>) -> DecompileOutput {
        DecompileOutput {
            root: PathBuf::from("out"),
            entries,
        }
    }

    fn ids(found: &[&LayoutEntry]) -> Vec<u64> {
        found.iter().map(|entry| entry.function_id).collect()
    }

    #[test]
    fn filters_combine_and_whole_name_matches_come_first() {
        let output = output(vec![
            entry(1, "resend", Some("Sender"), Some("package:app/a.dart")),
            entry(2, "Send", Some("Sender"), Some("package:app/a.dart")),
            entry(3, "send", Some("Other"), Some("package:app_links/a.dart")),
            entry(4, "build", None, None),
        ]);
        let named = |name: &str| FunctionFilter {
            name: Some(name.to_string()),
            ..FunctionFilter::default()
        };

        assert_eq!(ids(&output.find(&FunctionFilter::default())), [1, 2, 3, 4]);
        assert_eq!(ids(&output.find(&named("SEND"))), [2, 3, 1]);
        assert_eq!(
            ids(&output.find(&FunctionFilter {
                class: Some("sender".to_string()),
                ..named("send")
            })),
            [2, 1]
        );
        assert_eq!(
            ids(&output.find(&FunctionFilter {
                package: Some("app".to_string()),
                ..FunctionFilter::default()
            })),
            [1, 2],
            "a package filter matched another package that starts the same way"
        );
        assert_eq!(
            ids(&output.find(&FunctionFilter {
                library: Some("links/A".to_string()),
                ..FunctionFilter::default()
            })),
            [3]
        );
        assert!(output.find(&named("absent")).is_empty());
    }

    #[test]
    fn a_target_that_matches_several_functions_is_refused_with_their_ids() {
        let mut shared = entry(2, "b", None, None);
        shared.entry_va = "0x10".to_string();
        let output = output(vec![
            entry(1, "a", None, None),
            shared,
            entry(16, "c", None, None),
        ]);

        assert_eq!(
            output
                .function(FunctionTarget::FunctionId(16))
                .expect("one id")
                .function_id,
            16
        );
        assert_eq!(
            output
                .function(FunctionTarget::EntryVa(0x100))
                .expect("one address")
                .function_id,
            16
        );
        for (target, expected) in [
            (FunctionTarget::EntryVa(0x10), vec![1, 2]),
            (FunctionTarget::Any(16), vec![1, 2, 16]),
        ] {
            match output.function(target) {
                Err(OutputQueryError::FunctionAmbiguous { matches }) => {
                    assert_eq!(matches, expected)
                }
                other => panic!("{target:?} was answered with {other:?}"),
            }
        }
        assert!(matches!(
            output.function(FunctionTarget::FunctionId(9)),
            Err(OutputQueryError::FunctionNotFound)
        ));
    }
}
