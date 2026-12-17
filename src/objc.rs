use crate::headers::{Imported, Parsed};
use crate::module::{KeyMap, KeySet, name_key};

pub(crate) struct Entry {
    pub(crate) protocol: bool,
    pub(crate) imported: Imported,
    pub(crate) parents: Vec<u64>,
    members: Vec<u64>,
    module: u64,
    sole_designated_initializer: Option<bool>,
}

impl Entry {
    pub(crate) fn declares(&self, member: u64) -> bool {
        self.members.binary_search(&member).is_ok()
    }
}

#[derive(Default)]
pub(crate) struct Objc {
    entries: KeyMap<Entry>,
    c_notes: std::collections::HashMap<std::path::PathBuf, Vec<crate::cdecl::Note>>,
}

impl Objc {
    pub(crate) fn c_notes(&self) -> &std::collections::HashMap<std::path::PathBuf, Vec<crate::cdecl::Note>> {
        &self.c_notes
    }

    pub(crate) fn get(&self, name: u64) -> Option<&Entry> {
        self.entries.get(&name)
    }

    pub(crate) fn declared_in(&self, name: u64, module: u64) -> bool {
        self.entries.get(&name).is_some_and(|entry| entry.module == module)
    }

    pub(crate) fn one_designated_initializer(&self, name: u64) -> bool {
        self.get(name)
            .is_some_and(|entry| entry.imported == Imported::Class && entry.sole_designated_initializer == Some(true))
    }

    pub(crate) fn is_or_conforms(&self, name: u64, protocol: u64) -> bool {
        let mut seen = KeySet::default();
        let mut pending = vec![name];
        while let Some(name) = pending.pop() {
            if name == protocol {
                return true;
            }
            if seen.insert(name)
                && let Some(entry) = self.entries.get(&name)
            {
                pending.extend(&entry.parents);
            }
        }
        false
    }

    pub(crate) fn of_modules(headers: &[(&str, &str)]) -> Self {
        let mut objc = Self::default();
        for &(module, text) in headers {
            let key = name_key(module);
            let mut found = Vec::new();
            crate::headers::parse_header_into(text.as_bytes(), &mut Vec::new(), &mut found);
            objc.absorb(found.into_iter().map(|header| (header.parsed, key)).collect());
        }
        objc.seal();
        objc
    }

    #[cfg(test)]
    pub(crate) fn of_module(text: &str, module: &str) -> Self {
        Self::of_modules(&[(module, text)])
    }

    #[cfg(test)]
    pub(crate) fn of(text: &str) -> Self {
        Self::of_module(text, "")
    }

    fn seal(&mut self) {
        for entry in self.entries.values_mut() {
            entry.parents.sort_unstable();
            entry.parents.dedup();
            entry.parents.shrink_to_fit();
            entry.members.sort_unstable();
            entry.members.dedup();
            entry.members.shrink_to_fit();
        }
    }

    fn absorb(&mut self, parsed: Vec<(Parsed, u64)>) {
        for (item, module) in parsed {
            let entry = self.entries.entry(name_key(&item.name)).or_insert_with(|| Entry {
                protocol: item.protocol,
                imported: item.imported,
                parents: Vec::new(),
                members: Vec::new(),
                module,
                sole_designated_initializer: None,
            });
            if entry.imported != item.imported {
                entry.imported = Imported::Other;
            }
            if let Some(count) = item.initializers {
                entry.sole_designated_initializer =
                    Some(count == 1 && entry.sole_designated_initializer.unwrap_or(true));
            }
            entry.parents.extend(item.parents.iter().map(|parent| name_key(parent)));
            entry.members.extend(item.members.iter().map(|member| name_key(member)));
        }
    }
}

