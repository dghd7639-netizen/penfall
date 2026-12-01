//! Learns correction rules from small edits the user makes to dictated text before sending it.

use pinyin::{ToPinyin, ToPinyinMulti};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::OnceLock;

const MAX_EDIT_CHARS: usize = 12;
/// Each edited phrase becomes its own rule; more than this in one pass reads as a rewrite.
const MAX_CORRECTIONS: usize = 8;
const MAX_DIFF_CHARS: usize = 1_000;
const TRAILING_RULE_PUNCTUATION: &[char] = &['。', '，', '.', ',', '!', '?', '！', '？'];
const CLAUSE_PUNCTUATION: &str = "，。！？；：,!?;:";

pub trait RulePair {
    fn pattern(&self) -> &str;
    fn replacement(&self) -> &str;
    fn is_enabled(&self) -> bool {
        true
    }
}

impl RulePair for crate::llm::CorrectionRule {
    fn pattern(&self) -> &str {
        &self.pattern
    }
    fn replacement(&self) -> &str {
        &self.replacement
    }
    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

impl RulePair for crate::storage::CorrectionRule {
    fn pattern(&self) -> &str {
        &self.pattern
    }
    fn replacement(&self) -> &str {
        &self.replacement
    }
    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
impl RulePair for (&str, &str) {
    fn pattern(&self) -> &str {
        self.0
    }
    fn replacement(&self) -> &str {
        self.1
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Correction {
    pattern: String,
    replacement: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LearnedCorrection {
    pub id: i64,
    pub pattern: String,
    pub replacement: String,
}

#[derive(Default)]
struct SavedCorrections {
    learned: Vec<LearnedCorrection>,
    settled: bool,
    /// A save error leaves the edit unsettled so the next pass can retry it.
    failed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    old: Range<usize>,
    new: Range<usize>,
}

/// Compares the dictated text with how it reads now. Every replaced phrase becomes its own
/// correction; rewrites, deletions and added content do not.
#[cfg(test)]
fn detect_corrections(baseline: &str, inserted: &str, edited: &str) -> Vec<Correction> {
    detect_with_region(baseline, inserted, edited).0
}

#[cfg(test)]
fn detect_with_region(
    baseline: &str,
    inserted: &str,
    edited: &str,
) -> (Vec<Correction>, Option<String>) {
    let region = dictated_region(baseline, inserted, edited);
    let corrections = region.map_or_else(Vec::new, |region| detect_region_edits(inserted, region));
    (corrections, region.map(str::to_string))
}

/// Only compare the dictated part when the surrounding text stayed untouched.
fn dictated_region<'a>(baseline: &str, inserted: &str, edited: &'a str) -> Option<&'a str> {
    let start = baseline.rfind(inserted)?;
    let (lead, tail) = (&baseline[..start], &baseline[start + inserted.len()..]);
    edited.strip_prefix(lead)?.strip_suffix(tail)
}

fn detect_region_edits(inserted: &str, region: &str) -> Vec<Correction> {
    let old: Vec<char> = inserted.chars().collect();
    let new: Vec<char> = region.chars().collect();
    if old == new || old.len() > MAX_DIFF_CHARS || new.len() > MAX_DIFF_CHARS {
        return Vec::new();
    }

    let hunks = diff_hunks(&old, &new);
    let changed: usize = hunks.iter().map(|h| h.old.len()).sum();
    // Most of the sentence replaced: a rewrite, not a set of corrections. Nothing of it left
    // at all (a short dictation) means the field was refilled, e.g. a chat box that reads as
    // its "询问 ChatGPT" placeholder once the message is sent.
    if changed >= old.len() || changed * 10 > old.len().max(4) * 7 {
        return Vec::new();
    }

    let mut hunks = merge_same_word_hunks(hunks, &old, &new);
    widen_hunks(&mut hunks, &old, &new);
    let replacements: Vec<&Hunk> = hunks
        .iter()
        .filter(|h| !h.old.is_empty() && !h.new.is_empty())
        .collect();
    if replacements.len() > MAX_CORRECTIONS {
        return Vec::new();
    }

    let mut corrections = Vec::new();
    for hunk in replacements {
        let pattern: String = old[hunk.old.clone()].iter().collect();
        let replacement: String = new[hunk.new.clone()].iter().collect();
        let (pattern, replacement) = (pattern.trim(), replacement.trim());
        if pattern.chars().count() > MAX_EDIT_CHARS || replacement.chars().count() > MAX_EDIT_CHARS
        {
            return Vec::new();
        }
        if !is_learnable_rule(pattern, replacement) {
            continue;
        }
        corrections.push(Correction {
            pattern: pattern.to_string(),
            replacement: replacement.to_string(),
        });
    }
    corrections
}

/// Character-level LCS diff, returned as the changed ranges.
fn diff_hunks(old: &[char], new: &[char]) -> Vec<Hunk> {
    let (n, m) = (old.len(), new.len());
    let mut lcs = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if old[i] == new[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }

    let mut hunks = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && old[i] == new[j] {
            if let Some((si, sj)) = open.take() {
                hunks.push(Hunk {
                    old: si..i,
                    new: sj..j,
                });
            }
            i += 1;
            j += 1;
            continue;
        }
        open.get_or_insert((i, j));
        if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            j += 1;
        } else {
            i += 1;
        }
    }
    if let Some((si, sj)) = open {
        hunks.push(Hunk {
            old: si..n,
            new: sj..m,
        });
    }
    hunks
}

/// Joins hunks inside one Latin word that the two spellings partly share ("Cloud" -> "Claude").
fn merge_same_word_hunks(hunks: Vec<Hunk>, old: &[char], new: &[char]) -> Vec<Hunk> {
    let word_at = |o: Option<&char>, n: Option<&char>| {
        o.is_some_and(|c| is_word_char(*c)) || n.is_some_and(|c| is_word_char(*c))
    };
    let mut merged: Vec<Hunk> = Vec::new();
    for hunk in hunks {
        if let Some(last) = merged.last_mut() {
            let gap = &old[last.old.end..hunk.old.start];
            let joins_word = !gap.is_empty()
                && gap.iter().all(|c| is_word_char(*c))
                && word_at(old[last.old.clone()].last(), new[last.new.clone()].last())
                && word_at(old[hunk.old.clone()].first(), new[hunk.new.clone()].first());
            if joins_word {
                last.old.end = hunk.old.end;
                last.new.end = hunk.new.end;
                continue;
            }
        }
        merged.push(hunk);
    }
    merged
}

/// Widens partial Latin words to the whole word, and a lone CJK character to
/// include a neighbour so the rule carries some context.
fn widen_hunks(hunks: &mut [Hunk], old: &[char], new: &[char]) {
    for index in 0..hunks.len() {
        let lower = if index == 0 {
            0
        } else {
            hunks[index - 1].old.end
        };
        let upper = hunks.get(index + 1).map_or(old.len(), |h| h.old.start);
        let hunk = &mut hunks[index];
        if hunk.old.is_empty() || hunk.new.is_empty() {
            continue;
        }
        widen_version_separator(hunk, old, new, lower, upper);
        let edge_is_word = |o: usize, n: usize| is_word_char(old[o]) || is_word_char(new[n]);
        if edge_is_word(hunk.old.start, hunk.new.start) {
            while hunk.old.start > lower && is_word_char(old[hunk.old.start - 1]) {
                hunk.old.start -= 1;
                hunk.new.start -= 1;
            }
        }
        if edge_is_word(hunk.old.end - 1, hunk.new.end - 1) {
            while hunk.old.end < upper && is_word_char(old[hunk.old.end]) {
                hunk.old.end += 1;
                hunk.new.end += 1;
            }
        }
        if hunk.old.len() == 1 && is_cjk(old[hunk.old.start]) {
            if hunk.old.start > lower && is_cjk(old[hunk.old.start - 1]) {
                hunk.old.start -= 1;
                hunk.new.start -= 1;
            } else if hunk.old.end < upper && is_cjk(old[hunk.old.end]) {
                hunk.old.end += 1;
                hunk.new.end += 1;
            }
        }
    }
}

/// A space or hyphen between a name and a dotted version belongs to the version phrase.
fn widen_version_separator(
    hunk: &mut Hunk,
    old: &[char],
    new: &[char],
    lower: usize,
    upper: usize,
) {
    if !matches!(
        (&old[hunk.old.clone()], &new[hunk.new.clone()]),
        ([' '], ['-']) | (['-'], [' '])
    ) || hunk.old.end == upper
        || !old[hunk.old.end].is_ascii_digit()
    {
        return;
    }
    let name_len = old[lower..hunk.old.start]
        .iter()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    if !old[hunk.old.start - name_len..hunk.old.start]
        .iter()
        .any(char::is_ascii_alphabetic)
    {
        return;
    }
    let mut end = hunk.old.end;
    let mut dotted = false;
    while end < upper {
        if old[end].is_ascii_digit() {
            end += 1;
        } else if old[end] == '.' && end + 1 < upper && old[end + 1].is_ascii_digit() {
            dotted = true;
            end += 2;
        } else {
            break;
        }
    }
    if dotted {
        hunk.new.end += end - hunk.old.end;
        hunk.old.end = end;
        hunk.old.start -= name_len;
        hunk.new.start -= name_len;
    }
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

fn trim_rule_side(text: &str) -> &str {
    text.trim()
        .trim_end_matches(TRAILING_RULE_PUNCTUATION)
        .trim()
}

fn rule_key(text: &str) -> String {
    trim_rule_side(text).to_ascii_lowercase()
}

fn is_only_cjk(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_cjk)
}

fn is_learnable_rule(pattern: &str, replacement: &str) -> bool {
    let (pattern, replacement) = (trim_rule_side(pattern), trim_rule_side(replacement));
    let valid_side = |text: &str| {
        text.chars().count() >= 2
            && text.chars().any(char::is_alphanumeric)
            && !text.contains('\n')
            && !has_clause_punctuation(text)
    };
    let ascii_len = |text: &str| {
        text.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b' ')
            .then(|| text.bytes().filter(u8::is_ascii_alphanumeric).count())
    };
    valid_side(pattern)
        && valid_side(replacement)
        && rule_key(pattern) != rule_key(replacement)
        && !matches!(ascii_len(pattern), Some(0..=2))
        && !matches!(ascii_len(replacement), Some(0..=2))
        && !looks_like_ime_composition(pattern, replacement)
        && chinese_rule_sounds_alike(pattern, replacement)
}

