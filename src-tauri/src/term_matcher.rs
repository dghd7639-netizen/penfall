//! The user's custom terms, as the dictation pipeline uses them on the device.
//!
//! A recognizer spells an English name inside Chinese speech differently every time ("hermes"
//! came out as HEMAS, Himis, Hammers, HMS and more). A rule per spelling never catches up, so
//! rules that lead to a term are gathered into that term's known mishearings: those are fixed
//! here without a model. Other plausible mishearings go to polish.

use pinyin::ToPinyinMulti;

/// Most mishearings listed per term in the polish prompt.
const PROMPT_ALIASES_PER_TERM: usize = 12;
/// Shorter terms have too few sounds to compare.
const MIN_LETTERS_TO_COMPARE: usize = 4;
/// Most terms passed to a recognizer: they lengthen its prompt.
const MAX_HOTWORDS: usize = 30;
const TRAILING_PUNCTUATION: &[char] = &['。', '，', '.', ',', '!', '?', '！', '？'];

pub trait DictionaryTerm {
    fn word(&self) -> &str;
    fn pronunciation(&self) -> Option<&str> {
        None
    }
}

impl DictionaryTerm for String {
    fn word(&self) -> &str {
        self
    }
}

impl DictionaryTerm for crate::storage::DictionaryEntry {
    fn word(&self) -> &str {
        &self.word
    }
    fn pronunciation(&self) -> Option<&str> {
        self.pronunciation.as_deref()
    }
}

#[cfg(test)]
impl DictionaryTerm for &str {
    fn word(&self) -> &str {
        self
    }
}

#[cfg(test)]
impl DictionaryTerm for (&str, &str) {
    fn word(&self) -> &str {
        self.0
    }
    fn pronunciation(&self) -> Option<&str> {
        Some(self.1)
    }
}

struct Term {
    word: String,
    /// Consonant outline, for Latin terms long enough to compare.
    outline: Option<Vec<char>>,
    /// How many leading entries in `aliases` were entered by the user for this term.
    user_alias_count: usize,
    /// User-entered spellings first, then rule patterns that lead to this term (newest first).
    aliases: Vec<String>,
}

#[derive(Default)]
pub struct TermMatcher {
    terms: Vec<Term>,
    /// What [`TermMatcher::apply`] replaces, longest spelling first.
    replacements: Vec<Replacement>,
}

struct Replacement {
    /// Lowercase.
    spelling: String,
    term: String,
    /// Latin spellings match whole words only; Chinese has no word boundaries to check.
    whole_word: bool,
}

fn is_latin_text(text: &str) -> bool {
    text.is_ascii() && text.chars().any(|c| c.is_ascii_alphabetic())
}

fn is_chinese_text(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn share_pinyin(left: char, right: char) -> bool {
    left == right
        || left.to_pinyin_multi().into_iter().flatten().any(|left| {
            right
                .to_pinyin_multi()
                .into_iter()
                .flatten()
                .any(|right| left.plain() == right.plain())
        })
}

/// A word's consonants in order: what survives a recognizer guessing at the vowels. The first
/// letter stays even if it is a vowel, and doubled letters count once.
fn outline(word: &str) -> Vec<char> {
    let mut letters = word
        .chars()
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_lowercase());
    let mut result: Vec<char> = letters.next().into_iter().collect();
    for c in letters {
        if !"aeiouy".contains(c) && result.last() != Some(&c) {
            result.push(c);
        }
    }
    result
}

/// True when two outlines differ by at most one dropped, added, changed or swapped letter.
fn within_one_edit(a: &[char], b: &[char]) -> bool {
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (rest_a, rest_b) = (&a[prefix..], &b[prefix..]);
    let swapped = rest_a.len() >= 2
        && rest_b.len() >= 2
        && rest_a[0] == rest_b[1]
        && rest_a[1] == rest_b[0]
        && rest_a[2..] == rest_b[2..];
    swapped
        || rest_a.get(1..).unwrap_or(&[]) == rest_b.get(1..).unwrap_or(&[])
        || rest_a.get(1..).unwrap_or(&[]) == rest_b
        || rest_a == rest_b.get(1..).unwrap_or(&[])
}

fn sounds_alike(term_outline: &[char], word: &str) -> bool {
    let letters = word.chars().filter(char::is_ascii_alphabetic).count();
    let candidate = outline(word);
    letters >= 3
        && candidate.first() == term_outline.first()
        && within_one_edit(term_outline, &candidate)
}

