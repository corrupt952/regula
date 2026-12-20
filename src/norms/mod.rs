mod appkit_panel;
mod architecture;
mod array_contains_in_loop;
mod array_copy_in_loop;
mod array_removal;
pub(crate) mod bindings;
mod bugs;
mod calayer_shadow_path;
mod comments;
mod composition;
mod concatenation;
mod concurrency;
mod control_flow;
mod declarations;
mod declarations_unused;
mod delegates;
mod dictionary_default;
mod dispatch_global_in_loop;
mod ephemeral_url_session;
mod event_monitor;
mod fetch_in_loop;
mod files;
mod formatter_in_computed;
mod idiom_norms;
mod idioms;
mod lint;
mod log_only_catch;
mod loops;
mod metrics;
mod naming;
mod no_periodic_timer;
mod no_silent_try;
mod nodes;
mod numbers;
mod order;
mod privacy_manifest;
mod process;
mod references;
mod regex_in_loop;
mod safety;
mod string_count;
mod style;
mod substring_property;
mod suppression;
mod swift_testing;
mod swiftui;
mod testing;
mod types;
mod unused;
mod unwrap;
mod user_defaults;
mod uttype_info_plist;
mod xcstrings_localization;

pub(crate) use bugs::type_shape;
pub(crate) use declarations_unused::{is_inert_attribute, keeps_member};
pub(crate) use delegates::{delegate_assignment, delegate_call, held_at, parameter_types};
pub(crate) use metrics::ordered_operands;
pub(crate) use nodes::bare;
pub(crate) use references::{
    Operand, RECEIVER_PROTOCOLS, plain_storage, plus_operand, property_nominal, property_written,
};
pub(crate) use string_count::{callee_name, changed_words};
pub(crate) use swiftui::{
    BUILDER_MODIFIERS, INHERITING_MODIFIERS, held_type, helper_reference_names, holds_view_state, http_url_members,
    lazy_row_names, main_helper_calls, observable_macro,
};
pub(crate) use testing::{TestReferences, TestScopes};
pub(crate) use types::shapes;

use crate::norm::{Edit, Norm, Reporter};
use crate::syntax::{Context, Decl, SourceFile};
use regex::Regex;
use std::rc::Rc;

