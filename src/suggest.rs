pub(crate) fn nearest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (name.chars().count() / 3).max(1);
    let mut best: Option<(usize, &str)> = None;
    for candidate in candidates {
        let distance = distance(name, candidate);
        if distance <= limit && best.is_none_or(|(shortest, _)| distance < shortest) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

pub(crate) fn did_you_mean<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    nearest(name, candidates).map_or_default(|found| format!("; did you mean {found:?}?"))
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut two_before = vec![0; b.len() + 1];
    let mut before: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];
    let mut previous = None;
    for (row, left) in a.chars().enumerate() {
        current[0] = row + 1;
        for (column, &right) in b.iter().enumerate() {
            let substituted = before[column] + usize::from(left != right);
            let mut cost = substituted.min(before[column + 1] + 1).min(current[column] + 1);
            if column > 0 && previous == Some(right) && b[column - 1] == left {
                cost = cost.min(two_before[column - 1] + 1);
            }
            current[column + 1] = cost;
        }
        previous = Some(left);
        std::mem::swap(&mut two_before, &mut before);
        std::mem::swap(&mut before, &mut current);
    }
    before[b.len()]
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    const NORMS: [&str; 4] = ["function-body-length", "file-length", "no-print", "type-body-length"];

    macro_rules! nearest_names {
        ($($test:ident: $name:expr => $expected:expr,)*) => {
            $(
                #[test]
                fn $test() {
                    let name = $name;

                    assert_eq!(nearest(name, NORMS), $expected, "{name:?}");
                }
            )*
        };
    }

    nearest_names! {
        nearest_WithSwappedLetters_FindsTheNorm: "function-body-lenght" => Some("function-body-length"),
        nearest_WithAMissingLetter_FindsTheNorm: "no-prit" => Some("no-print"),
        nearest_WithAnExtraLetter_FindsTheNorm: "file-lenngth" => Some("file-length"),
        nearest_WithAnUnderscoreForAHyphen_FindsTheNorm: "no_print" => Some("no-print"),
        nearest_WithTheExactName_FindsIt: "no-print" => Some("no-print"),
        nearest_WithTwoCandidatesInReach_FindsTheCloser: "type-body-lengt" => Some("type-body-length"),
        nearest_WithANameFarFromEvery_FindsNothing: "unused-import" => None,
        nearest_WithAnEmptyName_FindsNothing: "" => None,
        nearest_WithNonAsciiLetters_FindsTheNorm: "nö-print" => Some("no-print"),
    }

    #[test]
    fn didYouMean_WithNothingNear_SaysNothing() {
        assert_eq!(did_you_mean("zzz", NORMS), "");
    }

    #[test]
    fn didYouMean_WithANearName_QuotesIt() {
        assert_eq!(did_you_mean("no-prnt", NORMS), "; did you mean \"no-print\"?");
    }
}
