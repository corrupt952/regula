#![expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
#![expect(clippy::disallowed_methods, reason = "tests assert on the text regula prints")]

mod support;

use support::{Project, stderr, stdout};

const MULTI_LANG_XCSTRINGS: &str = r#"{
  "sourceLanguage" : "en",
  "version" : "1.0",
  "strings" : {
    "welcome_title" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Welcome"
          }
        },
        "ja" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "ようこそ"
          }
        }
      }
    },
    "greeting_name" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Hello, %@!"
          }
        },
        "ja" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "こんにちは、%@!"
          }
        }
      }
    },
    "missing_plural_items" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld item" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld items" } }
            }
          }
        },
        "ru" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld элементов"
          }
        },
        "fr" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld éléments"
          }
        },
        "de" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld Elemente"
          }
        },
        "es" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld elementos"
          }
        },
        "pl" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld elementów"
          }
        },
        "uk" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld елементів"
          }
        },
        "ja" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld件"
          }
        },
        "zh-Hans" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld项"
          }
        },
        "ko" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld개"
          }
        }
      }
    },
    "substitution_missing_plural" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%#@items@ selected"
          },
          "substitutions" : {
            "items" : {
              "argNum" : 1,
              "formatSpecifier" : "lld",
              "variations" : {
                "plural" : {
                  "one" : { "stringUnit" : { "state" : "translated", "value" : "%arg item" } },
                  "other" : { "stringUnit" : { "state" : "translated", "value" : "%arg items" } }
                }
              }
            }
          }
        },
        "de" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld ausgewählt"
          }
        },
        "fr" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld sélectionnés"
          }
        },
        "ja" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld件を選択"
          }
        }
      }
    },
    "de_plural_en_plain" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld alerts"
          }
        },
        "de" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld Warnung" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld Warnungen" } }
            }
          }
        },
        "ja" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld件の警告"
          }
        }
      }
    },
    "non_translatable_plural" : {
      "shouldTranslate" : false,
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld debug entries"
          }
        },
        "de" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld Eintrag" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld Einträge" } }
            }
          }
        }
      }
    },
    "Step %lld" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Step %lld"
          }
        },
        "de" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Schritt %lld"
          }
        }
      }
    },
    "Column %1$lld, row %2$lld" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Column %1$lld, row %2$lld"
          }
        },
        "de" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Spalte %1$lld, Zeile %2$lld"
          }
        }
      }
    },
    "Page %lld" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Page %lld"
          }
        },
        "de" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Seite %lld"
          }
        }
      }
    },
    "pluralized_items" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld item" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld items" } }
            }
          }
        },
        "ja" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld件"
          }
        },
        "zh-Hant" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld項"
          }
        },
        "ko-KR" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%lld개"
          }
        }
      }
    },
    "substitution_items" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%#@items@ in %#@folders@"
          },
          "substitutions" : {
            "items" : {
              "argNum" : 1,
              "formatSpecifier" : "lld",
              "variations" : {
                "plural" : {
                  "one" : { "stringUnit" : { "state" : "translated", "value" : "%arg item" } },
                  "other" : { "stringUnit" : { "state" : "translated", "value" : "%arg items" } }
                }
              }
            }
          }
        }
      }
    },
    "positional_items" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%1$@ has %2$lld item" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%1$@ has %2$lld items" } }
            }
          }
        }
      }
    },
    "percent_interp" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "100%% done %lld task" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "100%% done %lld tasks" } }
            }
          }
        }
      }
    },
    "percent_plain" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "50% off"
          }
        }
      }
    },
    "specifier_count" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%d item" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%d items" } }
            }
          }
        }
      }
    },
    "badge_specifier" : {
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "%d badges"
          }
        }
      }
    }
  }
}
"#;

const SAMPLE_INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>com.example.App</string>
  <key>UTExportedTypeDeclarations</key>
  <array>
    <dict>
      <key>UTTypeIdentifier</key>
      <string>com.example.document</string>
      <key>UTTypeDescription</key>
      <string>Example Document</string>
    </dict>
    <dict>
      <key>UTTypeIdentifier</key>
      <string>com.example.archive</string>
    </dict>
  </array>
</dict>
</plist>
"#;

