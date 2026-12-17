pub(crate) fn is_generated(text: &str, markers: &[String]) -> bool {
    if markers.is_empty() {
        return false;
    }
    let mut header = String::new();
    let mut depth = 0;
    for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        let line = line.trim();
        if line.is_empty() && depth == 0 {
            continue;
        }
        let mut rest = line;
        loop {
            if depth == 0 {
                rest = rest.trim_start();
                if rest.starts_with("//") {
                    rest = "";
                    break;
                }
                let Some(body) = rest.strip_prefix("/*") else { break };
                rest = body;
                depth = 1;
            }
            rest = after_block_comment(rest, &mut depth);
            if rest.is_empty() {
                break;
            }
        }
        header.push_str(line[..line.len() - rest.len()].trim_end());
        header.push('\n');
        if !rest.is_empty() {
            break;
        }
    }
    let header = header.to_lowercase();
    markers.iter().any(|marker| header.contains(marker.as_str()))
}

fn after_block_comment<'a>(body: &'a str, depth: &mut usize) -> &'a str {
    let mut at = 0;
    while let Some(pair) = body.as_bytes().get(at..at + 2) {
        match pair {
            b"/*" => *depth += 1,
            b"*/" => {
                *depth -= 1;
                if *depth == 0 {
                    return &body[at + 2..];
                }
            }
            _ => {
                at += 1;
                continue;
            }
        }
        at += 2;
    }
    ""
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    fn markers(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_lowercase()).collect()
    }

    #[test]
    fn is_generated_WithoutMarkers_SaysNo() {
        assert!(!is_generated("// Generated using SwiftGen\nimport Foundation\n", &[]));
        assert!(!is_generated("// @generated\nlet a = 1\n", &[]));
    }

    #[test]
    fn is_generated_WithAConfiguredMarkerInTheHeader_SaysSo() {
        let markers = markers(&["Generated using SwiftGen", "@generated"]);

        assert!(is_generated("// swiftlint:disable all\n// Generated using SwiftGen\n\nimport Foundation\n", &markers));
        assert!(is_generated("/*\n * @generated\n */\nlet a = 1\n", &markers));
    }

    #[test]
    fn is_generated_WithABomBeforeTheHeader_FindsTheMarker() {
        assert!(is_generated("\u{feff}// Do not edit\nlet a = 1\n", &markers(&["do not edit"])));
    }

    #[test]
    fn is_generated_WithNestedBlockComments_StopsAtTheFirstCode() {
        let markers = markers(&["do not edit"]);
        assert!(is_generated("/* Header /* nested */\nDo not edit\n*/\nlet a = 1\n", &markers));
        assert!(is_generated("/* Header */ /* nested /* note */\nDo not edit */\nlet a = 1\n", &markers));
        assert!(!is_generated("/* Header /* nested */ */ let note = \"Do not edit\"\n", &markers));
    }

    #[test]
    fn is_generated_WithAMarkerAfterTheFirstCodeOrNotConfigured_SaysNo() {
        let markers = markers(&["do not edit"]);

        assert!(!is_generated("// App\nimport Testing\n\n// do not edit\nlet a = 1\n", &markers));
        assert!(!is_generated("import Foundation\n#expect(!text.contains(\"do not edit\"))\n", &markers));
        assert!(!is_generated("// Generated using SwiftGen\nimport Foundation\n", &markers));
    }
}