fn has_clause_punctuation(text: &str) -> bool {
    if text.starts_with(|c: char| {
        c.is_ascii_punctuation()
            || "、〈〉《》「」『』【】〔〕〖〗（）［］｛｝“”‘’—–…·＂＇／＼－．".contains(c)
    }) {
        return true;
    }
    let bytes = text.as_bytes();
    text.char_indices().any(|(i, c)| {
        CLAUSE_PUNCTUATION.contains(c)
            || (c == '.'
                && !(i > 0
                    && bytes[i - 1].is_ascii_digit()
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)))
    })
}

fn normalize_pinyin_syllable(syllable: &str) -> String {
    let mut s = if let Some(rest) = syllable.strip_prefix("zh") {
        format!("z{rest}")
    } else if let Some(rest) = syllable.strip_prefix("ch") {
        format!("c{rest}")
    } else if let Some(rest) = syllable.strip_prefix("sh") {
        format!("s{rest}")
    } else if let Some(rest) = syllable.strip_prefix('l') {
        format!("n{rest}")
    } else {
        syllable.to_string()
    };
    if s.ends_with("ing") || s.ends_with("eng") || s.ends_with("ang") {
        s.pop();
    }
    s
}

fn pinyin_initial_and_final(syllable: &str) -> (&str, Cow<'_, str>) {
    // Pinyin writes vowel-only syllables with y/w and abbreviates some finals after consonants.
    if let Some(vowels) = syllable.strip_prefix('y') {
        let final_ = if vowels.starts_with('i') {
            Cow::Borrowed(vowels)
        } else if let Some(rest) = vowels.strip_prefix('u') {
            Cow::Owned(format!("ü{rest}"))
        } else {
            Cow::Owned(format!("i{vowels}"))
        };
        return ("", final_);
    }
    if let Some(vowels) = syllable.strip_prefix('w') {
        let final_ = if vowels.starts_with('u') {
            Cow::Borrowed(vowels)
        } else {
            Cow::Owned(format!("u{vowels}"))
        };
        return ("", final_);
    }
    let first_vowel = syllable
        .find(['a', 'e', 'i', 'o', 'u', 'ü', 'ê'])
        .unwrap_or(0);
    let (initial, vowels) = syllable.split_at(first_vowel);
    let final_ = match (initial, vowels) {
        ("j" | "q" | "x", vowels) if vowels.starts_with('u') => {
            Cow::Owned(format!("ü{}", &vowels[1..]))
        }
        (_, "iu") => Cow::Borrowed("iou"),
        (_, "ui") => Cow::Borrowed("uei"),
        (_, "un") => Cow::Borrowed("uen"),
        _ => Cow::Borrowed(vowels),
    };
    (initial, final_)
}

/// ASR can swap a single character for another with a close sound. The default readings
/// may be close; other readings must match exactly, because the default reading of a
/// polyphone (行 xíng) may not be the spoken one (háng) while rare readings add noise.
fn single_chars_sound_alike(left: char, right: char) -> bool {
    let readings = |c: char| -> Vec<String> {
        c.to_pinyin_multi()
            .into_iter()
            .flatten()
            .map(|p| normalize_pinyin_syllable(p.plain()))
            .collect()
    };
    let (left, right) = (readings(left), readings(right));
    match (left.first(), right.first()) {
        (Some(l), Some(r)) if single_syllables_sound_alike(l, r) => true,
        _ => left.iter().any(|l| right.contains(l)),
    }
}

fn single_syllables_sound_alike(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    let (left_initial, left_final) = pinyin_initial_and_final(left);
    let (right_initial, right_final) = pinyin_initial_and_final(right);
    (!left_initial.is_empty() && left_initial == right_initial) || left_final == right_final
}