pub(crate) fn load_with(
    sources: &[crate::headers::Source<'_>],
    preloaded: Option<crate::headers::Preloaded>,
    jobs: usize,
) -> Objc {
    let mut reads = crate::headers::read_all_with(sources, preloaded, jobs);
    let mut c_notes = std::collections::HashMap::new();
    for group in &mut reads {
        for read in group {
            for (path, notes) in std::mem::take(&mut read.c_notes) {
                c_notes.entry(path).or_insert(notes);
            }
        }
    }
    let assembled: Vec<Vec<(Parsed, u64)>> = if reads.len() < 2 || jobs < 2 {
        reads.into_iter().map(crate::headers::assemble_in_modules).collect()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = reads
                .into_iter()
                .map(|reads| scope.spawn(move || crate::headers::assemble_in_modules(reads)))
                .collect();
            handles.into_iter().map(crate::threads::joined).collect()
        })
    };
    let mut objc = Objc { c_notes, ..Objc::default() };
    for parsed in assembled {
        objc.absorb(parsed);
    }
    objc.seal();
    objc
}

#[cfg(test)]
mod tests {
    #![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]

    use super::*;

    const TEXT: &str = "@protocol NSTableViewDelegate <NSControlTextEditingDelegate>\n@optional\n- (NSView *)tableView:(NSTableView *)tableView viewForTableColumn:(NSTableColumn *)column row:(NSInteger)row;\n@property (readonly) NSString *name;\n@end\n@interface NSView : NSResponder <NSAnimatablePropertyContainer>\n- (void)draw;\n@end\n";

    #[test]
    fn get_AProtocolMember_IsFoundByName() {
        let objc = Objc::of(TEXT);
        let delegate = objc.get(name_key("NSTableViewDelegate")).unwrap();

        assert!(delegate.protocol);
        assert!(delegate.declares(name_key("tableView")));
        assert!(delegate.declares(name_key("name")));
        assert!(!delegate.declares(name_key("helper")));
        assert!(!objc.get(name_key("NSView")).unwrap().protocol);
        assert!(objc.get(name_key("Missing")).is_none());
    }

    #[test]
    fn declared_in_AnEntryOfAModule_AnswersForThatModuleOnly() {
        let objc = Objc::of_module(TEXT, "AppKit");

        assert!(objc.declared_in(name_key("NSView"), name_key("AppKit")));
        assert!(!objc.declared_in(name_key("NSView"), name_key("XCUIAutomation")));
        assert!(!objc.declared_in(name_key("Missing"), name_key("AppKit")));
    }

    #[test]
    fn oneDesignatedInitializer_AcrossHeaders_RequiresAgreementBetweenClassDeclarations() {
        let one = "@interface Base : Root\n- (instancetype)init NS_DESIGNATED_INITIALIZER;\n@end\n";
        let category = "@interface Base (Extra) <Protocol>\n@end\n";
        let unknown = "@interface Base : Root\n- (instancetype)init;\n@end\n";
        let key = name_key("Base");

        assert!(Objc::of_modules(&[("Kit", one), ("Kit", one), ("Kit", category)]).one_designated_initializer(key));
        assert!(!Objc::of_modules(&[("Kit", one), ("Kit", unknown)]).one_designated_initializer(key));
    }

    #[test]
    fn is_or_conforms_AClassThroughItsSuperclass_FollowsTheParents() {
        let objc = Objc::of(
            "@protocol XCTMetric <NSObject>\n@end\n@interface XCTClockMetric : NSObject <XCTMetric>\n@end\n@interface Slow : XCTClockMetric\n@end\n@interface Other : NSObject\n@end\n",
        );

        assert!(objc.is_or_conforms(name_key("XCTMetric"), name_key("XCTMetric")));
        assert!(objc.is_or_conforms(name_key("XCTClockMetric"), name_key("XCTMetric")));
        assert!(objc.is_or_conforms(name_key("Slow"), name_key("XCTMetric")));
        assert!(!objc.is_or_conforms(name_key("Other"), name_key("XCTMetric")));
    }
}