pub(crate) fn all() -> Vec<Box<dyn Norm>> {
    vec![
        Box::new(naming::ProtocolSuffix),
        Box::new(naming::BoolNamePrefix),
        Box::new(naming::EventHandlerPrefix),
        Box::new(naming::LocalizationKeyShape),
        Box::new(naming::ConstantNaming),
        Box::new(naming::TypeNameCase),
        Box::new(naming::IdentifierCase),
        Box::new(files::FileNameMatchesType),
        Box::new(files::OneTypePerFile),
        Box::new(files::ExtensionsAtEnd),
        Box::new(files::ExtensionFile),
        Box::new(files::TestableImportLast),
        Box::new(comments::MarkFormat),
        Box::new(comments::MarkSectionName),
        Box::new(order::MemberOrder),
        Box::new(style::RedundantTypeAnnotation),
        Box::new(style::FileprivateAtFileScope),
        Box::new(style::NoPrint),
        Box::new(style::FinalClass),
        Box::new(testing::TestsNoXctest),
        Box::new(testing::SuiteIsStruct),
        Box::new(testing::TestNameNoTestPrefix),
        Box::new(testing::TestNameShape),
        Box::new(testing::AaaMarkers),
        Box::new(testing::TestNoLoop),
        Box::new(testing::RedundantSuite),
        Box::new(testing::TestsNoRealIo),
        Box::new(testing::TestsNoSharedState),
        Box::new(architecture::ObservableMainActor),
        Box::new(architecture::PreviewPresent),
        Box::new(architecture::RestrictedImports),
        Box::new(architecture::RestrictedTypes),
        Box::new(architecture::PolicyShape),
        Box::new(composition::NoDefaultDependency),
        Box::new(composition::NoSystemDefault),
        Box::new(concurrency::NoUncheckedSendable),
        Box::new(concurrency::NoIsolationEscapeHatch),
        Box::new(concurrency::NoTaskDetached),
        Box::new(concurrency::TaskSleepNanoseconds),
        Box::new(concurrency::NoDispatchMainAsync),
        Box::new(dispatch_global_in_loop::DispatchGlobalAsyncInLoop),
        Box::new(concurrency::NoSemaphoreAsyncBridge),
        Box::new(concurrency::NonisolatedExtension),
        Box::new(concurrency::NoDispatchSyncInAsync),
        Box::new(concurrency::NoBlockingSleepInAsync),
        Box::new(concurrency::NoBlockingProcessInAsync),
        Box::new(safety::NoForceCast),
        Box::new(safety::NoForceTry),
        Box::new(no_silent_try::NoSilentTry),
        Box::new(no_periodic_timer::NoPeriodicTimer),
        Box::new(concatenation::ConcatenationReassignment),
        Box::new(safety::FatalErrorMessage),
        Box::new(safety::ClassDelegateProtocol),
        Box::new(safety::WeakDelegate),
        Box::new(safety::DuplicateImports),
        Box::new(string_count::StringCountInLoop),
        Box::new(substring_property::StoredSubstringProperty),
        Box::new(safety::UnhandledThrowingTask),
        Box::new(safety::PrivateSwiftUiState),
        Box::new(safety::ObservedObjectInitialValue),
        Box::new(safety::OnAppearTask),
        Box::new(safety::NsRangeStringCount),
        Box::new(safety::BalancedGState),
        Box::new(safety::LockWithoutDeferUnlock),
        Box::new(safety::StringIndexOffsetInLoop),
        Box::new(safety::FormatterInLoop),
        Box::new(formatter_in_computed::FormatterInComputedProperty),
        Box::new(fetch_in_loop::FetchInLoop),
        Box::new(regex_in_loop::RegexInLoop),
        Box::new(ephemeral_url_session::EphemeralUrlSession),
        Box::new(calayer_shadow_path::CalayerShadowWithoutPath),
        Box::new(process::ProcessPipeDeadlock),
        Box::new(appkit_panel::NonactivatingPanelHidesOnDeactivate),
        Box::new(user_defaults::NoUserDefaultsSynchronize),
        Box::new(privacy_manifest::PrivacyManifestUserDefaultsReason),
        Box::new(uttype_info_plist::UttypeExportedDeclaration),
        Box::new(xcstrings_localization::XcstringsLocalization),
        Box::new(safety::StateNonObservableClass),
        Box::new(swiftui::SwiftUiIdUuid),
        Box::new(swiftui::UnstableIdentifiableId),
        Box::new(swiftui::EnvironmentObjectNeverProvided),
        Box::new(swiftui::DeprecatedSwiftUiApiNorm),
        Box::new(swiftui::SwiftUiTextBundle),
        Box::new(swiftui::PreferObservableMacro),
        Box::new(swiftui::ForEachIdSelf),
        Box::new(swiftui::ForEachConstantViews),
        Box::new(swiftui::ForEachComputedData),
        Box::new(swiftui::SwiftUiConditionalModifierExtension),
        Box::new(swiftui::SwiftUiStoredViewClosure),
        Box::new(swiftui::EmptySwiftUiLocalizedLabel),
        Box::new(swiftui::EmptyButtonAction),
        Box::new(swiftui::PreferPreviewMacro),
        Box::new(swiftui::ExpensiveInitInBody),
        Box::new(swiftui::SyncReadOnMain),
        Box::new(swiftui::GuardedLayoutWrite),
        Box::new(safety::RedundantSendable),
        Box::new(swiftui::RedundantMainActorOnView),
        Box::new(suppression::RedundantSuppression),
        Box::new(suppression::RedundantEnable),
        Box::new(suppression::MissingEnable),
        Box::new(suppression::UnknownNormInSuppression),
        Box::new(suppression::SuppressionReason),
        Box::new(metrics::FunctionBodyLength),
        Box::new(metrics::TypeBodyLength),
        Box::new(metrics::FileLength),
        Box::new(metrics::CyclomaticComplexity),
        Box::new(metrics::CognitiveComplexity),
        Box::new(metrics::BlockNesting),
        Box::new(metrics::ParameterCount),
        Box::new(metrics::LargeTuple),
        Box::new(metrics::ClosureBodyLength),
        Box::new(lint::InvisibleCharacter),
        Box::new(lint::DuplicateDictionaryKey),
        Box::new(lint::AsyncWithoutAwait),
        Box::new(lint::UnneededThrows),
        Box::new(array_removal::ArrayRemoveFirstInLoop),
        Box::new(array_contains_in_loop::ArrayContainsInLoop),
        Box::new(array_copy_in_loop::ArrayCopyInLoop),
        Box::new(dictionary_default::DictionaryDefaultSubscript),
        Box::new(lint::NotificationCenterDetachment),
        Box::new(lint::DiscardedNotificationObserver),
        Box::new(event_monitor::EventMonitorTokenLeak),
        Box::new(idioms::DuplicateConditions),
        Box::new(idioms::ShorthandOptionalBinding),
        Box::new(idioms::UnavailableCondition),
        Box::new(idioms::LegacySwiftUiAspectRatio),
        Box::new(swiftui::AnyView),
        Box::new(idioms::RedundantStringEnumValue),
        Box::new(idioms::StaticOverFinalClass),
        Box::new(idioms::NoObjcMembers),
        Box::new(idioms::OrphanedDocComment),
        Box::new(unwrap::ForceUnwrapping),
        Box::new(unwrap::ImplicitlyUnwrappedOptional),
        Box::new(unwrap::UnownedVariableCapture),
        Box::new(unused::UnusedClosureParameter),
        Box::new(unused::UnusedControlFlowLabel),
        Box::new(unused::UnusedEnumerated),
        Box::new(unused::UnusedSetterValue),
        Box::new(swift_testing::TestNoGuard),
        Box::new(swift_testing::TestNoForceUnwrap),
        Box::new(swift_testing::TestNoForceTry),
        Box::new(declarations::AcronymCase),
        Box::new(declarations::RedundantInternal),
        Box::new(declarations::ModifierOrder),
        Box::new(control_flow::UseEarlyExit),
        Box::new(control_flow::RedundantBreak),
        Box::new(declarations::NoCustomOperator),
        Box::new(declarations::DelegateFirstParameter),
        Box::new(control_flow::TrailingClosure),
        Box::new(control_flow::OmitExplicitReturn),
        Box::new(bugs::HashableRequiresHash),
        Box::new(bugs::NoCountMinusOneRange),
        Box::new(bugs::RecursiveDescription),
        Box::new(bugs::IdenticalOperands),
        Box::new(numbers::NanComparison),
        Box::new(bugs::RedundantNilCoalescing),
        Box::new(bugs::IdenticalBranches),
        Box::new(bugs::EmptyCatch),
        Box::new(log_only_catch::LogOnlyCatch),
        Box::new(bugs::EmptyConditionalBody),
        Box::new(bugs::NeedlessBool),
        Box::new(bugs::UnusedOptionalBinding),
        Box::new(bugs::ControlStatementParens),
        Box::new(loops::NeverLoop),
        Box::new(loops::UnlabeledBreakInLoopSwitch),
        Box::new(loops::InfiniteLoopNoExit),
        Box::new(idiom_norms::ForWhere),
        Box::new(idiom_norms::NoFallthroughOnly),
        Box::new(idiom_norms::PreferTypeChecking),
        Box::new(idiom_norms::ToggleBool),
        Box::new(idiom_norms::SuperfluousElse),
        Box::new(idiom_norms::SingletonDeclaration),
        Box::new(idiom_norms::CollapsibleIf),
        Box::new(declarations_unused::UnneededOverride),
        Box::new(declarations_unused::UnneededSynthesizedInitializer),
        Box::new(declarations_unused::RedundantSetAccessControl),
        Box::new(declarations_unused::UnusedPrivateMember),
    ]
}

