use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Fuzzy match items against a query, returning original indices sorted by descending score.
pub fn fuzzy_filter<T, F>(query: &str, items: &[T], extract: F, limit: usize) -> Vec<usize>
where
    F: Fn(&T) -> String,
{
    let q = query.trim();
    if q.is_empty() || items.is_empty() {
        return Vec::new();
    }
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(usize, u32)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let text = extract(item);
            buf.clear();
            let hay = Utf32Str::new(&text, &mut buf);
            pattern.score(hay, &mut matcher).map(|s| (idx, s))
        })
        .collect();

    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored.truncate(limit);
    scored.into_iter().map(|(idx, _)| idx).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fuzzy_filter_cjk_and_latin() {
        let items = vec!["晴天 周杰伦", "七里香 周杰伦", "Bohemian Rhapsody Queen"];
        let res = fuzzy_filter("周杰伦", &items, |s| (*s).to_owned(), 10);
        assert_eq!(res.len(), 2);
        let res2 = fuzzy_filter("bohem", &items, |s| (*s).to_owned(), 10);
        assert_eq!(res2, vec![2]);
    }
}