/// A Chinese-to-Chinese rule is only a real misrecognition when the two sides sound alike;
/// anything else is the user rewriting their wording. Rules with Latin text are not filtered.
pub fn chinese_rule_sounds_alike(pattern: &str, replacement: &str) -> bool {
    let mut pattern = trim_rule_side(pattern);
    let mut replacement = trim_rule_side(replacement);
    if !is_only_cjk(pattern) || !is_only_cjk(replacement) {
        return true;
    }
    // The unchanged characters can provide context in a stored rule. Compare only the edit.
    while let Some(c) = pattern
        .chars()
        .next()
        .filter(|c| replacement.starts_with(*c))
    {
        pattern = &pattern[c.len_utf8()..];
        replacement = &replacement[c.len_utf8()..];
    }
    while let Some(c) = pattern
        .chars()
        .next_back()
        .filter(|c| replacement.ends_with(*c))
    {
        pattern = &pattern[..pattern.len() - c.len_utf8()];
        replacement = &replacement[..replacement.len() - c.len_utf8()];
    }
    if pattern.is_empty() || replacement.is_empty() {
        return false;
    }
    let (mut left_chars, mut right_chars) = (pattern.chars(), replacement.chars());
    if let (Some(left), None, Some(right), None) = (
        left_chars.next(),
        left_chars.next(),
        right_chars.next(),
        right_chars.next(),
    ) {
        return single_chars_sound_alike(left, right);
    }
    let left: Vec<String> = pattern
        .to_pinyin()
        .flatten()
        .map(|p| normalize_pinyin_syllable(p.plain()))
        .collect();
    let right: Vec<String> = replacement
        .to_pinyin()
        .flatten()
        .map(|p| normalize_pinyin_syllable(p.plain()))
        .collect();
    let longer = left.len().max(right.len());
    if longer == 0 || left.len().abs_diff(right.len()) > 1 {
        return false;
    }
    let matches = left.iter().zip(&right).filter(|(a, b)| a == b).count();
    matches * 2 >= longer
}

struct DictionaryRuleFilter {
    terms: HashSet<String>,
    aliases: HashSet<String>,
}

impl DictionaryRuleFilter {
    fn new(entries: &[crate::storage::DictionaryEntry]) -> Self {
        let terms = entries.iter().map(|entry| rule_key(&entry.word)).collect();
        let aliases = entries
            .iter()
            .flat_map(|entry| {
                crate::term_matcher::parse_aliases(&entry.word, entry.pronunciation.as_deref())
            })
            .map(|alias| rule_key(&alias))
            .collect();
        Self { terms, aliases }
    }

    fn conflicts(&self, pattern_key: &str, replacement_key: &str) -> bool {
        (pattern_key != replacement_key && self.terms.contains(pattern_key))
            || self.aliases.contains(replacement_key)
    }
}

/// Filters enabled rules (newest first) before local matching and polishing. Dictionary
/// terms and their aliases take precedence, including over conflicts already saved in the DB.
pub fn effective_rules<R: RulePair>(
    rules: impl IntoIterator<Item = R>,
    entries: &[crate::storage::DictionaryEntry],
) -> Vec<R> {
    let dictionary = DictionaryRuleFilter::new(entries);
    let mut seen_patterns = HashSet::new();
    let mut seen_pairs = HashSet::new();
    let mut kept = Vec::new();
    let mut skipped_same_pattern = 0usize;
    let mut skipped_cycles = 0usize;
    let mut skipped_rewrites = 0usize;
    let mut skipped_dictionary_conflicts = 0usize;

    for rule in rules {
        if !rule.is_enabled() {
            continue;
        }
        let pat_key = rule_key(rule.pattern());
        let rep_key = rule_key(rule.replacement());
        if pat_key.is_empty() || rep_key.is_empty() {
            continue;
        }
        if dictionary.conflicts(&pat_key, &rep_key) {
            skipped_dictionary_conflicts += 1;
            continue;
        }
        if !chinese_rule_sounds_alike(rule.pattern(), rule.replacement()) {
            skipped_rewrites += 1;
            continue;
        }
        if seen_patterns.contains(&pat_key) {
            skipped_same_pattern += 1;
            continue;
        }
        if pat_key != rep_key && seen_pairs.contains(&(rep_key.clone(), pat_key.clone())) {
            skipped_cycles += 1;
            continue;
        }
        seen_patterns.insert(pat_key.clone());
        seen_pairs.insert((pat_key, rep_key));
        kept.push(rule);
    }

    if skipped_same_pattern > 0 || skipped_cycles > 0 || skipped_rewrites > 0 {
        tracing::info!(
            "Filtered correction rules: {} active, skipped {} duplicate pattern(s), {} cycle(s), {} rewrite(s)",
            kept.len(),
            skipped_same_pattern,
            skipped_cycles,
            skipped_rewrites
        );
    }
    if skipped_dictionary_conflicts > 0 {
        tracing::info!(
            "Skipped {skipped_dictionary_conflicts} dictionary-conflicting correction rule(s)"
        );
    }
    kept
}

/// Preserves dictionary spellings and disables any older rule that reverses a saved correction.
async fn record_learned_corrections(
    store: &crate::storage::DictionaryStore,
    corrections: Vec<Correction>,
) -> SavedCorrections {
    let dictionary = DictionaryRuleFilter::new(&store.entries().await);
    let mut saved = SavedCorrections::default();
    for correction in corrections {
        let pat_key = rule_key(&correction.pattern);
        let rep_key = rule_key(&correction.replacement);
        if dictionary.conflicts(&pat_key, &rep_key)
            || !chinese_rule_sounds_alike(&correction.pattern, &correction.replacement)
        {
            continue;
        }
        match store
            .add_correction(&correction.pattern, &correction.replacement)
            .await
        {
            Ok(id) => {
                if pat_key != rep_key {
                    for existing in store.enabled_correction_rules().await {
                        if existing.id != id
                            && rule_key(&existing.pattern) == rep_key
                            && rule_key(&existing.replacement) == pat_key
                        {
                            let _ = store.set_correction_enabled(existing.id, false).await;
                        }
                    }
                }
                saved.settled = true;
                saved.learned.push(LearnedCorrection {
                    id,
                    pattern: correction.pattern,
                    replacement: correction.replacement,
                });
            }
            Err(error) if error.to_string() == "correction_duplicate" => saved.settled = true,
            Err(_) => {
                saved.failed = true;
                tracing::warn!("Failed to save learned correction");
            }
        }
    }
    saved
}

fn looks_like_ime_composition(pattern: &str, replacement: &str) -> bool {
    let mixed_composition = !pattern.bytes().any(|b| b.is_ascii_alphabetic())
        && replacement.chars().any(is_cjk)
        && replacement.bytes().any(|b| b.is_ascii_lowercase());
    mixed_composition
        || (pattern.chars().any(is_cjk) && looks_like_pinyin(replacement))
        || (pattern.bytes().all(|b| b.is_ascii_lowercase())
            && is_only_cjk(replacement)
            && looks_like_pinyin(pattern))
}