#[test]
fn xcstringsLocalization_MissingPluralForPluralLanguages_ReportsAndExcludesNonPluralLanguages() {
    let project = Project::temporary("xcstrings-missing-plural");
    project.write("Resources/Localizable.xcstrings", MULTI_LANG_XCSTRINGS);
    project.write(
        "Sources/App.swift",
        r#"import Foundation

func render(_ count: Int, _ name: String) -> [String] {
    [
        String(localized: "missing_plural_items", defaultValue: "\(count) items"),
        String(localized: "substitution_missing_plural", defaultValue: "\(count) selected"),
        String(localized: "de_plural_en_plain", defaultValue: "\(count) alerts"),
        String(localized: "non_translatable_plural", defaultValue: "\(count) debug entries"),
        String(localized: "badge_specifier", defaultValue: "%d badges"),
        String(localized: "Step \(count)"),
        String(localized: "Column \(count), row \(count)"),
        String(localized: "Page \(count)"),
        String(localized: "pluralized_items", defaultValue: "\(count) items"),
        String(localized: "substitution_items", defaultValue: "\(count) items in \(count) folders"),
        String(localized: "greeting_name", defaultValue: "Hello, \(name)!"),
    ]
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("missing_plural_items"), "{text}");
    assert!(text.contains("lacks `variations.plural` for: de, es, fr, pl, ru, uk."), "{text}");
    assert!(text.contains("substitution_missing_plural"), "{text}");
    assert!(text.contains("lacks `variations.plural` for: de, fr."), "{text}");
    assert!(text.contains("de_plural_en_plain"), "{text}");
    assert!(text.contains("lacks `variations.plural` for: en."), "{text}");
    assert!(text.contains("uses plural variations in another localization"), "{text}");
    assert!(!text.contains("ja") && !text.contains("zh-Hans") && !text.contains("ko"), "{text}");
    assert!(!text.contains("non_translatable_plural"), "{text}");
    assert!(!text.contains("badge_specifier"), "{text}");
    assert!(!text.contains("Step"), "{text}");
    assert!(!text.contains("Column"), "{text}");
    assert!(!text.contains("Page"), "{text}");
    assert!(!text.contains("pluralized_items"), "{text}");
    assert!(!text.contains("substitution_items"), "{text}");
    assert!(!text.contains("greeting_name"), "{text}");
    assert_eq!(text.matches("warning[xcstrings-localization]").count(), 3, "{text}");
}

#[test]
fn xcstringsLocalization_JapaneseChineseKoreanOnlyCatalog_RequiresNoPlural() {
    let project = Project::temporary("xcstrings-cjk-only");
    project.write(
        "Localizable.xcstrings",
        r#"{
  "sourceLanguage" : "ja",
  "version" : "1.0",
  "strings" : {
    "item_count" : {
      "localizations" : {
        "ja" : { "stringUnit" : { "state" : "translated", "value" : "%lld件" } },
        "zh-Hans" : { "stringUnit" : { "state" : "translated", "value" : "%lld项" } },
        "ko" : { "stringUnit" : { "state" : "translated", "value" : "%lld개" } }
      }
    }
  }
}
"#,
    );
    project.write(
        "App.swift",
        r#"import Foundation
func label(_ count: Int) -> String {
    String(localized: "item_count", defaultValue: "\(count)件")
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
}

#[test]
fn xcstringsLocalization_DefaultValueMismatch_ReportsMismatchAndAcceptsMatchingForms() {
    let project = Project::temporary("xcstrings-default-mismatch");
    project.write("Resources/Localizable.xcstrings", MULTI_LANG_XCSTRINGS);
    project.write(
        "Sources/App.swift",
        r#"import Foundation

func render(_ count: Int, _ name: String) -> [String] {
    [
        // Valid matches
        String(localized: "welcome_title", defaultValue: "Welcome"),
        String(localized: "pluralized_items", defaultValue: "\(count) items"),
        String(localized: "positional_items", defaultValue: "\(name) has \(count) items"),
        String(localized: "percent_interp", defaultValue: "100% done \(count) tasks"),
        String(localized: "percent_plain", defaultValue: "50% off"),
        String(localized: "specifier_count", defaultValue: "\(count, specifier: "%d") items"),
        // Mismatches
        String(localized: "welcome_title", defaultValue: "Welcome back"),
        Swift.String(localized: "pluralized_items", defaultValue: "\(count) widgets"),
        String.init(localized: "greeting_name", defaultValue: "Hi, \(name)!"),
    ]
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("welcome_title") && text.contains("Welcome back"), "{text}");
    assert!(text.contains("pluralized_items") && text.contains("%lld widgets"), "{text}");
    assert!(text.contains("greeting_name") && text.contains("Hi, %@!"), "{text}");
    assert!(!text.contains("positional_items"), "{text}");
    assert!(!text.contains("percent_interp"), "{text}");
    assert!(!text.contains("percent_plain"), "{text}");
    assert!(!text.contains("specifier_count"), "{text}");
    assert_eq!(text.matches("warning[xcstrings-localization]").count(), 3, "{text}");
}

#[test]
fn xcstringsLocalization_UnregisteredKeys_ReportsStaticKeysAndSkipsDynamicAndOtherTables() {
    let project = Project::temporary("xcstrings-unregistered");
    project.write("Resources/Localizable.xcstrings", MULTI_LANG_XCSTRINGS);
    project.write(
        "Resources/Settings.xcstrings",
        r#"{
  "sourceLanguage" : "en",
  "version" : "1.0",
  "strings" : {
    "settings_title" : {
      "localizations" : {
        "en" : { "stringUnit" : { "state" : "translated", "value" : "Settings" } }
      }
    }
  }
}
"#,
    );
    project.write(
        "Sources/App.swift",
        r#"import Foundation

func render(_ count: Int, _ dynamicKey: String, _ resource: LocalizedStringResource) -> [String] {
    let implicit: String = .init(localized: "unregistered_implicit")
    return [
        String(localized: "welcome_title"),
        String(localized: "unregistered_plain"),
        String(localized: "unregistered_with_dv", defaultValue: "Hello"),
        String(localized: "\(count) unregistered_interp"),
        String(localized: "\(dynamicKey)"),
        String(localized: resource),
        String(localized: "settings_title", table: "Settings"),
        String(localized: "missing_setting", table: "Settings"),
        String(localized: "unknown_table_key", table: "NoSuchTable"),
        implicit,
    ]
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("unregistered_implicit"), "{text}");
    assert!(text.contains("unregistered_plain"), "{text}");
    assert!(text.contains("unregistered_with_dv"), "{text}");
    assert!(text.contains("%lld unregistered_interp"), "{text}");
    assert!(text.contains("missing_setting"), "{text}");
    assert!(!text.contains("welcome_title"), "{text}");
    assert!(!text.contains("settings_title"), "{text}");
    assert!(!text.contains("unknown_table_key"), "{text}");
    assert!(!text.contains("dynamicKey"), "{text}");
    assert_eq!(text.matches("warning[xcstrings-localization]").count(), 5, "{text}");
}

#[test]
fn xcstringsLocalization_WithoutCatalogOrShadowedString_ProducesZeroFindings() {
    let project = Project::temporary("xcstrings-no-catalog");
    project.write(
        "Sources/App.swift",
        r#"import Foundation
func f(_ count: Int) -> String {
    String(localized: "anything", defaultValue: "\(count) items")
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));

    let shadowed = Project::temporary("xcstrings-shadowed-string");
    shadowed.write("Localizable.xcstrings", MULTI_LANG_XCSTRINGS);
    shadowed.write(
        "Sources/Shadow.swift",
        r#"struct String {
    init(localized: Swift.String) {}
}
let _ = String(localized: "not_in_catalog")
"#,
    );
    let output = shadowed.run(&["check", "--only", "xcstrings-localization"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
}

#[test]
fn xcstringsLocalization_ExplicitCatalogOption_WorksForStringAndListAcrossJobs() {
    let project = Project::temporary("xcstrings-explicit-option");
    project.write(
        "regula.toml",
        r#"[norms.xcstrings-localization]
catalog = ["Custom/One.xcstrings", "Custom/Two.xcstrings"]
"#,
    );
    project.write(
        "Custom/One.xcstrings",
        r#"{"sourceLanguage":"en","version":"1.0","strings":{"k_one":{"localizations":{"en":{"stringUnit":{"state":"translated","value":"One"}}}}}}"#,
    );
    project.write(
        "Custom/Two.xcstrings",
        r#"{"sourceLanguage":"en","version":"1.0","strings":{"k_two":{"localizations":{"en":{"stringUnit":{"state":"translated","value":"Two"}}}}}}"#,
    );
    for idx in 0..4 {
        project.write(
            &format!("Sources/File{idx}.swift"),
            "import Foundation\nlet a = String(localized: \"k_one\")\nlet b = String(localized: \"k_two\")\nlet c = String(localized: \"k_missing\")\n",
        );
    }

    let one_job = project.run(&["check", "--jobs", "1", "--only", "xcstrings-localization"]);
    let four_jobs = project.run(&["check", "--jobs", "4", "--only", "xcstrings-localization"]);

    assert_eq!(one_job.status.code(), Some(0), "{}", stderr(&one_job));
    assert_eq!(four_jobs.status.code(), Some(0), "{}", stderr(&four_jobs));
    assert_eq!(stdout(&one_job), stdout(&four_jobs));
    assert_eq!(stdout(&four_jobs).matches("k_missing").count(), 4);
}

#[test]
fn uttypeExportedDeclaration_AutoDiscoversInfoPlist_ReportsUndeclaredAndExcludesImportedAndDynamic() {
    let project = Project::temporary("uttype-basic");
    project.write("App/Info.plist", SAMPLE_INFO_PLIST);
    project.write(
        "Sources/Types.swift",
        r##"import UniformTypeIdentifiers

func types(_ dynamicId: String, _ suffix: String) -> [UTType] {
    let implicitValid: UTType = .init(exportedAs: "com.example.document")
    let implicitMissing: UTType = .init(exportedAs: "com.example.missing_implicit")
    return [
        UTType(exportedAs: "com.example.document"),
        UTType(exportedAs: "com.example.archive", conformingTo: .data),
        UTType(importedAs: "com.example.not_exported"),
        UTType(exportedAs: dynamicId),
        UTType(exportedAs: "com.example.\(suffix)"),
        UTType(exportedAs: "com.example.undeclared"),
        UniformTypeIdentifiers.UTType(exportedAs: "com.example.undeclared_qualified"),
        UTType.init(exportedAs: "com.example.undeclared_init"),
        UTType(exportedAs: #"com.example.undeclared_raw"#),
        implicitValid,
        implicitMissing,
    ]
}
"##,
    );

    let output = project.run(&["check", "--only", "uttype-exported-declaration"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("com.example.missing_implicit"), "{text}");
    assert!(text.contains("com.example.undeclared"), "{text}");
    assert!(text.contains("com.example.undeclared_qualified"), "{text}");
    assert!(text.contains("com.example.undeclared_init"), "{text}");
    assert!(text.contains("com.example.undeclared_raw"), "{text}");
    assert!(!text.contains("com.example.document"), "{text}");
    assert!(!text.contains("com.example.archive"), "{text}");
    assert!(!text.contains("com.example.not_exported"), "{text}");
    assert_eq!(text.matches("warning[uttype-exported-declaration]").count(), 5, "{text}");
}

#[test]
fn uttypeExportedDeclaration_WithLocalAndCrossFileShadowing_DoesNotReport() {
    let project = Project::temporary("uttype-shadowing");
    project.write("App/Info.plist", SAMPLE_INFO_PLIST);
    project.write(
        "Sources/Shadow.swift",
        r#"struct UTType {
    init(exportedAs: String) {}
}
"#,
    );
    project.write(
        "Sources/Use.swift",
        r#"let _ = UTType(exportedAs: "com.example.undeclared")
"#,
    );

    let output = project.run(&["check", "--only", "uttype-exported-declaration"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
}

#[test]
fn uttypeExportedDeclaration_ResolvesInfoPlistFromPbxprojAndXcconfig() {
    let pbx_project = Project::temporary("uttype-pbxproj");
    pbx_project.write(
        "MyApp.xcodeproj/project.pbxproj",
        r#"// !$*UTF8*$!
{
  archiveVersion = 1;
  objectVersion = 56;
  objects = {
    CFG1 = {
      isa = XCBuildConfiguration;
      buildSettings = {
        INFOPLIST_FILE = "Config/CustomApp.plist";
      };
      name = Release;
    };
  };
  rootObject = ROOT1;
}
"#,
    );
    pbx_project.write("Config/CustomApp.plist", SAMPLE_INFO_PLIST);
    pbx_project.write(
        "Sources/Types.swift",
        r#"import UniformTypeIdentifiers
let ok = UTType(exportedAs: "com.example.document")
let bad = UTType(exportedAs: "com.example.not_declared")
"#,
    );

    let output = pbx_project.run(&["check", "--only", "uttype-exported-declaration"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("com.example.not_declared"), "{text}");
    assert!(!text.contains("com.example.document"), "{text}");

    let xc_project = Project::temporary("uttype-xcconfig");
    xc_project.write(
        "MyApp.xcodeproj/project.pbxproj",
        r#"// !$*UTF8*$!
{
  archiveVersion = 1;
  objectVersion = 56;
  objects = {
    FILE1 = {
      isa = PBXFileReference;
      path = "Config/App.xcconfig";
      sourceTree = "<group>";
    };
    CFG1 = {
      isa = XCBuildConfiguration;
      baseConfigurationReference = FILE1;
      buildSettings = {};
      name = Release;
    };
  };
  rootObject = ROOT1;
}
"#,
    );
    xc_project.write("Config/App.xcconfig", "INFOPLIST_FILE = $(SRCROOT)/Config/FromXcconfig.plist\n");
    xc_project.write("Config/FromXcconfig.plist", SAMPLE_INFO_PLIST);
    xc_project.write(
        "Sources/Types.swift",
        r#"import UniformTypeIdentifiers
let ok = UTType(exportedAs: "com.example.archive")
let bad = UTType(exportedAs: "com.example.missing_xc")
"#,
    );

    let output = xc_project.run(&["check", "--only", "uttype-exported-declaration"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("com.example.missing_xc"), "{text}");
    assert!(!text.contains("com.example.archive"), "{text}");
}

#[test]
fn uttypeExportedDeclaration_ExplicitOptionAndMissingInfoPlistAndEmptyExportedKey() {
    let explicit = Project::temporary("uttype-explicit");
    explicit.write("regula.toml", "[norms.uttype-exported-declaration]\ninfo_plist = \"Meta/App.plist\"\n");
    explicit.write("Meta/App.plist", SAMPLE_INFO_PLIST);
    explicit.write(
        "Sources/Types.swift",
        "import UniformTypeIdentifiers\nlet a = UTType(exportedAs: \"com.example.document\")\nlet b = UTType(exportedAs: \"com.example.nope\")\n",
    );
    let output = explicit.run(&["check", "--only", "uttype-exported-declaration"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("com.example.nope"), "{}", stdout(&output));
    assert!(!stdout(&output).contains("com.example.document"), "{}", stdout(&output));

    let no_plist = Project::temporary("uttype-no-plist");
    no_plist.write(
        "Sources/Types.swift",
        "import UniformTypeIdentifiers\nlet a = UTType(exportedAs: \"com.example.anything\")\n",
    );
    let output = no_plist.run(&["check", "--only", "uttype-exported-declaration"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));

    let no_key = Project::temporary("uttype-no-exported-key");
    no_key.write(
        "Info.plist",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>com.example.App</string></dict></plist>\n",
    );
    no_key.write(
        "Sources/Types.swift",
        "import UniformTypeIdentifiers\nlet a = UTType(exportedAs: \"com.example.undeclared\")\n",
    );
    let output = no_key.run(&["check", "--only", "uttype-exported-declaration"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    assert!(stdout(&output).contains("com.example.undeclared"), "{}", stdout(&output));

    let invalid_opt = Project::temporary("uttype-invalid-option");
    invalid_opt.write("regula.toml", "[norms.uttype-exported-declaration]\ninfo_plist = 42\n");
    invalid_opt.write("A.swift", "let x = 1\n");
    let output = invalid_opt.run(&["check"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("info_plist = 42 is not supported"), "{}", stderr(&output));
}

#[test]
fn xcstringsLocalization_MemberCountAndSelfPropertyAndUnknownInterp_BehaveAccurately() {
    let project = Project::temporary("xcstrings-member-and-unknown");
    project.write(
        "Localizable.xcstrings",
        r#"{
  "sourceLanguage" : "en",
  "version" : "1.0",
  "strings" : {
    "cart_items" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld in cart" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld in cart" } }
            }
          }
        },
        "de" : { "stringUnit" : { "state" : "translated", "value" : "%lld im Warenkorb" } }
      }
    },
    "cart_items_wrong_spec" : {
      "localizations" : {
        "en" : { "stringUnit" : { "state" : "translated", "value" : "%@ in cart" } }
      }
    },
    "total_items" : {
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld total" } },
              "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld total" } }
            }
          }
        },
        "de" : { "stringUnit" : { "state" : "translated", "value" : "%lld gesamt" } }
      }
    },
    "total_items_wrong_spec" : {
      "localizations" : {
        "en" : { "stringUnit" : { "state" : "translated", "value" : "%@ total" } }
      }
    },
    "external_count_items" : {
      "localizations" : {
        "en" : {
          "stringUnit" : { "state" : "translated", "value" : "%#@count@ items" },
          "substitutions" : {
            "count" : {
              "argNum" : 1,
              "formatSpecifier" : "lld",
              "variations" : {
                "plural" : {
                  "one" : { "stringUnit" : { "state" : "translated", "value" : "%arg" } },
                  "other" : { "stringUnit" : { "state" : "translated", "value" : "%arg" } }
                }
              }
            }
          }
        },
        "de" : { "stringUnit" : { "state" : "translated", "value" : "%lld Elemente" } }
      }
    },
    "welcome_user" : {
      "localizations" : {
        "en" : { "stringUnit" : { "state" : "translated", "value" : "Welcome, %@!" } }
      }
    },
    "formatted_num" : {
      "localizations" : {
        "en" : { "stringUnit" : { "state" : "translated", "value" : "Score: %@" } }
      }
    }
  }
}
"#,
    );
    project.write(
        "Sources/Cart.swift",
        r#"import Foundation

struct Cart {
    let total: Int
    let items: [String]

    func labels(_ externalUser: ExternalUser) -> [String] {
        [
            String(localized: "cart_items", defaultValue: "\(items.count) in cart"),
            String(localized: "cart_items_wrong_spec", defaultValue: "\(items.count) in cart"),
            String(localized: "total_items", defaultValue: "\(self.total) total"),
            String(localized: "total_items_wrong_spec", defaultValue: "\(self.total) total"),
            String(localized: "external_count_items", defaultValue: "\(externalUser.badgeCount) items"),
            String(localized: "welcome_user", defaultValue: "Welcome, \(externalUser.name)!"),
            String(localized: "welcome_user", defaultValue: "Goodbye, \(externalUser.name)!"),
            String(localized: "formatted_num", defaultValue: "Score: \(total, format: .number)"),
        ]
    }
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    // cart_items and total_items match `%lld` defaultValue and report missing `variations.plural` for `de`
    assert!(text.contains("cart_items` uses plural variations") && text.contains("for: de."), "{text}");
    assert!(text.contains("total_items` uses plural variations") && text.contains("for: de."), "{text}");
    // items.count and self.total infer `%lld`, so comparing against `%@` reports defaultValue mismatches
    assert!(text.contains("cart_items_wrong_spec") && text.contains("%lld in cart"), "{text}");
    assert!(text.contains("total_items_wrong_spec") && text.contains("%lld total"), "{text}");
    // UnknownInterp skips defaultValue mismatch under substitutions while still flagging missing `de` plural
    assert!(text.contains("external_count_items") && text.contains("for: de."), "{text}");
    // "Goodbye, %…!" mismatches "Welcome, %@!", while "Welcome, \(externalUser.name)!" matches
    assert!(text.contains("welcome_user") && text.contains("Goodbye"), "{text}");
    assert!(!text.contains("formatted_num"), "{text}");
    assert_eq!(text.matches("warning[xcstrings-localization]").count(), 6, "{text}");
}

#[test]
fn uttypeExportedDeclaration_MultiPlistExplicitListAndTargetScoping_Work() {
    let list_project = Project::temporary("uttype-explicit-list");
    list_project.write(
        "regula.toml",
        "[norms.uttype-exported-declaration]\ninfo_plist = [\"App/Info.plist\", \"Ext/Info.plist\"]\n",
    );
    list_project.write("App/Info.plist", SAMPLE_INFO_PLIST);
    list_project.write(
        "Ext/Info.plist",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>UTExportedTypeDeclarations</key>
  <array><dict><key>UTTypeIdentifier</key><string>com.example.extension</string></dict></array>
</dict></plist>
"#,
    );
    list_project.write(
        "Sources/Types.swift",
        "import UniformTypeIdentifiers\nlet a = UTType(exportedAs: \"com.example.document\")\nlet b = UTType(exportedAs: \"com.example.extension\")\nlet c = UTType(exportedAs: \"com.example.neither\")\n",
    );
    let output = list_project.run(&["check", "--only", "uttype-exported-declaration"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("com.example.neither"), "{text}");
    assert!(!text.contains("com.example.document") && !text.contains("com.example.extension"), "{text}");
    assert_eq!(text.matches("warning[uttype-exported-declaration]").count(), 1, "{text}");

    // Multi-target auto-discovery: App/ files check App/Info.plist, Ext/ files check Ext/Info.plist, Shared/ checks union.
    let scoped = Project::temporary("uttype-multi-target");
    scoped.write("App/Info.plist", SAMPLE_INFO_PLIST);
    scoped.write(
        "Ext/Info.plist",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>UTExportedTypeDeclarations</key>
  <array><dict><key>UTTypeIdentifier</key><string>com.example.extension</string></dict></array>
</dict></plist>
"#,
    );
    scoped.write(
        "App/AppTypes.swift",
        "import UniformTypeIdentifiers\nlet ok = UTType(exportedAs: \"com.example.document\")\nlet wrongTarget = UTType(exportedAs: \"com.example.extension\")\n",
    );
    scoped.write(
        "Shared/SharedTypes.swift",
        "import UniformTypeIdentifiers\nlet ok1 = UTType(exportedAs: \"com.example.document\")\nlet ok2 = UTType(exportedAs: \"com.example.extension\")\n",
    );
    let output = scoped.run(&["check", "--only", "uttype-exported-declaration"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("App/AppTypes.swift") && text.contains("com.example.extension"), "{text}");
    assert!(!text.contains("Shared/SharedTypes.swift"), "{text}");
    assert_eq!(text.matches("warning[uttype-exported-declaration]").count(), 1, "{text}");
}

#[test]
fn regulaTestAndExplain_WorkForBothResourceNorms() {
    let project = Project::temporary("resource-norms-test-cmd");
    let test_out = project.run(&["test", "xcstrings-localization", "uttype-exported-declaration"]);
    assert_eq!(test_out.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&test_out), stdout(&test_out));

    let explain_xc = project.run(&["explain", "xcstrings-localization"]);
    assert_eq!(explain_xc.status.code(), Some(0), "{}", stderr(&explain_xc));
    assert!(stdout(&explain_xc).contains("catalog"), "{}", stdout(&explain_xc));

    let explain_ut = project.run(&["explain", "uttype-exported-declaration"]);
    assert_eq!(explain_ut.status.code(), Some(0), "{}", stderr(&explain_ut));
    assert!(stdout(&explain_ut).contains("info_plist"), "{}", stdout(&explain_ut));
}

#[test]
fn xcstringsLocalization_SpacedBacktickAndCommentedLabel_AreNotMissedByPrefilter() {
    let project = Project::temporary("xcstrings-prefilter-edge-cases");
    project.write("Resources/Localizable.xcstrings", MULTI_LANG_XCSTRINGS);
    project.write(
        "Sources/EdgeCases.swift",
        r#"import Foundation

func edgeCases(_ value: String) -> [String] {
    let _ = value.localizedCaseInsensitiveContains("welcome")
    return [
        String(localized : "missing_spaced"),
        String(localized
            : "missing_newline"),
        String(`localized`: "missing_backtick"),
        String(localized /* note */ : "missing_comment"),
    ]
}
"#,
    );
    project.write(
        "Sources/FalseHitsOnly.swift",
        r#"import Foundation

func search(_ items: [String], _ query: String) -> [String] {
    let localized = true
    let _ = localized ? query.localizedLowercase : query.localizedUppercase
    return items.filter { $0.localizedCaseInsensitiveContains(query) }
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("missing_spaced"), "{text}");
    assert!(text.contains("missing_newline"), "{text}");
    assert!(text.contains("missing_backtick"), "{text}");
    assert!(text.contains("missing_comment"), "{text}");
    assert!(!text.contains("FalseHitsOnly.swift"), "{text}");
    assert_eq!(text.matches("warning[xcstrings-localization]").count(), 4, "{text}");
}

#[test]
fn xcstringsLocalization_EmptyKeyLiteral_ReportsFindingIncludingWhenCatalogContainsEmptyKey() {
    let project = Project::temporary("xcstrings-empty-key");
    project.write(
        "Resources/Localizable.xcstrings",
        r#"{
  "sourceLanguage" : "en",
  "version" : "1.0",
  "strings" : {
    "welcome_title" : {
      "localizations" : {
        "en" : { "stringUnit" : { "state" : "translated", "value" : "Welcome" } }
      }
    }
  }
}
"#,
    );
    project.write(
        "Sources/EmptyKey.swift",
        r#"import Foundation

func labels(_ dynamicKey: String) -> [String] {
    [
        String(localized: ""),
        String(localized: "", defaultValue: "Fallback"),
        String(localized: "\(dynamicKey)"),
        String(localized: "welcome_title"),
    ]
}
"#,
    );

    let output = project.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("must not be empty"), "{text}");
    assert!(!text.contains("dynamicKey"), "{text}");
    assert!(!text.contains("welcome_title"), "{text}");
    assert_eq!(text.matches("warning[xcstrings-localization]").count(), 2, "{text}");

    let with_empty_entry = Project::temporary("xcstrings-empty-catalog-key");
    with_empty_entry.write(
        "Resources/Localizable.xcstrings",
        r#"{
  "sourceLanguage" : "en",
  "version" : "1.0",
  "strings" : {
    "" : {
      "localizations" : {
        "en" : { "stringUnit" : { "state" : "translated", "value" : "" } }
      }
    }
  }
}
"#,
    );
    with_empty_entry.write("Sources/EmptyKey.swift", "import Foundation\nlet label = String(localized: \"\")\n");

    let output = with_empty_entry.run(&["check", "--only", "xcstrings-localization"]);

    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("must not be empty"), "{text}");
    assert!(text.contains("Resources/Localizable.xcstrings"), "{text}");
    assert_eq!(text.matches("warning[xcstrings-localization]").count(), 1, "{text}");
}