fn trim_rule_punctuation(text: &str) -> &str {
    text.trim().trim_end_matches(TRAILING_PUNCTUATION).trim()
}

/// True when `candidate` is a near-miss Latin spelling of a Latin `term` (4+ letters, within
/// Damerau-Levenshtein distance 1 case-insensitively).
fn is_near_miss_of_term(term: &str, candidate: &str) -> bool {
    if !is_latin_text(term) || !is_latin_text(candidate) {
        return false;
    }
    let term_letters = term.chars().filter(char::is_ascii_alphabetic).count();
    if term_letters < MIN_LETTERS_TO_COMPARE {
        return false;
    }
    let a: Vec<char> = term.chars().map(|c| c.to_ascii_lowercase()).collect();
    let b: Vec<char> = candidate.chars().map(|c| c.to_ascii_lowercase()).collect();
    within_one_edit(&a, &b)
}

/// Splits a dictionary entry's "often recognized as" field into distinct mishearings.
pub fn parse_aliases(term: &str, pronunciation: Option<&str>) -> Vec<String> {
    let term = term.trim();
    let Some(raw) = pronunciation else {
        return Vec::new();
    };
    let mut aliases: Vec<String> = Vec::new();
    for part in raw.split([',', '，', '、', ';', '；', '\n', '\r']) {
        let spelling = part.trim();
        if spelling.chars().count() < 2
            || spelling.eq_ignore_ascii_case(term)
            || aliases.iter().any(|a| a.eq_ignore_ascii_case(spelling))
        {
            continue;
        }
        aliases.push(spelling.to_string());
    }
    aliases
}

/// The rule pattern without the sentence punctuation that auto-learning sometimes keeps
/// (`GTR。`). A single letter says nothing about a term.
fn alias_spelling(pattern: &str) -> Option<&str> {
    let spelling = trim_rule_punctuation(pattern);
    (spelling.chars().count() >= 2).then_some(spelling)
}

