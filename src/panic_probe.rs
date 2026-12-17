#[cfg(debug_assertions)]
pub(crate) fn at(stage: &str, name: &str) {
    let Ok(spec) = std::env::var("REGULA_PANIC_AT") else { return };
    if let Some((wanted, named)) = spec.split_once(':')
        && wanted == stage
        && named == name
    {
        panic!("probe panic at {stage} for {name}");
    }
}

#[cfg(not(debug_assertions))]
#[inline(always)]
pub(crate) fn at(_stage: &str, _name: &str) {}