/// Every piece must be complete except for the syllable the user is currently typing.
fn looks_like_pinyin(text: &str) -> bool {
    static SYLLABLES: OnceLock<(HashSet<&'static str>, usize)> = OnceLock::new();
    if !text
        .bytes()
        .all(|b| b.is_ascii_lowercase() || matches!(b, b'\'' | b' '))
    {
        return false;
    }
    let mut pieces = text.split(['\'', ' ']).filter(|s| !s.is_empty()).peekable();
    if pieces.peek().is_none() {
        return false;
    }
    let (syllables, max_len) = SYLLABLES.get_or_init(|| {
        let syllables: HashSet<_> = ('\u{4e00}'..='\u{9fff}')
            .filter_map(|c| c.to_pinyin_multi())
            .flatten()
            .map(|p| p.plain())
            .collect();
        let max_len = syllables.iter().map(|s| s.len()).max().unwrap_or_default();
        (syllables, max_len)
    });
    while let Some(piece) = pieces.next() {
        let is_last_piece = pieces.peek().is_none();
        let mut reachable = vec![false; piece.len() + 1];
        reachable[0] = true;
        for start in 0..piece.len() {
            if !reachable[start] {
                continue;
            }
            let tail = &piece[start..];
            // A lone initial needs a boundary: otherwise "bug" would split into "bu" + "g".
            if is_last_piece
                && tail.len() <= *max_len
                && (start == 0 || tail.len() >= 2)
                && syllables.iter().any(|s| s.starts_with(tail))
            {
                reachable[piece.len()] = true;
                break;
            }
            for end in start + 1..=(start + max_len).min(piece.len()) {
                if syllables.contains(&piece[start..end]) {
                    reachable[end] = true;
                }
            }
        }
        if !reachable[piece.len()] {
            return false;
        }
    }
    true
}

/// Only new pinyin runs directly next to Han characters can defer a learning pass.
fn has_composition_run(inserted: &str, current_region: &str) -> bool {
    let mut start = 0;
    let mut touches_cjk_on_left = false;
    for (end, c) in current_region
        .char_indices()
        .chain(std::iter::once((current_region.len(), '\0')))
    {
        if c.is_ascii_lowercase() || c == '\'' {
            continue;
        }
        let run = &current_region[start..end];
        if !run.is_empty()
            && (touches_cjk_on_left || is_cjk(c))
            && !inserted.contains(run)
            && looks_like_pinyin(run)
        {
            return true;
        }
        start = end + c.len_utf8();
        touches_cjk_on_left = is_cjk(c);
    }
    false
}

/// A deferred pass keeps the last learned text so the completed edit is compared to it.
fn learn_from_edits(
    baseline: &mut String,
    inserted: &mut String,
    current: &str,
    save: impl FnOnce(Vec<Correction>) -> SavedCorrections,
) -> Option<usize> {
    let Some(region) = dictated_region(baseline, inserted, current) else {
        return Some(0);
    };
    if has_composition_run(inserted, region) {
        tracing::info!("Correction pass deferred: input method still composing");
        return None;
    }
    let corrections = detect_region_edits(inserted, region);
    if corrections.is_empty() {
        return Some(0);
    }
    let saved = save(corrections);
    if saved.settled && !saved.failed {
        *baseline = current.to_string();
        *inserted = region.to_string();
    }
    Some(saved.learned.len())
}

/// Normalize browser text serialization without merging words or collapsing paragraphs.
fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{00a0}', " ")
        .trim_end_matches('\n')
        .to_string()
}

pub use platform::{keyboard_focus_pid, prepare_frontmost_app, stop_watching, watch_after_insert};

#[cfg(target_os = "macos")]
mod platform {
    use super::{
        learn_from_edits, normalize_text, record_learned_corrections, Correction, SavedCorrections,
    };
    use crate::storage::DictionaryStore;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use tauri::{Emitter, Manager};

    const SETTLE_AFTER_INSERT: Duration = Duration::from_millis(400);
    const POLL_INTERVAL: Duration = Duration::from_millis(100);
    /// How long the text must stay unchanged before it counts as a finished edit.
    const EDIT_SETTLE: Duration = Duration::from_secs(3);
    /// Stops following a field that nobody has touched for this long.
    const WATCH_IDLE_LIMIT: Duration = Duration::from_secs(300);
    const MAX_FIELD_CHARS: usize = 20_000;
    const FOCUS_ATTEMPTS: usize = 8;
    const FOCUS_RETRY_INTERVAL: Duration = Duration::from_millis(250);

    static WATCH_GENERATION: AtomicU64 = AtomicU64::new(0);

    pub fn stop_watching() {
        WATCH_GENERATION.fetch_add(1, Ordering::SeqCst);
    }

    /// Chromium browsers and Electron apps only build their accessibility tree once an
    /// assistive client asks for it, so the focused text field is invisible until then.
    /// Asking as recording starts gives the tree time to appear before the text lands.
    pub fn prepare_frontmost_app() {
        std::thread::spawn(ax::enable_frontmost_app_accessibility);
    }

    /// The process whose element holds keyboard focus, which is where typed
    /// keystrokes go. `None` when the system cannot say.
    pub fn keyboard_focus_pid() -> Option<i32> {
        ax::keyboard_focus_pid()
    }

    /// Follows the focused text field after dictated text lands in it, and learns
    /// from the user's edits once the field is sent (cleared) or closed.
    pub fn watch_after_insert(app: tauri::AppHandle, inserted: String) {
        let generation = WATCH_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        std::thread::spawn(move || {
            let active = || WATCH_GENERATION.load(Ordering::SeqCst) == generation;
            std::thread::sleep(SETTLE_AFTER_INSERT);
            if !active() {
                return;
            }
            let inserted = normalize_text(&inserted);
            if inserted.trim().is_empty() {
                return;
            }
            // Resolve the app independently of AX: Chromium may not have an AX tree yet.
            let Some(target) = ax::FrontmostApp::get() else {
                tracing::info!("Correction watch skipped: no frontmost app (bundle unknown)");
                return;
            };
            target.enable_accessibility();
            let mut matched = None;
            for attempt in 0..FOCUS_ATTEMPTS {
                if attempt > 0 {
                    std::thread::sleep(FOCUS_RETRY_INTERVAL);
                }
                if !active() {
                    return;
                }
                // Retry text readiness too, not just the existence of a focus object.
                match target.focused_field(&inserted) {
                    Ok(found) => {
                        matched = Some(found);
                        break;
                    }
                    Err(reason) if attempt + 1 == FOCUS_ATTEMPTS => {
                        tracing::info!(
                            "Correction watch skipped: {reason} (pid {}, bundle {})",
                            target.pid,
                            target.bundle_id
                        );
                    }
                    Err(_) => {}
                }
            }
            let Some((field, baseline)) = matched else {
                return;
            };
            let role = field.string_attribute("AXRole").unwrap_or_default();
            tracing::info!(
                "Correction watch started on {role} (pid {}, bundle {})",
                target.pid,
                target.bundle_id
            );

            // Learn as the user edits: once the field has stayed unchanged for a while, compare
            // it with the last learned state, then carry on until it is sent or closed.
            let mut baseline = baseline;
            let mut inserted = inserted;
            let mut last_text = baseline.clone();
            let mut evaluated_text = baseline.clone();
            let mut last_pass_deferred = false;
            let mut last_change = Instant::now();
            let mut learned_total = 0usize;
            let save = |corrections| save_and_announce(&app, corrections);
            let outcome = loop {
                std::thread::sleep(POLL_INTERVAL);
                if !active() {
                    // A new dictation started: settle what has been edited so far.
                    break "superseded";
                }
                if last_change.elapsed() >= WATCH_IDLE_LIMIT {
                    break "timed out";
                }
                match field.text().map(|value| normalize_text(&value)) {
                    Some(value) if value.trim().is_empty() => break "sent",
                    Some(value) if value.chars().count() > MAX_FIELD_CHARS => {
                        break "field too large"
                    }
                    Some(value) => {
                        if value != last_text {
                            last_text = value;
                            last_change = Instant::now();
                        } else if last_change.elapsed() >= EDIT_SETTLE
                            && last_text != evaluated_text
                        {
                            evaluated_text = last_text.clone();
                            let count =
                                learn_from_edits(&mut baseline, &mut inserted, &last_text, save);
                            last_pass_deferred = count.is_none();
                            learned_total += count.unwrap_or_default();
                        }
                    }
                    None => break "closed",
                }
            };

            if last_text != evaluated_text || last_pass_deferred {
                learned_total += learn_from_edits(&mut baseline, &mut inserted, &last_text, save)
                    .unwrap_or_default();
            }
            tracing::info!(
                "Correction watch ended ({outcome}); {learned_total} correction(s) found"
            );
        });
    }