impl TermMatcher {
    /// `rules` are (pattern, replacement) pairs, newest first.
    pub fn new<'a, T: DictionaryTerm>(
        dictionary: &'a [T],
        rules: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        let mut terms: Vec<Term> = Vec::new();
        for entry in dictionary {
            let word = entry.word().trim();
            if word.is_empty() || terms.iter().any(|t| t.word.eq_ignore_ascii_case(word)) {
                continue;
            }
            let letters = word.chars().filter(char::is_ascii_alphabetic).count();
            let aliases = parse_aliases(word, entry.pronunciation());
            let user_alias_count = aliases.len();
            terms.push(Term {
                word: word.to_string(),
                outline: (is_latin_text(word)
                    && !word.contains(' ')
                    && letters >= MIN_LETTERS_TO_COMPARE)
                    .then(|| outline(word)),
                user_alias_count,
                aliases,
            });
        }
        for (pattern, replacement) in rules {
            let replacement = trim_rule_punctuation(replacement);
            let index = terms
                .iter()
                .position(|t| t.word.eq_ignore_ascii_case(replacement))
                .or_else(|| {
                    terms
                        .iter()
                        .position(|t| is_near_miss_of_term(&t.word, replacement))
                });
            let Some(index) = index else {
                continue;
            };
            let Some(spelling) = alias_spelling(pattern) else {
                continue;
            };
            let is_a_term = terms.iter().any(|t| t.word.eq_ignore_ascii_case(spelling));
            let known = terms[index]
                .aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(spelling));
            if !is_a_term && !known {
                terms[index].aliases.push(spelling.to_string());
            }
        }
        let mut replacements = Vec::new();
        let mut add = |term: &Term, spelling: &str, whole_word: bool| {
            let lower = spelling.to_ascii_lowercase();
            if !replacements
                .iter()
                .any(|r: &Replacement| r.spelling == lower)
            {
                replacements.push(Replacement {
                    spelling: lower,
                    term: term.word.clone(),
                    whole_word,
                });
            }
        };
        // Claim spellings across the whole dictionary before moving to the next priority.
        for term in &terms {
            // A term protects its spelling from shorter or lower priority aliases.
            add(term, &term.word, is_latin_text(&term.word));
        }
        for term in &terms {
            for alias in &term.aliases[..term.user_alias_count] {
                // User-entered aliases are trusted for this term without a sounds-alike check.
                add(term, alias, is_latin_text(alias));
            }
        }
        for term in &terms {
            if !is_latin_text(&term.word) {
                continue;
            }
            for alias in &term.aliases[term.user_alias_count..] {
                // A Chinese spelling of an English name ("黑梅斯") is a transliteration, not a
                // word that means something else, so the rule can be trusted anywhere. A Latin
                // spelling must sound like the term: a rule such as `context -> codex` is right
                // once and wrong in most other sentences.
                if is_chinese_text(alias) {
                    add(term, alias, false);
                } else if is_latin_text(alias)
                    && term
                        .outline
                        .as_ref()
                        .is_some_and(|outline| sounds_alike(outline, alias))
                {
                    add(term, alias, true);
                }
            }
        }
        replacements.sort_by_key(|r| std::cmp::Reverse(r.spelling.len()));
        Self {
            terms,
            replacements,
        }
    }

    /// Replaces known mishearings, and terms in the wrong case, with the term as written in the
    /// dictionary. Latin spellings match whole words only, so a term inside a longer word is left
    /// alone.
    pub fn apply(&self, text: &str) -> String {
        if self.replacements.is_empty() {
            return text.to_string();
        }
        let lower = text.to_ascii_lowercase();
        let bytes = text.as_bytes();
        let is_word_byte = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_alphanumeric);
        let mut result = String::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            let at_word_start = i == 0 || !is_word_byte(i - 1);
            let found = self.replacements.iter().find(|r| {
                lower[i..].starts_with(r.spelling.as_str())
                    && (!r.whole_word || (at_word_start && !is_word_byte(i + r.spelling.len())))
            });
            if let Some(replacement) = found {
                result.push_str(&replacement.term);
                i += replacement.spelling.len();
            } else if let Some(c) = text[i..].chars().next() {
                result.push(c);
                i += c.len_utf8();
            }
        }
        result
    }

    /// True when this dictation contains a plausible mishearing the model can judge in context.
    pub fn sounds_like_a_term(&self, text: &str) -> bool {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .any(|word| {
                self.terms.iter().any(|term| {
                    !term.word.eq_ignore_ascii_case(word)
                        && term
                            .outline
                            .as_ref()
                            .is_some_and(|outline| sounds_alike(outline, word))
                })
            })
            || self.has_chinese_mishearing(text)
    }

    fn has_chinese_mishearing(&self, text: &str) -> bool {
        let han_terms = self.terms.iter().filter(|term| is_chinese_text(&term.word));
        for term in han_terms {
            let term_chars: Vec<char> = term.word.chars().collect();
            for (start, _) in text.char_indices() {
                let tail = &text[start..];
                let end = tail
                    .char_indices()
                    .nth(term_chars.len())
                    .map_or(tail.len(), |(index, _)| index);
                let candidate = &tail[..end];
                if candidate == term.word
                    || !is_chinese_text(candidate)
                    || candidate.chars().count() != term_chars.len()
                {
                    continue;
                }

                // For near sounds, require an unchanged character as an anchor.
                let pairs = || candidate.chars().zip(term_chars.iter().copied());
                if pairs().all(|(left, right)| share_pinyin(left, right))
                    || (pairs().any(|(left, right)| left == right)
                        && crate::correction_learning::chinese_rule_sounds_alike(
                            candidate, &term.word,
                        ))
                {
                    return true;
                }
            }
        }
        false
    }

    pub fn is_term(&self, word: &str) -> bool {
        let word = trim_rule_punctuation(word);
        self.terms
            .iter()
            .any(|t| t.word.eq_ignore_ascii_case(word) || is_near_miss_of_term(&t.word, word))
    }

    /// Each term with its known mishearings, for the polish prompt.
    pub fn terms_with_aliases(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.terms.iter().map(|term| {
            let shown = term.aliases.len().min(PROMPT_ALIASES_PER_TERM);
            (term.word.as_str(), &term.aliases[..shown])
        })
    }
}

