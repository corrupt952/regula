use crate::project::Introduced;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ArgumentType {
    Literal(&'static str),
    Written(String),
    Constructor(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClosureArgument {
    // The first trailing closure has no written label, even if its parameter has one.
    pub(crate) label: Option<String>,
    pub(crate) ty: Option<ArgumentType>,
    pub(crate) is_closure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClosureOf {
    pub(crate) arguments: Vec<ClosureArgument>,
    pub(crate) target: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClosureEffect {
    Inline,
    Async,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClosureOwner {
    Type(String),
    Bare(Option<String>),
}

pub(crate) enum Check {
    WeakDelegate(u64, u64, u64),
    WeakDelegateAlias(u64, u64, u64),
    DelegateProtocol(u64),
    UnboundDelegateProtocol(u64, u64),
    Delegating(u64, u64, Box<[u64]>),
    BoolName(Option<u64>),
    BoolMember { callee: Option<u64>, owner_path: u64, owner_name: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Query {
    Subclassed(String),
    Global(String),
    HasMember(String, String),
    NotTestCase(String),
    WitnessesOutsideTheRun(String, String, Option<String>),
    ClosureReturnsVoid(String, ClosureOf),
    ViewBuilderClosure(String, Option<String>),
    SynchronousClosure(String, Option<String>),
    InitializerLabelled(String, String),
    HttpMember(String, String),
    SynchronousMember(String, String, Option<String>),
    ClosureParameter {
        function: String,
        owner: ClosureOwner,
        call: ClosureOf,
        effect: ClosureEffect,
    },
    Conforms(String, String),
    ConformedMember(String, String),
    WitnessesRequirement(String, String),
    WitnessesRequirementOf(String, String),
    RequiresKnown(String, String),
    ConformsOwn(String, String),
    ConformsQualified(String, String),
    DeclaresType(String),
    KnownType(String),
    ReferenceType(String),
    OneDesignatedInitializer {
        class: String,
        allow_sdk: bool,
    },
    TypeModifier(String, String),
    ValueType(String),
    Protocol(String),
    OverriddenBelow(String, String),
    DeclaresMember(&'static str),
    PlusOverloaded(Option<String>),
    ChangesThrough(Vec<String>, String),
    MainActorType(String),
    NotReturningBool(u64),
    NotIntegerConstants(Vec<u64>),
    Written(String),
    OrderedMember(String, String),
    OrderedCall(String),
    MainThreadHelper(String, String),
    CalledInTests(String),
    CalledOutsideTests(String),
    ComparesStored(String, Vec<String>, Vec<String>),
    CasesWithoutPayload(String, Vec<String>),
    StoredOfType {
        owner: String,
        member: String,
        written: Vec<String>,
        if_unknown: Option<Box<Query>>,
    },
    ReturnsType(String, Vec<String>),
    MemberNominal(String, Vec<String>, Vec<String>),
    AccessedMember(String, Vec<String>),
    MutatingStringMethod(String, String),
    ReturnNominal(String, Vec<String>),
    WithMemberTypes(std::sync::Arc<MemberTypeBatch>, Box<Query>),
    AliasMember(String, String),
    GlobalActor(String),
    KnownAttribute(String),
    MacroAddsMembers(String),
    WrapperTakesWrappedValue(String),
    ProtocolWitness(String, String),
    MacroConforms(String, String),
    ObservableType(String),
    PlainClass(String),
    ViewStateWrite(String, String, bool),
    LazyRows(String, String),
    AliasOf(String, String),
    TypeKeepsMember(String, String),
    MainActorByDefault,
    IsolationUnsettled,
    #[allow(dead_code, reason = "used by availability-aware norms to guard their findings")]
    NotDeployedFrom(Introduced),
    ToolsBefore(crate::project::Version),
    NotLocalizedPackageTarget,
    NotExecutableTarget,
    EnvironmentObjectProvided(String),
    UiTestCase(Vec<String>),
    UsesXctestOnly(Vec<u64>, Vec<u64>),
    UnresolvedAncestry(Vec<String>),
    Either(Box<Query>, Box<Query>),
    Not(Box<Query>),
}

#[derive(Debug)]
pub(crate) struct MemberTypeBatch {
    pub(super) requests: Vec<crate::sdk::MemberTypeRequest>,
    pub(super) prepared: std::sync::Mutex<std::sync::Weak<crate::sdk::Facts>>,
}

impl PartialEq for MemberTypeBatch {
    fn eq(&self, other: &Self) -> bool {
        self.requests == other.requests
    }
}

impl Eq for MemberTypeBatch {}

impl Query {
    fn collect_member_types(&self, requests: &mut Vec<crate::sdk::MemberTypeRequest>) {
        match self {
            Self::StoredOfType { owner, member, if_unknown, .. } => {
                requests.push((owner.as_str().into(), member.as_str().into()));
                if let Some(query) = if_unknown {
                    query.collect_member_types(requests);
                }
            }
            Self::Either(first, second) => {
                first.collect_member_types(requests);
                second.collect_member_types(requests);
            }
            Self::Not(inner) => inner.collect_member_types(requests),
            _ => {}
        }
    }

    pub(crate) fn batch_member_types(findings: &mut [crate::norm::Finding]) {
        let mut queries = Vec::new();
        let mut requests = Vec::new();
        for finding in findings {
            let Some(query) = &finding.unless else { continue };
            let before = requests.len();
            query.collect_member_types(&mut requests);
            if requests.len() != before {
                queries.push(&mut finding.unless);
            }
        }
        if requests.is_empty() {
            return;
        }
        // Share the norm's requests for this file before any finding is settled.
        requests.sort_unstable();
        requests.dedup();
        let batch = std::sync::Arc::new(MemberTypeBatch { requests, prepared: std::sync::Mutex::default() });
        for query in queries {
            *query = query.take().map(|inner| Self::WithMemberTypes(batch.clone(), Box::new(inner)));
        }
    }
}