    fn save_and_announce(app: &tauri::AppHandle, corrections: Vec<Correction>) -> SavedCorrections {
        let store = app.state::<DictionaryStore>();
        let saved = tauri::async_runtime::block_on(record_learned_corrections(&store, corrections));
        let count = saved.learned.len();
        if count > 0 {
            tracing::info!("Learned {count} correction rule(s) from user edits");
            let _ = app.emit("dictionary:learned", &saved.learned);
        }
        saved
    }

    mod ax {
        use super::{normalize_text, MAX_FIELD_CHARS};
        #[cfg(test)]
        use crate::macos_ax::kCFBooleanTrue;
        pub(super) use crate::macos_ax::Element;
        use crate::macos_ax::{
            cf_string, copy_attribute, frontmost_application, read_cf_string,
            AXUIElementCopyParameterizedAttributeValue, AXUIElementSetAttributeValue,
            AXValueCreate, CFGetTypeID, CFNumberGetTypeID, CFNumberGetValue, CFRange, CFRelease,
            CFTypeRef, K_AX_ERROR_SUCCESS,
        };
        use std::collections::VecDeque;
        #[cfg(test)]
        use std::ffi::c_void;

        const K_AX_VALUE_CF_RANGE_TYPE: u32 = 4;
        const K_CF_NUMBER_SINT64_TYPE: isize = 4;

        pub struct FrontmostApp {
            element: Element,
            pub pid: i32,
            pub bundle_id: String,
        }

        impl FrontmostApp {
            pub fn get() -> Option<Self> {
                let (pid, bundle_id) = frontmost_application()?;
                Some(Self {
                    element: Element::application(pid)?,
                    pid,
                    bundle_id: bundle_id.unwrap_or_else(|| "unknown".to_string()),
                })
            }

            /// Asks the app to build its accessibility tree. `AXManualAccessibility` (Electron,
            /// Chromium) has no side effects; `AXEnhancedUserInterface` also works in older
            /// Chromium builds but slows window animations and window managers, so it is only
            /// used when the app does not support the first one.
            pub fn enable_accessibility(&self) {
                const K_AX_ERROR_ATTRIBUTE_UNSUPPORTED: i32 = -25205;
                unsafe {
                    for name in ["AXManualAccessibility", "AXEnhancedUserInterface"] {
                        let attribute = cf_string(name);
                        if attribute.is_null() {
                            continue;
                        }
                        let code = AXUIElementSetAttributeValue(
                            self.element.0,
                            attribute,
                            crate::macos_ax::kCFBooleanTrue,
                        );
                        CFRelease(attribute);
                        tracing::debug!(
                            "Correction AX enable {name}: AX error {code} (pid {}, bundle {})",
                            self.pid,
                            self.bundle_id
                        );
                        if code != K_AX_ERROR_ATTRIBUTE_UNSUPPORTED {
                            break;
                        }
                    }
                }
            }

            pub fn focused_field(&self, inserted: &str) -> Result<(Element, String), String> {
                let focused = self
                    .element
                    .element_attribute("AXFocusedUIElement")
                    .map_err(|code| format!("no focused element (AX error {code})"))?;
                let role = focused.string_attribute("AXRole").unwrap_or_default();
                let mut reason = format!("focused {role} exposes no matching text");
                let mut queue = VecDeque::from([(focused, 0)]);
                let mut visited = 0;
                // ponytail: bounded focused-subtree search; add targeted traversal if real
                // editors exceed 128 nodes / 8 levels. Never search unrelated windows.
                while let Some((element, depth)) = queue.pop_front() {
                    visited += 1;
                    let role = element.string_attribute("AXRole").unwrap_or_default();
                    let subrole = element.string_attribute("AXSubrole").unwrap_or_default();
                    if role == "AXSecureTextField" || subrole == "AXSecureTextField" {
                        continue;
                    }
                    if matches!(role.as_str(), "AXTextArea" | "AXTextField" | "AXWebArea") {
                        if let Some(text) = element.text() {
                            let count = text.chars().count();
                            let text = normalize_text(&text);
                            if count <= MAX_FIELD_CHARS && text.contains(inserted) {
                                return Ok((element, text));
                            }
                            reason = format!(
                                "{role} text ({count} chars) exceeds limit or does not contain dictated text ({} chars)",
                                inserted.chars().count()
                            );
                        }
                    }
                    if visited >= 128 {
                        break;
                    }
                    if depth < 8 {
                        for child in element.children(128 - visited - queue.len()) {
                            queue.push_back((child, depth + 1));
                        }
                    }
                }
                Err(reason)
            }
        }

        pub fn enable_frontmost_app_accessibility() {
            if let Some(app) = FrontmostApp::get() {
                app.enable_accessibility();
            }
        }

        /// Unlike an app's own focused element, which it keeps while in the
        /// background, the system-wide focused element moves only once the app
        /// really has keyboard focus.
        pub fn keyboard_focus_pid() -> Option<i32> {
            crate::macos_ax::keyboard_focus()?.pid()
        }

        impl Element {
            pub fn string_attribute(&self, name: &str) -> Option<String> {
                unsafe {
                    let value = copy_attribute(self.0, name).ok()?;
                    let text = read_string(value);
                    CFRelease(value);
                    text
                }
            }

            pub fn text(&self) -> Option<String> {
                let value = self.string_attribute("AXValue");
                if value.as_ref().is_some_and(|text| !text.is_empty()) {
                    return value;
                }
                // A selection is only a fragment (often a zero-length caret). Read the
                // entire UTF-16 range so moving the caret cannot look like a text edit.
                self.range_text().or(value)
            }

            fn range_text(&self) -> Option<String> {
                unsafe {
                    let number = copy_attribute(self.0, "AXNumberOfCharacters").ok()?;
                    let mut length = 0i64;
                    let valid = CFGetTypeID(number) == CFNumberGetTypeID()
                        && CFNumberGetValue(
                            number,
                            K_CF_NUMBER_SINT64_TYPE,
                            (&mut length as *mut i64).cast(),
                        ) != 0;
                    CFRelease(number);
                    // AX ranges use UTF-16 code units, including surrogate pairs.
                    if !valid || !(0..=(MAX_FIELD_CHARS * 2) as i64).contains(&length) {
                        return None;
                    }
                    let range = CFRange {
                        location: 0,
                        length: length as isize,
                    };
                    let parameter =
                        AXValueCreate(K_AX_VALUE_CF_RANGE_TYPE, (&range as *const CFRange).cast());
                    if parameter.is_null() {
                        return None;
                    }
                    let attribute = cf_string("AXStringForRange");
                    if attribute.is_null() {
                        CFRelease(parameter);
                        return None;
                    }
                    let mut value = std::ptr::null();
                    let status = AXUIElementCopyParameterizedAttributeValue(
                        self.0, attribute, parameter, &mut value,
                    );
                    CFRelease(attribute);
                    CFRelease(parameter);
                    let text = if status == K_AX_ERROR_SUCCESS && !value.is_null() {
                        read_string(value)
                    } else {
                        None
                    };
                    if !value.is_null() {
                        CFRelease(value);
                    }
                    text
                }
            }
        }

