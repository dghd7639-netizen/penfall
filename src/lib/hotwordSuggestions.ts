import type { CorrectionRule, DictionaryEntry } from '../stores/appStore'

export interface HotwordPromotionCandidate {
  word: string
  patterns: string[]
  count: number
}

function normalizeTerm(value: string): string {
  return value.trim().normalize('NFKC').toLocaleLowerCase()
}

/**
 * Finds frequent correction targets (at least `minRules` distinct enabled rules pointing to the
 * same replacement) that are not yet present in the user's hotword dictionary.
 */
export function findHotwordPromotionCandidates(
  correctionRules: CorrectionRule[],
  dictionary: DictionaryEntry[],
  minRules = 2,
): HotwordPromotionCandidate[] {
  const existingWords = new Set(
    dictionary.map((entry) => normalizeTerm(entry.word)).filter((value) => value.length > 0),
  )

  const groups = new Map<
    string,
    {
      word: string
      patterns: string[]
      patternKeys: Set<string>
    }
  >()

  for (const rule of correctionRules) {
    if (!rule.enabled) continue
    const replacement = rule.replacement.trim()
    const pattern = rule.pattern.trim()
    if (!replacement || !pattern) continue
    const key = normalizeTerm(replacement)
    if (!key || existingWords.has(key)) continue

    const patternKey = normalizeTerm(pattern)
    if (!patternKey || patternKey === key) continue

    let group = groups.get(key)
    if (!group) {
      group = { word: replacement, patterns: [], patternKeys: new Set() }
      groups.set(key, group)
    }
    if (!group.patternKeys.has(patternKey)) {
      group.patternKeys.add(patternKey)
      group.patterns.push(pattern)
    }
  }

  return Array.from(groups.values())
    .filter((group) => group.patterns.length >= minRules)
    .map((group) => ({
      word: group.word,
      patterns: group.patterns,
      count: group.patterns.length,
    }))
    .sort((a, b) => b.count - a.count || a.word.localeCompare(b.word))
}
