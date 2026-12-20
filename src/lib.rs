#[cfg_attr(test, expect(clippy::disallowed_methods, reason = "tests read README.md for the instructions it carries"))]
pub(crate) mod agents;
pub(crate) mod cdecl;
#[expect(clippy::disallowed_methods, reason = "reads command-line options and the paths named on the command line")]
pub mod cli;
#[expect(
    clippy::disallowed_methods,
    reason = "reads regula.toml keys, path patterns and the names of Xcode project bundles"
)]
pub mod config;
#[expect(clippy::disallowed_methods, reason = "reads the directory names of fetched package checkouts")]
pub(crate) mod dependencies;
#[expect(clippy::disallowed_methods, reason = "reads the lines of unified diffs")]
pub(crate) mod diff;
pub(crate) mod docs;
#[expect(clippy::disallowed_methods, reason = "reads the paths of the walk and the caret marks of norm examples")]
pub mod engine;
#[expect(
    clippy::disallowed_methods,
    reason = "finds Swift's comment syntax and the markers the user's regula.toml names; regula names no marker of its own"
)]
pub(crate) mod generated;
#[expect(clippy::disallowed_methods, reason = "reads gitignore patterns and git configuration as git defines them")]
pub(crate) mod gitignore;
#[expect(clippy::disallowed_methods, reason = "reads glob patterns")]
pub(crate) mod glob;
#[expect(
    clippy::disallowed_methods,
    reason = "reads Objective-C headers and names them as Clang's importer does for Swift"
)]
pub(crate) mod headers;
#[expect(clippy::disallowed_methods, reason = "reads git status lines and the paths they name")]
pub(crate) mod hook;
#[expect(clippy::disallowed_methods, reason = "reads `#if` directives and the line breaks around them")]
pub(crate) mod ifconfig;
#[expect(clippy::disallowed_methods, reason = "reads the message Lua gives when it runs out of memory")]
pub(crate) mod limits;
#[expect(
    clippy::disallowed_methods,
    reason = "reads JSON-RPC protocol headers, file:// URIs, and LSP codeAction kinds"
)]
pub(crate) mod lsp;
#[expect(
    clippy::disallowed_methods,
    reason = "a quick rejection before the tokens decide, and tests read the text of Lua results"
)]
pub(crate) mod lua;
#[expect(
    clippy::disallowed_methods,
    reason = "reads Swift signatures and attributes across files, and tests read the text of the messages"
)]
pub(crate) mod module;
#[macro_use]
pub(crate) mod norm;
pub(crate) mod norms;
pub(crate) mod objc;
pub(crate) mod obsolete;
pub(crate) mod panic_probe;
#[expect(clippy::disallowed_methods, reason = "parses Apple XML and OpenStep property list syntax as Apple defines it")]
pub(crate) mod plist;
pub(crate) mod preprocess;
#[expect(
    clippy::disallowed_methods,
    reason = "reads Package.swift, the Package@swift-X.swift version manifests whose name SwiftPM itself defines, project.pbxproj, xcconfig files and paths as SwiftPM and Xcode define them"
)]
pub(crate) mod project;
#[cfg_attr(test, expect(clippy::disallowed_methods, reason = "tests read the text of the reports"))]
pub(crate) mod report;
#[expect(
    clippy::disallowed_methods,
    reason = "reads project-relative resource paths, Xcode build setting variables, and xcconfig directives as Xcode defines them"
)]
pub(crate) mod resources;
#[expect(
    clippy::disallowed_methods,
    reason = "reads SDK module files, swiftinterface declarations and the names of module bundles"
)]
pub(crate) mod sdk;
pub(crate) mod stages;
pub(crate) mod suggest;
#[expect(clippy::disallowed_methods, reason = "reads regula's own suppression comments, whose grammar regula defines")]
pub(crate) mod suppression;
pub mod swiftparse;
#[expect(
    clippy::disallowed_methods,
    reason = "reads Swift modifiers, whose detail such as `(set)` follows the keyword"
)]
pub(crate) mod syntax;
pub(crate) mod threads;
#[expect(clippy::disallowed_methods, reason = "reads and writes the text of regula.todo.toml")]
pub(crate) mod todo;
#[cfg_attr(test, expect(clippy::disallowed_methods, reason = "tests read the text of the type definitions"))]
pub(crate) mod typedefs;

pub(crate) const VERSION: &str = match option_env!("REGULA_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