fn privacy_manifest_plist(reasons: &[&str]) -> String {
    let items: String = reasons.iter().map(|r| format!("<string>{r}</string>")).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>NSPrivacyAccessedAPITypes</key>
  <array>
    <dict>
      <key>NSPrivacyAccessedAPIType</key>
      <string>NSPrivacyAccessedAPICategoryUserDefaults</string>
      <key>NSPrivacyAccessedAPITypeReasons</key>
      <array>{items}</array>
    </dict>
  </array>
</dict>
</plist>
"#
    )
}

#[test]
fn privacyManifestUserDefaultsReason_AppStorageWithStandardStore_ReportsOnce() {
    let project = Project::temporary("privacy-appstorage-double");
    project.write("PrivacyInfo.xcprivacy", "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n");
    project.write(
        "Sources/Settings.swift",
        r#"import Foundation
import SwiftUI

struct SettingsView {
    @AppStorage("k", store: UserDefaults.standard) var flag = false
}
"#,
    );

    let output = project.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert_eq!(text.matches("warning[privacy-manifest-userdefaults-reason]").count(), 1, "{text}");
    assert!(text.contains("NSPrivacyAccessedAPICategoryUserDefaults"), "{text}");
}

#[test]
fn privacyManifestUserDefaultsReason_C56D1_FlaggedByDefaultAndAllowedWithOption() {
    let default_proj = Project::temporary("privacy-c56d1-default");
    default_proj.write("PrivacyInfo.xcprivacy", &privacy_manifest_plist(&["C56D.1"]));
    default_proj.write("Sources/Sdk.swift", "import Foundation\nlet d = UserDefaults.standard\n");

    let output = default_proj.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert_eq!(text.matches("warning[privacy-manifest-userdefaults-reason]").count(), 1, "{text}");
    assert!(text.contains("C56D.1") && text.contains("allow_sdk_reason = true"), "{text}");

    let sdk_proj = Project::temporary("privacy-c56d1-allowed");
    sdk_proj.write("regula.toml", "[norms.privacy-manifest-userdefaults-reason]\nallow_sdk_reason = true\n");
    sdk_proj.write("PrivacyInfo.xcprivacy", &privacy_manifest_plist(&["C56D.1"]));
    sdk_proj.write("Sources/Sdk.swift", "import Foundation\nlet d = UserDefaults.standard\n");

    let sdk_output = sdk_proj.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(sdk_output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&sdk_output), stdout(&sdk_output));
    assert_eq!(
        stdout(&sdk_output).matches("warning[privacy-manifest-userdefaults-reason]").count(),
        0,
        "{}",
        stdout(&sdk_output)
    );
}

