use regula::config::Config;
use regula::engine;
use std::path::Path;

#[test]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
fn examples_ForEveryNorm_Hold() {
    let directory = std::env::temp_dir().join(format!("regula-norm-examples-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let toml = directory.join("regula.toml");
    std::fs::write(&toml, "").unwrap();
    let mut config = Config::load(Some(&toml), &directory).expect("the default configuration loads");
    std::fs::remove_dir_all(&directory).unwrap();
    let norms = engine::norms(&mut config).expect("the norms load");

    let failures: Vec<String> = norms
        .iter()
        .flat_map(|configured| {
            engine::test_norm(configured).into_iter().map(move |problem| format!("{}: {problem}", configured.id()))
        })
        .collect();

    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
fn examples_ForEveryLuaExample_Hold() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory = std::env::temp_dir().join(format!("regula-lua-examples-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let examples_dir = manifest.join("examples");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&examples_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "lua"))
        .collect();
    files.sort();
    let listed: Vec<String> = files.iter().map(|path| format!("{:?}", path.display().to_string())).collect();
    let toml = directory.join("regula.toml");
    std::fs::write(
        &toml,
        format!("root = {:?}\nbuiltins = false\nlua = [{}]\n", examples_dir.display().to_string(), listed.join(", ")),
    )
    .unwrap();
    let mut config = Config::load(Some(&toml), &directory).expect("the configuration loads");
    let norms = engine::norms(&mut config).expect("the norms load");
    std::fs::remove_dir_all(&directory).unwrap();
    let ids: Vec<String> = files.iter().map(|path| path.file_stem().unwrap().to_string_lossy().into_owned()).collect();
    let examples: Vec<_> = norms.iter().filter(|configured| ids.iter().any(|id| id == configured.id())).collect();

    let failures: Vec<String> = examples
        .iter()
        .flat_map(|configured| {
            engine::test_norm(configured).into_iter().map(move |problem| format!("{}: {problem}", configured.id()))
        })
        .collect();

    assert!(!ids.is_empty() && examples.len() == ids.len(), "{ids:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
