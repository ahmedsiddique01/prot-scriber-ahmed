//! Per-query typo correction: within one query's hits, a word that differs from a commoner word
//! of the same query by exactly one inserted, deleted or substituted letter is treated as a
//! misspelling of it, and rewritten to it, rather than being counted as evidence of its own.
//!
//! Scoped to ONE query's own words, the same way `Corpus` is: a word that is rare across this
//! query's hits because it is this protein's own quirk is exactly the kind of rareness the
//! scoring already has to live with, and a typo of a commoner word is one way a word ends up
//! looking rarer than it is.

use std::collections::HashMap;

/// The shortest word length this is applied to. Below it, a single edit turns one real, distinct
/// word into another -- 'atp'/'adp', 'rna'/'dna' -- so merging by edit distance alone would
/// conflate two different things rather than fix a misspelling of one of them. Six is short
/// enough to still catch a misspelled biological term ('kinase' is six letters) and long enough
/// that no three- or four-letter pair of real, distinct words this codebase's fixtures contain is
/// merged by accident.
const MIN_WORD_LENGTH_FOR_TYPO_MERGE: usize = 6;

/// Whether `a` and `b` differ by exactly one inserted, deleted or substituted character
/// (Levenshtein distance of exactly one), decided directly rather than through a general
/// edit-distance table: a substitution is same-length with exactly one differing character, and
/// an insertion or deletion is length-differs-by-one with the shorter word a subsequence of the
/// longer once at most one of the longer's characters is skipped.
fn one_edit_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len() == b.len() {
        a.iter().zip(b.iter()).filter(|(x, y)| x != y).count() == 1
    } else if a.len().abs_diff(b.len()) == 1 {
        let (short, long) = if a.len() < b.len() { (&a, &b) } else { (&b, &a) };
        let mut si = 0;
        let mut skipped_one = false;
        for &lc in long {
            if si < short.len() && short[si] == lc {
                si += 1;
            } else if !skipped_one {
                skipped_one = true;
            } else {
                return false;
            }
        }
        true
    } else {
        false
    }
}

/// Clusters a query's distinct words by `one_edit_apart` (a word can chain into a cluster through
/// a third word it is itself one edit from, even if the two ends of the chain are not one edit
/// apart from each other), and returns, for every word that is not its own cluster's canonical
/// spelling, what to rewrite it to. A word that clusters with nothing of its own is left out of
/// the map entirely, which is how a caller tells "rewrite this" from "leave this alone".
///
/// The canonical spelling of a cluster is its most frequent member (ties broken by the shorter
/// spelling, and then alphabetically), so the result does not depend on the order `counts` is
/// iterated in -- it is a `HashMap`, which seeds a different order every time.
///
/// # Arguments
///
/// * `counts` - How often each distinct word of one query's hits was seen, before any merging.
pub fn typo_corrections(counts: &HashMap<String, u64>) -> HashMap<String, String> {
    let words: Vec<&String> = {
        let mut w: Vec<&String> = counts.keys().collect();
        w.sort(); // so clustering below does not depend on the HashMap's own iteration order
        w
    };
    let n = words.len();
    let mut parent: Vec<usize> = (0..n).collect();

    fn find(parent: &mut [usize], i: usize) -> usize {
        if parent[i] != i {
            parent[i] = find(parent, parent[i]);
        }
        parent[i]
    }

    for i in 0..n {
        if words[i].chars().count() < MIN_WORD_LENGTH_FOR_TYPO_MERGE {
            continue;
        }
        for j in (i + 1)..n {
            if words[j].chars().count() < MIN_WORD_LENGTH_FOR_TYPO_MERGE {
                continue;
            }
            if one_edit_apart(words[i], words[j]) {
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                if ri != rj {
                    parent[ri] = rj;
                }
            }
        }
    }

    let mut clusters: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        clusters.entry(find(&mut parent, i)).or_default().push(i);
    }

    let mut corrections = HashMap::new();
    for members in clusters.values() {
        if members.len() < 2 {
            continue;
        }
        let mut sorted = members.clone();
        sorted.sort_by(|&a, &b| {
            counts[words[b]]
                .cmp(&counts[words[a]]) // more frequent first
                .then_with(|| words[a].chars().count().cmp(&words[b].chars().count())) // shorter first
                .then_with(|| words[a].cmp(words[b])) // then alphabetical
        });
        let canonical = words[sorted[0]];
        for &idx in &sorted[1..] {
            corrections.insert(words[idx].clone(), canonical.clone());
        }
    }
    corrections
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn words_one_edit_apart_are_recognised() {
        // Substitution:
        assert!(one_edit_apart("kinase", "kinasa"));
        // Insertion / deletion (plural):
        assert!(one_edit_apart("kinase", "kinases"));
        assert!(one_edit_apart("kinases", "kinase"));
        // Two edits apart is not one edit apart:
        assert!(!one_edit_apart("kinase", "kinesin"));
        // Same word:
        assert!(!one_edit_apart("kinase", "kinase"));
    }

    #[test]
    fn short_words_one_edit_apart_are_left_alone_by_the_length_guard() {
        // ATP and ADP are both real, distinct, three-letter words -- not a typo of one another.
        let counts = HashMap::from([("atp".to_string(), 3), ("adp".to_string(), 1)]);
        assert!(typo_corrections(&counts).is_empty());
    }

    #[test]
    fn a_rarer_misspelling_is_corrected_to_the_commoner_spelling() {
        let counts = HashMap::from([
            ("kinase".to_string(), 5),
            ("kinasa".to_string(), 1),
        ]);
        let corrections = typo_corrections(&counts);
        assert_eq!(corrections.len(), 1);
        assert_eq!(corrections.get("kinasa"), Some(&"kinase".to_string()));
        assert_eq!(corrections.get("kinase"), None);
    }

    #[test]
    fn a_word_with_nothing_to_cluster_with_is_left_out_of_the_map() {
        let counts = HashMap::from([
            ("kinase".to_string(), 5),
            ("receptor".to_string(), 3),
        ]);
        assert!(typo_corrections(&counts).is_empty());
    }

    #[test]
    fn a_chain_of_three_merges_into_one_cluster() {
        // 'bindin' -1-> 'binding' -1-> 'bindings': the two ends are two edits apart, but the
        // chain through the middle word still clusters all three.
        let counts = HashMap::from([
            ("binding".to_string(), 4),
            ("bindin".to_string(), 1),
            ("bindings".to_string(), 1),
        ]);
        let corrections = typo_corrections(&counts);
        assert_eq!(corrections.len(), 2);
        assert_eq!(corrections.get("bindin"), Some(&"binding".to_string()));
        assert_eq!(corrections.get("bindings"), Some(&"binding".to_string()));
    }

    #[test]
    fn ties_are_broken_by_shorter_then_alphabetical_so_the_result_is_deterministic() {
        let counts = HashMap::from([
            ("protein1".to_string(), 1),
            ("protein2".to_string(), 1),
        ]);
        let corrections = typo_corrections(&counts);
        // Equal counts, equal length: alphabetically first wins.
        assert_eq!(corrections.get("protein2"), Some(&"protein1".to_string()));
        assert_eq!(corrections.get("protein1"), None);
    }
}