#[test]
fn privacyManifestUserDefaultsReason_SuiteNameAppGroupAndNonAppGroup_RespectsCA921() {
    let project = Project::temporary("privacy-suite-name");
    project.write("PrivacyInfo.xcprivacy", &privacy_manifest_plist(&["CA92.1"]));
    project.write(
        "Sources/Store.swift",
        r#"import Foundation

func load() {
    let _ = UserDefaults(suiteName: "group.example.app")
    let _ = UserDefaults(suiteName: "test-suite")
}
"#,
    );

    let output = project.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert_eq!(text.matches("warning[privacy-manifest-userdefaults-reason]").count(), 1, "{text}");
    assert!(text.contains("1C8F.1"), "{text}");
}

#[test]
fn privacyManifestUserDefaultsReason_UnknownReasonCode_IsReported() {
    let project = Project::temporary("privacy-unknown-reason");
    project.write("PrivacyInfo.xcprivacy", &privacy_manifest_plist(&["CA92.2"]));
    project.write("Sources/Store.swift", "import Foundation\nlet d = UserDefaults.standard\n");

    let output = project.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert_eq!(text.matches("warning[privacy-manifest-userdefaults-reason]").count(), 1, "{text}");
    assert!(text.contains("CA92.2") && text.contains("AC6B.1"), "{text}");
}

