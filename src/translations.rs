//! Resolve individual translated strings through the session's locale fallback list.
pub fn resolve<'a, const N: usize>(
    languages: impl Iterator<Item = &'a str>,
    catalog: &'static str,
    defaults: [&'static str; N],
) -> [&'static str; N] {
    let mut values = [None; N];
    for locale in languages {
        if matches!(locale, "en" | "C" | "POSIX") { break; }
        if let Some(fields) = catalog.lines().filter_map(|line| line.split_once('\t'))
            .find_map(|(name, fields)| (name == locale).then_some(fields))
        {
            for (value, field) in values.iter_mut().zip(fields.split('\t')) {
                if value.is_none() && !field.is_empty() { *value = Some(field); }
            }
            if values.iter().all(Option::is_some) { break; }
        }
    }
    std::array::from_fn(|i| values[i].unwrap_or(defaults[i]))
}
