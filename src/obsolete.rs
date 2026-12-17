pub(crate) struct Table {
    pub renamed: &'static [(&'static str, &'static str)],
    pub removed: &'static [(&'static str, &'static str)],
}

#[cfg(not(test))]
pub(crate) const NORMS: Table = Table { renamed: &[], removed: &[] };

#[cfg(test)]
pub(crate) const NORMS: Table =
    Table { renamed: &[("no-prints", "no-print")], removed: &[("no-nslog", "Swift code does not call NSLog")] };

pub(crate) struct RenamedOption {
    pub norm: &'static str,
    pub old: &'static str,
    pub new: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

#[cfg(not(test))]
pub(crate) const OPTIONS: &[RenamedOption] = &[];

#[cfg(test)]
pub(crate) const OPTIONS: &[RenamedOption] =
    &[RenamedOption { norm: "fixture", old: "mode", new: "enforced_style", values: &[("old", "new")] }];

pub(crate) fn rename_options(id: &str, settings: &mut toml::Table, place: &str, warnings: &mut Vec<String>) {
    for option in OPTIONS.iter().filter(|option| option.norm == id) {
        let Some(old) = settings.get(option.old).and_then(toml::Value::as_str) else { continue };
        let Some((_, new)) = option.values.iter().find(|(known, _)| *known == old) else { continue };
        let (from, to) = (option.old, option.new);
        warnings.push(format!(
            "{place} sets `norms.{id}.{from} = \"{old}\"`, which is now `{to} = \"{new}\"`; it is read that way, so rename it"
        ));
        settings.remove(from);
        if !settings.contains_key(to) {
            settings.insert(to.to_string(), toml::Value::String(new.to_string()));
        }
    }
}

pub(crate) enum Lookup {
    Current,
    Renamed(&'static str),
    Removed(&'static str),
}

impl Table {
    pub(crate) fn lookup(&self, id: &str) -> Lookup {
        if let Some((_, new)) = self.renamed.iter().find(|(old, _)| *old == id) {
            return Lookup::Renamed(new);
        }
        if let Some((_, reason)) = self.removed.iter().find(|(old, _)| *old == id) {
            return Lookup::Removed(reason);
        }
        Lookup::Current
    }

    pub(crate) fn renamed_warning(old: &str, new: &str, place: &str) -> String {
        format!("{place} names `{old}`, which is now `{new}`; it is read as `{new}`, so rename it")
    }

    pub(crate) fn removed_error(old: &str, reason: &str, place: &str) -> String {
        format!("{place} names `{old}`, a norm regula no longer has: {reason}")
    }

    pub(crate) fn resolve(&self, ids: &mut [String], place: &str, warnings: &mut Vec<String>) -> Result<(), String> {
        for id in ids.iter_mut() {
            match self.lookup(id) {
                Lookup::Current => {}
                Lookup::Renamed(new) => {
                    warnings.push(Self::renamed_warning(id, new, place));
                    *id = new.to_string();
                }
                Lookup::Removed(reason) => return Err(Self::removed_error(id, reason, place)),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn resolve_WithARenamedId_ReadsItAsTheNewOneAndWarns() {
        let mut ids = vec!["no-prints".to_string(), "final-class".to_string()];
        let mut warnings = Vec::new();

        NORMS.resolve(&mut ids, "--only", &mut warnings).unwrap();

        assert_eq!(ids, vec!["no-print", "final-class"]);
        assert_eq!(
            warnings,
            vec!["--only names `no-prints`, which is now `no-print`; it is read as `no-print`, so rename it"]
        );
    }

    #[test]
    fn resolve_WithARemovedId_SaysWhy() {
        let mut ids = vec!["no-nslog".to_string()];

        let error = NORMS.resolve(&mut ids, "--except", &mut Vec::new()).unwrap_err();

        assert_eq!(error, "--except names `no-nslog`, a norm regula no longer has: Swift code does not call NSLog");
    }

    #[test]
    fn renameOptions_WithARenamedOptionValue_ReadsItAsTheNewOneAndWarnsOnce() {
        let mut settings = toml::Table::new();
        settings.insert("mode".to_string(), toml::Value::String("old".to_string()));
        let mut warnings = Vec::new();

        rename_options("fixture", &mut settings, "regula.toml", &mut warnings);

        assert_eq!(settings.get("mode"), None);
        assert_eq!(settings.get("enforced_style").and_then(toml::Value::as_str), Some("new"));
        assert_eq!(
            warnings,
            vec![
                "regula.toml sets `norms.fixture.mode = \"old\"`, which is now `enforced_style = \"new\"`; it is read that way, so rename it"
            ]
        );
    }
}
