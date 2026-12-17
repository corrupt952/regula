pub(crate) const INSTRUCTIONS: &str = include_str!("agents.md");

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::INSTRUCTIONS;

    #[test]
    fn instructions_AreQuotedWholeInTheReadme() {
        let readme = include_str!("../README.md");

        assert!(readme.contains(&format!("```markdown\n{INSTRUCTIONS}```\n")), "README.md lacks src/agents.md");
    }
}