pub(crate) fn regex(pattern: &str) -> Result<Rc<Regex>, String> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static OWN: RefCell<HashMap<String, Rc<Regex>>> = RefCell::new(HashMap::new());
    }
    if let Some(found) = OWN.with_borrow(|own| own.get(pattern).cloned()) {
        return Ok(found);
    }
    let own = Rc::new(shared_regex(pattern)?);
    OWN.with_borrow_mut(|known| known.insert(pattern.to_string(), Rc::clone(&own)));
    Ok(own)
}

fn shared_regex(pattern: &str) -> Result<Regex, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static COMPILED: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let compiled = COMPILED.get_or_init(|| Mutex::new(HashMap::new()));
    let mut compiled = compiled.lock().map_err(|_| "the pattern cache is unusable".to_string())?;
    if let Some(found) = compiled.get(pattern) {
        return Ok(found.clone());
    }
    let regex = Regex::new(pattern).map_err(|error| format!("invalid pattern {pattern:?}: {error}"))?;
    compiled.insert(pattern.to_string(), regex.clone());
    Ok(regex)
}

#[expect(
    clippy::disallowed_methods,
    reason = "naming norms check the spelling of the name itself against the configured prefixes"
)]
pub(crate) fn has_word_prefix(name: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_uppercase() || c.is_ascii_digit()))
    })
}

pub(crate) fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

pub(crate) fn report_name(reporter: &mut Reporter, file: &SourceFile, decl: &Decl, message: String) {
    let token = &file.tokens[decl.name_token.unwrap_or(decl.keyword)];
    reporter.report(token.start(), token.end(), message);
}

