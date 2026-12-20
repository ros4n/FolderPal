use regex::{Regex, RegexBuilder};

use crate::error::{Error, Result};
use crate::models::{MatchMode, Rule, RuleSpec};
use crate::util::{extension, human_size};

pub struct Facts<'a> {
    pub file_name: &'a str,
    pub size: u64,
    /// Number of sub-folders between the watched root and the file.
    pub depth: usize,
}

pub struct CompiledRule {
    pub rule: Rule,
    scope: Option<Regex>,
    pattern: Option<Regex>,
    extensions: Vec<String>,
}

fn build(pattern: &str, case_insensitive: bool) -> Result<Regex> {
    Ok(RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .size_limit(1 << 20)
        .build()?)
}

/// Turns a `;`/`,` separated wildcard list (`*.pdf; report_??.docx`) into one anchored regex.
pub fn wildcard_regex(patterns: &str) -> Result<Option<Regex>> {
    let alternatives: Vec<String> = patterns
        .split([';', ','])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            p.chars()
                .map(|c| match c {
                    '*' => ".*".to_string(),
                    '?' => ".".to_string(),
                    other => regex::escape(&other.to_string()),
                })
                .collect::<String>()
        })
        .collect();
    if alternatives.is_empty() {
        return Ok(None);
    }
    build(&format!("^(?:{})$", alternatives.join("|")), true).map(Some)
}

fn clean_extensions(list: &[String]) -> Vec<String> {
    list.iter()
        .map(|e| {
            e.trim()
                .trim_start_matches('*')
                .trim_start_matches('.')
                .to_lowercase()
        })
        .filter(|e| !e.is_empty())
        .collect()
}

impl CompiledRule {
    pub fn compile(rule: Rule) -> Result<Self> {
        use RuleSpec::*;
        let valid = match &rule.spec {
            RequiredPaths { paths } | ForbiddenPaths { paths } => {
                rule.target == "folder"
                    && !paths.is_empty()
                    && paths.iter().all(|p| {
                        !p.trim().is_empty()
                            && std::path::Path::new(p)
                                .components()
                                .all(|c| matches!(c, std::path::Component::Normal(_)))
                    })
            }
            MaxFiles { .. } | MinFiles { .. } | MaxTotalSize { .. } | NoEmptyFolders => {
                rule.target == "folder"
            }
            FilenamePattern { .. } | Lowercase | Uppercase | PathPattern { .. } => {
                matches!(rule.target.as_str(), "file" | "folder")
            }
            MaxAge { days } => rule.target == "file" && *days >= 0,
            _ => rule.target == "file",
        };
        if !valid {
            return Err(Error::msg("Check the rule target and relative paths"));
        }
        let scope = match rule.scope.as_deref() {
            Some(scope) => wildcard_regex(scope)?,
            None => None,
        };
        let mut pattern = None;
        let mut extensions = Vec::new();
        match &rule.spec {
            RuleSpec::PathPattern { pattern: source }
            | RuleSpec::FilenamePattern {
                pattern: source, ..
            } => {
                if source.trim().is_empty() {
                    return Err(Error::msg("The pattern cannot be empty"));
                }
                pattern = Some(build(source, false)?);
            }
            RuleSpec::AllowedExtensions { extensions: list }
            | RuleSpec::ForbiddenExtensions { extensions: list } => {
                extensions = clean_extensions(list);
                if extensions.is_empty() {
                    return Err(Error::msg("List at least one extension"));
                }
            }
            RuleSpec::MaxNameLength { length } if *length == 0 => {
                return Err(Error::msg("The name length limit must be at least 1"));
            }
            _ => {}
        }
        Ok(CompiledRule {
            rule,
            scope,
            pattern,
            extensions,
        })
    }

    pub fn applies(&self, folder_id: i64, file_name: &str) -> bool {
        self.rule.enabled
            && self.rule.folder_id.map_or(true, |id| id == folder_id)
            && self.scope.as_ref().map_or(true, |s| s.is_match(file_name))
    }