#[test]
fn privacyManifestUserDefaultsReason_RootVsWidgetScoping_IsolatesTargets() {
    let project = Project::temporary("privacy-root-widget-scope");
    project.write("PrivacyInfo.xcprivacy", &privacy_manifest_plist(&["CA92.1"]));
    project.write("Widget/PrivacyInfo.xcprivacy", &privacy_manifest_plist(&["1C8F.1"]));
    project.write(
        "Sources/App.swift",
        "import Foundation\nlet appDefaults = UserDefaults(suiteName: \"group.example.app\")\n",
    );
    project.write(
        "Widget/WidgetView.swift",
        "import Foundation\nlet widgetDefaults = UserDefaults(suiteName: \"group.example.app\")\n",
    );

    let output = project.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert_eq!(text.matches("warning[privacy-manifest-userdefaults-reason]").count(), 1, "{text}");
    assert!(text.contains("Sources/App.swift"), "{text}");
    assert!(!text.contains("Widget/WidgetView.swift"), "{text}");
    assert!(text.contains("`PrivacyInfo.xcprivacy`"), "{text}");
}

#[test]
fn privacyManifestUserDefaultsReason_CrossFileShadowing_ProducesZeroFindings() {
    let project = Project::temporary("privacy-cross-file-shadow");
    project.write("PrivacyInfo.xcprivacy", "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n");
    project.write(
        "Sources/Shadow.swift",
        r#"struct UserDefaults {
    static let standard = UserDefaults()
}
"#,
    );
    project.write("Sources/Use.swift", "let _ = UserDefaults.standard\n");

    let output = project.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    assert_eq!(
        stdout(&output).matches("warning[privacy-manifest-userdefaults-reason]").count(),
        0,
        "{}",
        stdout(&output)
    );
}

#[test]
fn privacyManifestUserDefaultsReason_TargetSubdirManifest_IgnoresSiblingPlatformTarget() {
    let project = Project::temporary("privacy-ios-mac-sibling");
    project.write("AppiOS/PrivacyInfo.xcprivacy", "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict/></plist>\n");
    project.write("AppMac/DesktopApp.swift", "import Foundation\nlet d = UserDefaults.standard\n");
    project.write("AppiOS/MobileApp.swift", "import Foundation\nlet d = UserDefaults.standard\n");

    let output = project.run(&["check", "--only", "privacy-manifest-userdefaults-reason"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}\nstdout: {}", stderr(&output), stdout(&output));
    let text = stdout(&output);
    assert_eq!(text.matches("warning[privacy-manifest-userdefaults-reason]").count(), 1, "{text}");
    assert!(text.contains("AppiOS/MobileApp.swift"), "{text}");
    assert!(!text.contains("AppMac/DesktopApp.swift"), "{text}");
}