pub(crate) fn qualified_name(file: &SourceFile, index: usize) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut current = Some(index);
    while let Some(decl) = current {
        if let Some(name) = file.decls[decl].name.as_deref() {
            parts.push(name);
        }
        current = file.decls[decl].parent;
    }
    parts.reverse();
    parts.join(".")
}

pub(crate) fn stored_members<'a>(file: &'a SourceFile, decl: &Decl) -> Vec<&'a Decl> {
    decl.children
        .iter()
        .map(|&child| &file.decls[child])
        .filter(|member| member.context == Context::TypeBody && member.is_stored_instance_property())
        .collect()
}

#[expect(clippy::disallowed_methods, reason = "`// MARK:` is the section comment Xcode defines")]
fn is_heading(file: &SourceFile, index: usize) -> bool {
    let token = &file.tokens[index];
    let text = token.text(&file.text);
    token.is_comment()
        && text.strip_prefix("//").is_some_and(|rest| {
            rest.trim_start()
                .strip_prefix("MARK")
                .is_some_and(|tail| !tail.starts_with(|next: char| next.is_alphanumeric() || next == '_'))
        })
        && file.text[file.line_start(token.start())..file.line_end(token.end())].trim() == text
}

pub(crate) fn with_empty_heading(file: &SourceFile, start: usize, end: usize, fix: Vec<Edit>) -> Vec<Edit> {
    let [removal] = &fix[..] else { return fix };
    let text = &file.text;
    let before = file.tokens.partition_point(|token| token.end() <= start);
    let Some(heading) = before.checked_sub(1).filter(|&index| is_heading(file, index)) else { return fix };
    let after = file.tokens.partition_point(|token| token.start() < end);
    let closes = match file.tokens.get(after) {
        None => true,
        Some(next) if next.text(text) == "}" => true,
        Some(_) if is_heading(file, after) => false,
        Some(_) => return fix,
    };
    let heading_start = file.line_start(file.tokens[heading].start());
    if heading_start > removal.start {
        return fix;
    }
    let (mut from, mut to) = (heading_start, removal.end);
    let blank_before = from > 0 && text[file.line_start(from - 1)..from].trim().is_empty();
    let blank_after = to < text.len() && text[to..file.line_end(to)].trim().is_empty();
    if closes && blank_before {
        from = file.line_start(from - 1);
    }
    if blank_after && (closes || blank_before) {
        to = file.line_end(to);
    }
    vec![Edit { start: from, end: to, text: String::new() }]
}

pub(crate) fn removal_of(file: &SourceFile, index: usize) -> Edit {
    let token = &file.tokens[index];
    let text = &file.text;
    let line_start = file.line_start(token.start());
    let line_end = file.line_end(token.end());
    let before = &text[line_start..token.start()];
    let after = &text[token.end()..line_end];
    if before.trim().is_empty() && after.trim().is_empty() {
        let mut end = line_end;
        let previous_blank = line_start > 0 && text[file.line_start(line_start - 1)..line_start].trim().is_empty();
        let next_blank = end < text.len() && text[end..file.line_end(end)].trim().is_empty();
        if previous_blank && next_blank {
            end = file.line_end(end);
        }
        return Edit { start: line_start, end, text: String::new() };
    }
    let trimmed = before.trim_end();
    if trimmed.is_empty() {
        let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
        return Edit { start: token.start(), end: token.end() + spaces, text: String::new() };
    }
    Edit { start: line_start + trimmed.len(), end: token.end(), text: String::new() }
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn newlyAddedDefaultOnNorms_ArePending() {
        let pending_ids = [
            "unstable-identifiable-id",
            "swiftui-conditional-modifier-extension",
            "no-userdefaults-synchronize",
            "regex-in-loop",
            "array-copy-in-loop",
            "dispatch-global-async-in-loop",
            "ephemeral-url-session",
            "calayer-shadow-without-path",
            "xcstrings-localization",
            "uttype-exported-declaration",
            "formatter-in-computed-property",
            "process-pipe-deadlock",
            "event-monitor-token-leak",
            "nonactivating-panel-hides-on-deactivate",
            "privacy-manifest-userdefaults-reason",
            "no-blocking-process-in-async",
            "empty-swiftui-localized-label",
            "empty-button-action",
        ];
        let norms = all();
        for id in pending_ids {
            let norm = norms.iter().find(|n| n.id() == id).unwrap_or_else(|| panic!("missing norm {id}"));
            assert!(norm.on_by_default(), "{id} should be on_by_default");
            assert!(norm.pending(), "{id} should be pending");
        }
    }
}