    /// Returns the violation message, or `None` when the file satisfies the rule.
    /// `NoDuplicates` needs the file index and is evaluated by the contract module.
    pub fn contextual(&self, facts: &Facts, path: &str, mtime: i64) -> Option<String> {
        use RuleSpec::*;
        match &self.rule.spec {
            PathPattern { pattern } => self
                .pattern
                .as_ref()
                .filter(|re| !re.is_match(path))
                .map(|_| format!("Path must match {pattern}")),
            MaxAge { days } => (crate::util::now_ms().saturating_sub(mtime)
                > days.saturating_mul(86_400_000))
            .then(|| format!("Last modified over {days} days ago")),
            ModifiedBefore { timestamp } => {
                (mtime < *timestamp).then(|| "Modified before the freshness cutoff".into())
            }
            _ => self.check(facts),
        }
    }
    pub fn check(&self, facts: &Facts) -> Option<String> {
        match &self.rule.spec {
            RuleSpec::FilenamePattern { pattern, mode } => {
                let matched = self.pattern.as_ref()?.is_match(facts.file_name);
                match (mode, matched) {
                    (MatchMode::Must, false) => Some(format!(
                        "Name does not match the required pattern {pattern}"
                    )),
                    (MatchMode::MustNot, true) => {
                        Some(format!("Name matches the forbidden pattern {pattern}"))
                    }
                    _ => None,
                }
            }
            RuleSpec::AllowedExtensions { .. } => match extension(facts.file_name) {
                Some(ext) if self.extensions.contains(&ext) => None,
                Some(ext) => Some(format!(
                    "Extension .{ext} is not allowed here (allowed: {})",
                    self.extensions.join(", ")
                )),
                None => Some(format!(
                    "File has no extension (allowed: {})",
                    self.extensions.join(", ")
                )),
            },
            RuleSpec::ForbiddenExtensions { .. } => extension(facts.file_name)
                .filter(|ext| self.extensions.contains(ext))
                .map(|ext| format!("Extension .{ext} is forbidden here")),
            RuleSpec::MaxSize { bytes } => (facts.size > *bytes).then(|| {
                format!(
                    "File is {} (limit {})",
                    human_size(facts.size),
                    human_size(*bytes)
                )
            }),
            RuleSpec::NotEmpty => (facts.size == 0).then(|| "File is empty".to_string()),
            RuleSpec::MaxNameLength { length } => {
                let count = facts.file_name.chars().count();
                (count > *length)
                    .then(|| format!("Name is {count} characters long (limit {length})"))
            }
            RuleSpec::MaxDepth { depth } => (facts.depth > *depth).then(|| {
                format!(
                    "File is nested {} folders deep (limit {depth})",
                    facts.depth
                )
            }),
            RuleSpec::Lowercase => (facts.file_name.to_lowercase() != facts.file_name)
                .then(|| "Use lowercase names".into()),
            RuleSpec::Uppercase => (facts.file_name.to_uppercase() != facts.file_name)
                .then(|| "Use uppercase names".into()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(spec: RuleSpec, scope: Option<&str>) -> CompiledRule {
        CompiledRule::compile(Rule {
            target: "file".into(),
            id: 1,
            folder_id: None,
            name: "test".into(),
            scope: scope.map(str::to_string),
            severity: "warning".into(),
            enabled: true,
            spec,
            created_at: 0,
        })
        .unwrap()
    }

    fn facts(file_name: &str, size: u64, depth: usize) -> Facts<'_> {
        Facts {
            file_name,
            size,
            depth,
        }
    }

    #[test]
    fn wildcard_lists_are_anchored_and_case_insensitive() {
        let re = wildcard_regex("*.PDF; report_??.docx").unwrap().unwrap();
        assert!(re.is_match("invoice.pdf"));
        assert!(re.is_match("Report_01.DOCX"));
        assert!(!re.is_match("report_001.docx"));
        assert!(!re.is_match("invoice.pdf.exe"));
        assert!(wildcard_regex(" ; ").unwrap().is_none());
    }

    #[test]
    fn wildcard_escapes_regex_metacharacters() {
        let re = wildcard_regex("a+b(1).txt").unwrap().unwrap();
        assert!(re.is_match("a+b(1).txt"));
        assert!(!re.is_match("aab1.txt"));
    }

    #[test]
    fn filename_pattern_modes() {
        let must = rule(
            RuleSpec::FilenamePattern {
                pattern: r"^\d{4}-\d{2}-\d{2}_".into(),
                mode: MatchMode::Must,
            },
            None,
        );
        assert!(must.check(&facts("2026-01-05_notes.md", 1, 0)).is_none());
        assert!(must.check(&facts("notes.md", 1, 0)).is_some());

        let must_not = rule(
            RuleSpec::FilenamePattern {
                pattern: r"\s".into(),
                mode: MatchMode::MustNot,
            },
            None,
        );
        assert!(must_not.check(&facts("my file.txt", 1, 0)).is_some());
        assert!(must_not.check(&facts("my_file.txt", 1, 0)).is_none());
    }

    #[test]
    fn extension_rules_normalise_input() {
        let allowed = rule(
            RuleSpec::AllowedExtensions {
                extensions: vec![".PDF".into(), "*.docx".into()],
            },
            None,
        );
        assert!(allowed.check(&facts("a.Pdf", 1, 0)).is_none());
        assert!(allowed.check(&facts("a.exe", 1, 0)).is_some());
        assert!(allowed.check(&facts("README", 1, 0)).is_some());

        let forbidden = rule(
            RuleSpec::ForbiddenExtensions {
                extensions: vec!["exe".into()],
            },
            None,
        );
        assert!(forbidden.check(&facts("setup.EXE", 1, 0)).is_some());
        assert!(forbidden.check(&facts("README", 1, 0)).is_none());
    }

    #[test]
    fn size_length_and_depth_limits_are_inclusive() {
        let size = rule(RuleSpec::MaxSize { bytes: 10 }, None);
        assert!(size.check(&facts("a", 10, 0)).is_none());
        assert!(size.check(&facts("a", 11, 0)).is_some());

        let length = rule(RuleSpec::MaxNameLength { length: 5 }, None);
        assert!(length.check(&facts("abcde", 1, 0)).is_none());
        assert!(length.check(&facts("abcdef", 1, 0)).is_some());

        let depth = rule(RuleSpec::MaxDepth { depth: 1 }, None);
        assert!(depth.check(&facts("a", 1, 1)).is_none());
        assert!(depth.check(&facts("a", 1, 2)).is_some());

        assert!(rule(RuleSpec::NotEmpty, None)
            .check(&facts("a", 0, 0))
            .is_some());
    }

    #[test]
    fn scope_and_folder_limit_where_a_rule_applies() {
        let mut scoped = rule(RuleSpec::NotEmpty, Some("*.pdf"));
        assert!(scoped.applies(7, "a.pdf"));
        assert!(!scoped.applies(7, "a.txt"));
        scoped.rule.folder_id = Some(3);
        assert!(!scoped.applies(7, "a.pdf"));
        scoped.rule.enabled = false;
        assert!(!scoped.applies(3, "a.pdf"));
    }

    #[test]
    fn invalid_rules_are_rejected() {
        let bad = |spec| {
            CompiledRule::compile(Rule {
                target: "file".into(),
                id: 1,
                folder_id: None,
                name: "bad".into(),
                scope: None,
                severity: "warning".into(),
                enabled: true,
                spec,
                created_at: 0,
            })
            .is_err()
        };
        assert!(bad(RuleSpec::FilenamePattern {
            pattern: "(".into(),
            mode: MatchMode::Must
        }));
        assert!(bad(RuleSpec::AllowedExtensions {
            extensions: vec![" ".into()]
        }));
    }
}