/// The terms to pass to a recognizer.
pub fn hotwords<T: DictionaryTerm>(dictionary: &[T]) -> Vec<String> {
    dictionary
        .iter()
        .map(|entry| entry.word().trim().replace(',', " "))
        .filter(|word| !word.is_empty())
        .take(MAX_HOTWORDS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERMES_RULES: [(&str, &str); 5] = [
        ("HEMIS", "hermes"),
        ("HMS", "hermes"),
        ("HIMARS", "hermes"),
        ("Himis", "hermes"),
        ("Hammers", "Hermes"),
    ];

    fn hermes() -> TermMatcher {
        TermMatcher::new(&["hermes".to_string()], HERMES_RULES)
    }

    #[test]
    fn known_mishearings_become_the_term_as_written() {
        let terms = hermes();
        assert_eq!(
            terms.apply("把 HEMIS 的配置发给我"),
            "把 hermes 的配置发给我"
        );
        assert_eq!(terms.apply("HIMARS里面的几个"), "hermes里面的几个");
        assert_eq!(terms.apply("上面用Hammers。"), "上面用hermes。");
        assert_eq!(terms.apply("hms"), "hermes");
        // The term in the wrong case is the term too.
        assert_eq!(terms.apply("HERMES和Hermes"), "hermes和hermes");
    }

    #[test]
    fn a_chinese_spelling_of_an_english_term_is_replaced_anywhere() {
        let terms = TermMatcher::new(
            &["hermes".to_string()],
            [("黑梅斯", "hermes"), ("梅尔斯。", "hermes")],
        );
        assert_eq!(terms.apply("黑梅斯，他很好。"), "hermes，他很好。");
        assert_eq!(terms.apply("把梅尔斯打开"), "把hermes打开");
        assert_eq!(terms.apply("用X黑梅斯配置"), "用Xhermes配置");
    }

    #[test]
    fn a_rule_between_chinese_words_stays_with_the_model() {
        // "同意" is an ordinary word as well as a mishearing of 通义.
        let terms = TermMatcher::new(&["通义".to_string()], [("同意", "通义")]);
        assert_eq!(terms.apply("我同意这个说法"), "我同意这个说法");
        let listed: Vec<_> = terms.terms_with_aliases().collect();
        assert_eq!(listed[0].1, ["同意".to_string()]);
        // Mixed Latin and Chinese patterns are too specific to one sentence to reuse.
        let mixed = TermMatcher::new(&["Cluade".to_string()], [("的 Cloud", "Cluade")]);
        assert_eq!(mixed.apply("用的 Cloud 模型"), "用的 Cloud 模型");
    }

    #[test]
    fn a_chinese_term_keeps_itself_intact_ahead_of_a_shorter_alias() {
        let terms = TermMatcher::new(&[("百度地图", "百度")], []);

        assert_eq!(terms.apply("打开百度地图"), "打开百度地图");
        assert_eq!(terms.apply("百度"), "百度地图");
    }

    #[test]
    fn user_aliases_take_priority_over_another_terms_learned_alias() {
        let dictionary = [("Hermes", ""), ("HMStudio", "HMS")];
        let terms = TermMatcher::new(&dictionary, [("HMS", "Hermes")]);

        assert_eq!(terms.apply("HMS"), "HMStudio");
    }

    #[test]
    fn only_whole_words_are_replaced() {
        let terms = hermes();
        assert_eq!(terms.apply("HMS2 and XHMS"), "HMS2 and XHMS");
        assert_eq!(terms.apply("没有英文的一句话。"), "没有英文的一句话。");
    }

    #[test]
    fn a_spelling_never_seen_is_flagged_for_the_model_not_replaced() {
        let terms = hermes();
        for word in ["HEMAS", "Himas", "HIMUS", "Himers", "Himars", "Hemis"] {
            let text = format!("用{word}发消息");
            assert!(terms.sounds_like_a_term(&text), "{word}");
        }
        assert_eq!(terms.apply("用HEMAS发消息"), "用HEMAS发消息");
    }

    #[test]
    fn unrelated_words_do_not_sound_like_the_term() {
        let terms = hermes();
        for text in [
            "继续",
            "用Python处理Excel",
            "hmm",
            "hermes",
            "Hermes的配置",
            "home",
        ] {
            assert!(!terms.sounds_like_a_term(text), "{text}");
        }
    }

    #[test]
    fn a_rule_that_does_not_sound_like_the_term_is_left_to_the_model() {
        let terms = TermMatcher::new(
            &["codex".to_string()],
            [("context", "codex"), ("colex", "codex")],
        );
        assert_eq!(terms.apply("context 和 colex"), "context 和 codex");
        let listed: Vec<_> = terms.terms_with_aliases().collect();
        assert_eq!(listed[0].1, ["context".to_string(), "colex".to_string()]);
    }

    #[test]
    fn rules_are_gathered_per_term_without_repeats_or_unusable_patterns() {
        let terms = TermMatcher::new(
            &["hermes".to_string(), "Codes".to_string()],
            [
                ("HEMIS", "hermes"),
                ("hemis", "Hermes"),
                ("A", "hermes"),
                ("赫尔墨斯", "hermes"),
                ("GTR。", "hermes"),
                ("Codes", "hermes"),
                ("Book", "Bot"),
            ],
        );
        let listed: Vec<_> = terms.terms_with_aliases().collect();
        assert_eq!(
            listed[0].1,
            [
                "HEMIS".to_string(),
                "赫尔墨斯".to_string(),
                "GTR".to_string()
            ]
        );
        assert!(terms.is_term(" HERMES "));
        assert!(!terms.is_term("Bot"));
    }

    #[test]
    fn the_prompt_list_is_capped_per_term() {
        let patterns: Vec<String> = (0..20).map(|i| format!("hermes{i}x")).collect();
        let terms = TermMatcher::new(
            &["hermes".to_string()],
            patterns.iter().map(|p| (p.as_str(), "hermes")),
        );
        assert_eq!(
            terms.terms_with_aliases().next().unwrap().1.len(),
            PROMPT_ALIASES_PER_TERM
        );
    }

    #[test]
    fn flags_plausible_chinese_mishearings_in_the_current_dictation() {
        let terms = TermMatcher::new(&["通义", "梭哈", "银行", "豆包"], []);
        for text in ["打开同意的设置。", "他说要苏哈。", "查一下银航。"] {
            assert!(terms.sounds_like_a_term(text), "{text}");
        }
        for text in ["等一下我发给你。", "打开通义和豆包。", "聊聊同，义的写法。"]
        {
            assert!(!terms.sounds_like_a_term(text), "{text}");
        }
    }

    #[test]
    fn longer_spellings_win_over_shorter_ones() {
        let terms = TermMatcher::new(
            &["Opencodex".to_string(), "codex".to_string()],
            [("Open Codex", "Opencodex"), ("Codes", "codex")],
        );
        assert_eq!(terms.apply("Open Codex and Codes"), "Opencodex and codex");
    }

    #[test]
    fn hotwords_are_trimmed_capped_and_safe_for_a_comma_list() {
        let words: Vec<String> = (0..50).map(|i| format!("term{i}")).collect();
        assert_eq!(hotwords(&words).len(), MAX_HOTWORDS);
        assert_eq!(
            hotwords(&[" a,b ".to_string(), "  ".to_string()]),
            ["a b".to_string()]
        );
    }

    #[test]
    fn parses_user_entered_aliases_across_separators_and_ignores_noise() {
        let parsed = parse_aliases(
            "Claude",
            Some(" cloud, Cloud ， 克劳德、Claud; cluade；\n a \n 克 \n CLAUDE \n X \n "),
        );
        assert_eq!(parsed, ["cloud", "克劳德", "Claud", "cluade"]);
        assert!(parse_aliases("Claude", None).is_empty());
    }

    #[test]
    fn user_entered_latin_and_chinese_aliases_are_trusted_with_trailing_punctuation() {
        let terms = TermMatcher::new(
            &[
                ("Antigravity", "那你提过我不提"),
                ("Claude", "cloud, Cloud"),
                ("Codex", "Connects"),
            ],
            [("colex", "Codex")],
        );
        assert_eq!(terms.apply("Connects."), "Codex.");
        assert_eq!(terms.apply("那你提过我不提"), "Antigravity");
        assert_eq!(
            terms.apply("用那你提过我不提写代码。"),
            "用Antigravity写代码。"
        );
        assert_eq!(terms.apply("cloud。"), "Claude。");
        assert_eq!(terms.apply("Cloud."), "Claude.");
        // User-entered aliases are listed before learned aliases.
        let listed: Vec<_> = terms.terms_with_aliases().collect();
        assert_eq!(
            listed[2],
            ("Codex", &["Connects".to_string(), "colex".to_string()][..])
        );
    }

    #[test]
    fn learned_rules_with_near_miss_term_replacements_become_term_aliases() {
        let terms = TermMatcher::new(
            &["Claude".to_string()],
            [
                ("Cloud", "Cluade"),
                ("Cloud", "Claud"),
                ("cloud。", "claude"),
            ],
        );
        assert_eq!(terms.apply("Cloud."), "Claude.");
        assert_eq!(terms.apply("cloud。"), "Claude。");
        let listed: Vec<_> = terms.terms_with_aliases().collect();
        assert_eq!(listed[0], ("Claude", &["Cloud".to_string()][..]));
        assert!(terms.is_term("Cluade"));
        assert!(terms.is_term("Claud"));
        assert!(terms.is_term("claude"));
    }
}