        unsafe fn read_string(value: CFTypeRef) -> Option<String> {
            read_cf_string(value, (MAX_FIELD_CHARS * 2) as isize)
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[link(name = "CoreFoundation", kind = "framework")]
            extern "C" {
                fn CFAttributedStringCreate(
                    allocator: *const c_void,
                    text: CFTypeRef,
                    attributes: CFTypeRef,
                ) -> CFTypeRef;
            }

            #[test]
            fn reads_plain_and_attributed_utf16_text_and_rejects_non_text() {
                unsafe {
                    let text = "中文🙂\nAsk Cloud";
                    let plain = cf_string(text);
                    assert!(!plain.is_null());
                    let attributed =
                        CFAttributedStringCreate(std::ptr::null(), plain, std::ptr::null());
                    assert!(!attributed.is_null());
                    assert_eq!(read_string(plain).as_deref(), Some(text));
                    assert_eq!(read_string(attributed).as_deref(), Some(text));
                    assert_eq!(read_string(kCFBooleanTrue), None);
                    CFRelease(attributed);
                    CFRelease(plain);
                    let oversized = cf_string(&"x".repeat(MAX_FIELD_CHARS * 2 + 1));
                    assert_eq!(read_string(oversized), None);
                    CFRelease(oversized);
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn stop_watching() {}

    pub fn watch_after_insert(_app: tauri::AppHandle, _inserted: String) {}

    pub fn prepare_frontmost_app() {}

    pub fn keyboard_focus_pid() -> Option<i32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn learn(baseline: &str, inserted: &str, edited: &str) -> Vec<(String, String)> {
        detect_corrections(baseline, inserted, edited)
            .into_iter()
            .map(|c| (c.pattern, c.replacement))
            .collect()
    }

    fn pair(pattern: &str, replacement: &str) -> (String, String) {
        (pattern.to_string(), replacement.to_string())
    }

    #[test]
    fn normalizes_browser_serialization_without_collapsing_content() {
        assert_eq!(normalize_text("A\u{a0}B\r\nC\rD\n\n"), "A B\nC\nD");
        assert_eq!(normalize_text("  A  B\tC\n\nD "), "  A  B\tC\n\nD ");
        assert_eq!(normalize_text("中文🙂 e\u{301}"), "中文🙂 e\u{301}");
        assert_eq!(normalize_text("\r\n"), "");
    }

    #[test]
    fn learns_with_normalized_baseline_insert_and_poll_text() {
        let inserted = "Ask Cloud\r\nto review it\n";
        let baseline = "前缀：Ask\u{a0}Cloud\nto review it\n\n";
        let edited = "前缀：Ask Claude\r\nto review it\n";
        assert!(!baseline.contains(inserted)); // The old watch rejected this field.
        assert_eq!(
            learn(
                &normalize_text(baseline),
                &normalize_text(inserted),
                &normalize_text(edited)
            ),
            vec![pair("Cloud", "Claude")]
        );
        assert!(learn(
            &normalize_text(baseline),
            &normalize_text(inserted),
            &normalize_text("前缀：Ask Cloud\r\nto review it\n")
        )
        .is_empty());
    }

    #[test]
    fn normalized_region_still_rejects_edits_outside_dictation() {
        let baseline = normalize_text("Hello Tom. Ask\u{a0}Cloud to review it\n");
        let inserted = normalize_text("Ask Cloud to review it\r\n");
        let edited = normalize_text("Hello Tim. Ask Claude to review it\n");
        assert!(learn(&baseline, &inserted, &edited).is_empty());
        assert!(!normalize_text("some other field").contains(&inserted));
    }

    #[test]
    fn learns_a_replaced_chinese_word() {
        let text = "我们用同意千问来做识别";
        assert_eq!(
            learn(text, text, "我们用通义千问来做识别"),
            vec![pair("同意", "通义")]
        );
    }

    #[test]
    fn learns_two_separate_replacements() {
        let text = "我们用同意千问和拓肯来做识别";
        assert_eq!(
            learn(text, text, "我们用通义千问和Token来做识别"),
            vec![pair("同意", "通义"), pair("拓肯", "Token")]
        );
    }

    #[test]
    fn learns_each_of_three_replacements_as_its_own_phrase() {
        let text = "请把同意、拓肯和克劳德这几个词都记下来";
        assert_eq!(
            learn(text, text, "请把通义、Token和Claude这几个词都记下来"),
            vec![
                pair("同意", "通义"),
                pair("拓肯", "Token"),
                pair("克劳德", "Claude")
            ]
        );
    }

    #[test]
    fn tracks_the_edited_region_so_later_passes_only_see_new_edits() {
        let text = "我们用同意千问和拓肯来做识别";
        let (first, region) = detect_with_region(text, text, "我们用通义千问和拓肯来做识别");
        assert_eq!(first.len(), 1);
        let region = region.unwrap();
        let (second, _) = detect_with_region(
            "我们用通义千问和拓肯来做识别",
            &region,
            "我们用通义千问和Token来做识别",
        );
        assert_eq!(second.len(), 1);
        assert_eq!(
            (second[0].pattern.as_str(), second[0].replacement.as_str()),
            ("拓肯", "Token")
        );
    }

    #[test]
    fn widens_a_single_changed_cjk_character_to_include_a_neighbour() {
        let text = "我们用通一千问来做识别";
        assert_eq!(
            learn(text, text, "我们用通义千问来做识别"),
            vec![pair("通一", "通义")]
        );
    }

    #[test]
    fn widens_partial_latin_edits_to_the_whole_word() {
        let text = "Ask Cloud to review it";
        assert_eq!(
            learn(text, text, "Ask Claude to review it"),
            vec![pair("Cloud", "Claude")]
        );
    }

    #[test]
    fn does_not_pull_adjacent_latin_letters_into_a_cjk_edit() {
        let text = "用ABC同意千问";
        assert_eq!(
            learn(text, text, "用ABC通义千问"),
            vec![pair("同意", "通义")]
        );
    }

    #[test]
    fn only_counts_edits_inside_the_dictated_text() {
        let baseline = "Hello Tom. 我们用同意千问";
        let inserted = "我们用同意千问";
        assert!(learn(baseline, inserted, "Hello Tim. 我们用同意千问").is_empty());
        assert_eq!(
            learn(baseline, inserted, "Hello Tom. 我们用通义千问"),
            vec![pair("同意", "通义")]
        );
    }

    #[test]
    fn keeps_a_fix_when_new_content_is_also_added() {
        let text = "我们用同意千问来做识别";
        assert_eq!(
            learn(text, text, "我们用通义千问来做识别，明天再测一下"),
            vec![pair("同意", "通义")]
        );
    }

    #[test]
    fn ignores_rewrites_deletions_and_additions() {
        let text = "今天下午三点开会讨论一下项目进度";
        assert!(learn(text, text, "明天上午十点再约时间聊聊").is_empty());
        assert!(learn(text, text, "今天下午三点开会").is_empty());
        assert!(learn(text, text, "今天下午三点开会讨论一下项目进度，记得带电脑").is_empty());
    }

    #[test]
    fn ignores_a_short_dictation_replaced_as_a_whole() {
        assert!(learn("继续", "继续", "询问 ChatGPT").is_empty());
        assert!(learn("可以", "可以", "询问 ChatGPT").is_empty());
        assert!(learn("询问 ChatGPT", "询问 ChatGPT", "继续").is_empty());
        // A fix that keeps part of a short dictation is still learned.
        assert_eq!(
            learn("同意千问", "同意千问", "通义千问"),
            vec![pair("同意", "通义")]
        );
    }

    #[test]
    fn ignores_pinyin_still_being_composed() {
        let text = "我们用同意千问来做识别";
        assert!(learn(text, text, "我们用tong'yi千问来做识别").is_empty());
    }

    #[test]
    fn recognizes_pinyin_with_only_one_unfinished_syllable() {
        for text in [
            "ji", "jie", "zhi", "ke", "yao", "xu", "tongyi", "tong'yi", "tong yi", "zh", "tongzh",
            "tong'zh",
        ] {
            assert!(looks_like_pinyin(text), "{text}");
        }
        for text in [
            "hermes",
            "codex",
            "claude",
            "grok",
            "singbox",
            "deepseek",
            "token",
            "tg",
            "bug",
            "zh'yi",
            "zh yi",
            "tong'zh'yi",
        ] {
            assert!(!looks_like_pinyin(text), "{text}");
        }
    }

    #[test]
    fn composition_runs_must_be_new_and_touch_cjk_in_the_dictated_region() {
        for (inserted, current) in [
            ("我们用同意千问", "我们用tong'yi千问"),
            ("结牙", "结jie牙"),
            ("韩旭", "韩xu"),
        ] {
            assert!(has_composition_run(inserted, current), "{current}");
        }
        for (inserted, current) in [
            ("用赫尔墨斯写", "用hermes写"),
            ("我用代码写", "我用 codex 写"),
            ("我用同意写", "我用 tong'yi 写"),
            ("我用tong'yi千问", "我们用tong'yi千问"),
        ] {
            assert!(!has_composition_run(inserted, current), "{current}");
        }
    }

    #[test]
    fn composing_defers_the_whole_pass_until_the_edit_is_finished() {
        let original_region = "结牙和绘画模块";
        let original_field = "请检查结牙和绘画模块";
        let mut baseline = original_field.to_string();
        let mut inserted = original_region.to_string();
        let save = |corrections: Vec<Correction>| {
            assert_eq!(
                corrections
                    .iter()
                    .map(|correction| (correction.pattern.clone(), correction.replacement.clone()))
                    .collect::<Vec<_>>(),
                [pair("结牙", "洁牙"), pair("绘画", "会话")]
            );
            SavedCorrections {
                settled: true,
                failed: false,
                learned: corrections
                    .into_iter()
                    .map(|correction| LearnedCorrection {
                        id: 0,
                        pattern: correction.pattern,
                        replacement: correction.replacement,
                    })
                    .collect(),
            }
        };
        assert_eq!(
            learn_from_edits(&mut baseline, &mut inserted, "请检查jie牙和会话模块", save),
            None
        );
        assert_eq!(baseline, original_field);
        assert_eq!(inserted, original_region);
        let committed = "请检查洁牙和会话模块";
        assert_eq!(
            learn_from_edits(&mut baseline, &mut inserted, committed, save),
            Some(2)
        );
        assert_eq!(baseline, committed);
        assert_eq!(inserted, "洁牙和会话模块");
    }

    #[test]
    fn a_failed_save_keeps_the_baseline_for_a_retry() {
        let original = "请检查结牙和绘画模块";
        let mut baseline = original.to_string();
        let mut inserted = "结牙和绘画模块".to_string();
        // One correction was already known, the other hit a database error.
        let save = |_: Vec<Correction>| SavedCorrections {
            settled: true,
            failed: true,
            learned: Vec::new(),
        };
        assert_eq!(
            learn_from_edits(&mut baseline, &mut inserted, "请检查洁牙和会话模块", save),
            Some(0)
        );
        assert_eq!(baseline, original);
        assert_eq!(inserted, "结牙和绘画模块");
    }

    #[test]
    fn a_known_correction_advances_the_baseline_before_the_next_edit() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = crate::storage::DictionaryStore::new(":memory:".into()).unwrap();
        runtime
            .block_on(store.add_correction("同意", "通义"))
            .unwrap();
        let original = "同意千问";
        let mut baseline = original.to_string();
        let mut inserted = original.to_string();
        let save = |corrections| runtime.block_on(record_learned_corrections(&store, corrections));

        assert_eq!(
            learn_from_edits(&mut baseline, &mut inserted, "通义千问", save),
            Some(0)
        );
        assert_eq!(baseline, "通义千问");
        assert_eq!(inserted, "通义千问");

        assert_eq!(
            learn_from_edits(&mut baseline, &mut inserted, "统一千问", save),
            Some(1)
        );
        assert_eq!(baseline, "统一千问");
        let rules = runtime.block_on(store.correction_rules()).unwrap();
        let pairs = rules
            .into_iter()
            .map(|rule| (rule.pattern, rule.replacement))
            .collect::<Vec<_>>();
        assert_eq!(pairs, [pair("同意", "通义"), pair("通义", "统一")]);
    }

    #[test]
    fn ignores_junk_edits_inside_dictation() {
        assert!(!is_learnable_rule("EC", "中文"));
        for (pattern, replacement) in [
            ("结牙", "jie牙"),
            ("jie", "洁"),
            ("tongyi", "通义"),
            ("制齿", "zhi齿"),
            ("zhi", "智"),
            ("按科", "..."),
            ("按科", "按ke"),
            ("ke", "颗"),
            ("中药的", "公yao"),
            ("韩旭", "韩xu"),
            ("能够偷看", "token状态"),
            ("忧心惕悸", "优先tg"),
            ("X", "x"),
            ("A", "b"),
            ("EC", "1C"),
            ("2B.", "2a"),
            ("不，", "5"),
            ("fi。", "三"),
            ("尖赘", "尖"),
            ("Dghd7639", "dghd7639"),
            ("LCHNG17661", "lchng17661"),
            ("并或", "并这个bug，我"),
            ("呢，键盘", "的gemini"),
            ("关环境。", "官网，这是口误"),
            ("石油，typeless", "使用"),
            ("。这些 L T P C", "还有deepseek"),
            ("A.P.F.", "api吗"),
        ] {
            assert!(
                !is_learnable_rule(pattern, replacement),
                "{pattern} -> {replacement}"
            );
            let baseline = format!("请把「{pattern}」记下来");
            let edited = format!("请把「{replacement}」记下来");
            assert_eq!(
                learn(&baseline, &baseline, &edited),
                [],
                "{pattern} -> {replacement}"
            );
        }
    }

    #[test]
    fn learns_word_and_version_corrections_inside_dictation() {
        for (pattern, replacement) in [
            ("绘画", "会话"),
            ("起重", "启动"),
            ("真留", "蒸馏"),
            ("苍炎", "沧元"),
            ("黑梅斯", "hermes"),
            ("Connects", "codex"),
            ("Hammers", "Hermes"),
            ("Open CV DX", "Opencodex"),
            ("OpenConnect", "Opencodex"),
            ("Germany 3", "Gemini3"),
            ("Mica", "Mac"),
            ("Terror", "Terra"),
            ("斗宝", "豆包"),
            ("那你提过我不提", "Antigravity"),
            ("千问3ASR", "Qwen3ASR"),
            ("GPT 3.1", "GPT-3.1"),
            ("GPT 12.10.2", "GPT-12.10.2"),
        ] {
            let baseline = format!("请把「{pattern}」记下来");
            let edited = format!("请把「{replacement}」记下来");
            assert_eq!(
                learn(&baseline, &baseline, &edited),
                [pair(pattern, replacement)],
                "{pattern} -> {replacement}"
            );
        }
    }

    #[tokio::test]
    async fn learning_respects_dictionary_terms_and_user_aliases() {
        let store = crate::storage::DictionaryStore::new(":memory:".into()).unwrap();
        store.add("Claude", None).await.unwrap();
        store.add("GitHub", Some("你好。")).await.unwrap();
        let mut corrections = Vec::new();
        for (pattern, replacement) in [
            ("Claude", "command"),
            ("github", "你好"),
            ("hello", "你好"),
            ("Cloud", "Claude"),
            ("你好", "GitHub"),
        ] {
            corrections.push(Correction {
                pattern: pattern.into(),
                replacement: replacement.into(),
            });
        }
        let saved = record_learned_corrections(&store, corrections)
            .await
            .learned;
        assert_eq!(saved.len(), 2);
        assert_eq!(
            store
                .correction_rules()
                .await
                .unwrap()
                .into_iter()
                .map(|rule| (rule.pattern, rule.replacement))
                .collect::<Vec<_>>(),
            [pair("Cloud", "Claude"), pair("你好", "GitHub")]
        );
    }

    #[tokio::test]
    async fn effective_rules_filter_dictionary_conflicts_without_learning_checks() {
        let store = crate::storage::DictionaryStore::new(":memory:".into()).unwrap();
        store.add("Claude", None).await.unwrap();
        store.add("GitHub", Some("你好。")).await.unwrap();
        let kept = [
            ("Cloud", "Claude"),
            ("你好", "GitHub"),
            ("Claude。", "claude"),
            ("X", "x"),
            ("结牙", "jie"),
            ("A.P.F.", "api吗"),
        ];
        for (pattern, replacement) in
            kept.into_iter()
                .chain([("Claude", "command"), ("github", "你好"), ("hello", "你好")])
        {
            store.add_correction(pattern, replacement).await.unwrap();
        }
        let filtered: Vec<_> = effective_rules(
            store.enabled_correction_rules().await,
            &store.entries().await,
        )
        .into_iter()
        .map(|rule| (rule.pattern, rule.replacement))
        .collect();
        assert_eq!(
            filtered,
            kept.into_iter()
                .rev()
                .map(|(p, r)| pair(p, r))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn ignores_punctuation_only_changes() {
        let text = "好的，明天见";
        assert!(learn(text, text, "好的。明天见").is_empty());
    }

    #[test]
    fn chinese_rules_count_only_when_they_sound_alike() {
        for (pattern, replacement) in [
            // 行 is read xíng by default; the spoken reading here is háng.
            ("银航", "银行"),
            ("苏哈", "梭哈"),
            ("再发", "待发"),
            ("近警", "近简"),
            ("听哪", "填哪"),
            ("法超", "把超"),
            ("部读", "部补"),
            ("想一", "想几"),
            ("娃娃", "娃花"),
            ("绘画", "会话"),
            ("起重", "启动"),
            ("真留", "蒸馏"),
            ("苍炎", "沧元"),
            ("斗宝", "豆包"),
            ("跟肩", "根尖"),
            ("雅水", "牙髓"),
            ("黑梅斯", "hermes"),
            ("Connects", "codex"),
        ] {
            assert!(
                chinese_rule_sounds_alike(pattern, replacement),
                "{pattern} -> {replacement} should count"
            );
        }
        for (pattern, replacement) in [
            ("论时", "论后"),
            ("花蓄", "花接"),
            ("候活", "候额"),
            ("尖赘", "尖"),
            ("有五", "有四"),
            // Sharing an initial at each position is not enough for a multi-character edit.
            ("苏听", "梭填"),
            ("调高", "调低"),
            ("大家", "他"),
            ("一个", "上"),
            ("所有", "推送推文"),
            ("其实", "偶尔"),
            ("需求", "问题"),
            ("检查", "测试"),
            ("下载", "最新"),
            ("国外", "世界顶尖"),
        ] {
            assert!(
                !chinese_rule_sounds_alike(pattern, replacement),
                "{pattern} -> {replacement} should not count"
            );
        }
    }

    #[test]
    fn a_shared_neighbour_does_not_make_an_opposite_rewrite_a_homophone() {
        let baseline = "请把调高记下来";
        let edited = "请把调低记下来";
        assert!(!chinese_rule_sounds_alike("调高", "调低"));
        assert!(learn(baseline, baseline, edited).is_empty());

        let rules = [("调高", "调低")];
        assert!(effective_rules(rules, &[]).is_empty());
    }

    #[test]
    fn effective_rules_keeps_newest_and_drops_cycles_and_rewrites() {
        let rules = [
            // Same pattern with several replacements (including trailing punctuation & case):
            // only newest counts.
            ("Cloud", "Cluade"),
            ("Cloud", "Claud"),
            ("Cloud", "Claude"),
            ("cloud。", "claude"),
            // Cycles keep only the newest valid rule. Changed parts without a similar sound drop.
            ("Codex", "Codes"),
            ("Codes", "Codex"),
            ("有四", "有五"),
            ("有五", "有四"),
            ("下载", "最新"),
            ("调高", "调低"),
            ("最新", "下载"),
            ("国外", "世界顶尖"),
            ("世界顶尖", "国外"),
            // Rewrites dropped.
            ("大家", "他"),
            ("一个", "上"),
            ("所有", "推送推文"),
            ("其实", "偶尔"),
            ("需求", "问题"),
            ("检查", "测试"),
            // Valid homophones and transliterations kept.
            ("绘画", "会话"),
            ("起重", "启动"),
            ("真留", "蒸馏"),
            ("苍炎", "沧元"),
            ("斗宝", "豆包"),
            ("跟肩", "根尖"),
            ("雅水", "牙髓"),
            ("黑梅斯", "hermes"),
        ];
        assert_eq!(
            effective_rules(rules, &[]),
            vec![
                ("Cloud", "Cluade"),
                ("Codex", "Codes"),
                ("绘画", "会话"),
                ("起重", "启动"),
                ("真留", "蒸馏"),
                ("苍炎", "沧元"),
                ("斗宝", "豆包"),
                ("跟肩", "根尖"),
                ("雅水", "牙髓"),
                ("黑梅斯", "hermes"),
            ]
        );
    }

    #[tokio::test]
    async fn learning_skips_rewrites_and_disables_the_reversed_rule() {
        // Non-homophone Chinese rewrites inside an otherwise unchanged sentence are not learned.
        let original = "大家今天先看一下这个需求然后我们再检查绘画模块";
        let edited = "他今天先看一下这个问题然后我们再检查会话模块";
        assert_eq!(
            learn(original, original, edited),
            vec![pair("绘画", "会话")]
        );

        let dir = std::env::temp_dir().join(format!(
            "penfall-correction-learning-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = crate::storage::DictionaryStore::new(dir.join("dict.db")).unwrap();

        let first_id = store.add_correction("Codex", "Codes").await.unwrap();
        let saved = record_learned_corrections(
            &store,
            vec![
                Correction {
                    pattern: "需求".into(),
                    replacement: "问题".into(),
                },
                Correction {
                    pattern: "codes。".into(),
                    replacement: "codex".into(),
                },
            ],
        )
        .await
        .learned;

        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].pattern, "codes。");
        assert_eq!(saved[0].replacement, "codex");

        let all_rules = store.correction_rules().await.unwrap();
        assert_eq!(all_rules.len(), 2);
        assert_eq!(all_rules[0].id, first_id);
        assert!(!all_rules[0].enabled);
        assert_eq!(all_rules[1].id, saved[0].id);
        assert!(all_rules[1].enabled);

        // Per-rule undo removes the newly learned rule by id.
        store.remove_correction(saved[0].id).await.unwrap();
        assert_eq!(store.correction_rules().await.unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
