//! The attribution's invariants, checked on random words and speaker turns (proptest): whatever
//! Whisper and the diarizer return, no word is lost, every word has a known speaker, the
//! utterances hold the words in order, the speakers are numbered in the order they first speak.
//!
//! A failing case is shrunk to a minimal one and its seed saved next to this file
//! (`attribution_properties.proptest-regressions`, committed): it is replayed first on every run.
//! `PROPTEST_CASES=5000 cargo test -p greffier-core --test attribution_properties` explores more.

use greffier_core::attribution::{attribute, without_noises};
use greffier_core::{SpeakerTurn, Word};
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;

/// What Whisper returns: words, punctuation stuck to a word or alone, quotes, bracketed noises
/// (closed or not), empty words.
const TOKENS: &[&str] = &[
    "Bonjour", "à", "tous.", "Salut", "Alexandre.", "d'accord", "oui?", "non!", "élan", "42", "…", ".", ",", "«", "»", "merci.»", "[Musique]", "(rires)", "(bruit", "de", "fond)", "", " ",
];

/// Words one after the other, separated by pauses of 0 to 3 s, lasting 0 to 2.5 s (beyond 2 s, a
/// word stretched over a silence), noises removed as the pipeline does before attributing.
fn words() -> impl Strategy<Value = Vec<Word>> {
    prop::collection::vec((0.0f64..3.0, 0.0f64..2.5, prop::sample::select(TOKENS)), 0..40).prop_map(|drawn| {
        let mut t = 0.0;
        let words = drawn
            .into_iter()
            .map(|(pause, duration, text)| {
                t += pause;
                let w = Word { start: t, end: t + duration, text: text.to_string(), confidence: 1.0, speaker: None };
                t += duration;
                w
            })
            .collect();
        without_noises(words)
    })
}

/// Up to 12 turns of 4 speakers, in any order, overlapping or not. The starts fall on half seconds,
/// so that turns often start together.
fn turns() -> impl Strategy<Value = Vec<SpeakerTurn>> {
    prop::collection::vec((0u32..120, 0.1f64..10.0, 0usize..4), 0..12).prop_map(|drawn| {
        drawn.into_iter().map(|(half_seconds, duration, k)| {
            let start = half_seconds as f64 / 2.0;
            SpeakerTurn { start, end: start + duration, speaker: format!("SPEAKER_{k:02}") }
        }).collect()
    })
}

/// The same turns in another order (a seeded Fisher-Yates shuffle).
fn shuffled(turns: &[SpeakerTurn], seed: u64) -> Vec<SpeakerTurn> {
    let mut shuffled = turns.to_vec();
    let mut x = seed;
    for i in (1..shuffled.len()).rev() {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        shuffled.swap(i, (x >> 33) as usize % (i + 1));
    }
    shuffled
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("proptest-regressions"))),
        ..ProptestConfig::default()
    })]

    #[test]
    fn every_word_is_kept_with_a_known_speaker(words in words(), turns in turns()) {
        let a = attribute(words.clone(), turns);

        prop_assert_eq!(a.words.len(), words.len());
        for w in &a.words {
            prop_assert!(w.speaker.is_some_and(|s| s < a.speakers.len()), "{w:?} among {} speakers", a.speakers.len());
        }
    }

    #[test]
    fn utterances_hold_every_word_in_order(words in words(), turns in turns()) {
        let a = attribute(words, turns);

        let from_words: Vec<&str> = a.words.iter().map(|w| w.text.trim()).collect();
        let from_utterances: Vec<&str> = a.utterances.iter().map(|u| u.text.as_str()).collect();
        prop_assert_eq!(from_utterances.join(" "), from_words.join(" "));
        for u in &a.utterances {
            prop_assert!(u.start <= u.end, "{u:?}");
        }
    }

    #[test]
    fn speakers_are_numbered_in_the_order_they_first_speak(words in words(), turns in turns()) {
        let a = attribute(words, turns.clone());

        for (i, s) in a.speakers.iter().enumerate() {
            prop_assert_eq!(&s.label, &format!("SPEAKER_{i:02}"));
        }
        if let Some(first) = a.words.first() {
            prop_assert_eq!(first.speaker, Some(0));
        }
        prop_assert_eq!(a.turns.len(), turns.len());
        for t in &a.turns {
            prop_assert!(a.speakers.iter().any(|s| s.label == t.speaker), "{t:?}");
        }
    }

    #[test]
    fn without_turns_everything_goes_to_a_single_speaker(words in words()) {
        let a = attribute(words, vec![]);

        prop_assert!(a.speakers.len() <= 1);
        prop_assert!(a.words.iter().all(|w| w.speaker == Some(0)));
    }

    #[test]
    fn the_order_of_the_turns_does_not_matter(words in words(), turns in turns(), seed in any::<u64>()) {
        prop_assert_eq!(attribute(words.clone(), shuffled(&turns, seed)), attribute(words, turns));
    }

    #[test]
    fn removing_noises_twice_changes_nothing(words in words()) {
        prop_assert_eq!(without_noises(words.clone()), words);
    }
}

/// The case proptest shrank for issue #62: two turns start at 4.5 s, S0's short one and S1's long
/// one. Whichever the diarizer returns first, the words go to the same speakers.
#[test]
fn turns_starting_together_are_attributed_the_same_whatever_their_order() {
    let word = |start: f64, end: f64| Word { start, end, text: "bonjour".into(), confidence: 1.0, speaker: None };
    let turn = |start: f64, end: f64, speaker: &str| SpeakerTurn { start, end, speaker: speaker.into() };
    let words = vec![word(0.0, 1.85), word(3.63, 5.96), word(8.09, 8.09)];
    let s0_first = vec![turn(11.0, 11.1, "S0"), turn(4.5, 4.6, "S0"), turn(4.5, 10.13, "S1")];
    let s1_first = vec![turn(11.0, 11.1, "S0"), turn(4.5, 10.13, "S1"), turn(4.5, 4.6, "S0")];

    let a = attribute(words.clone(), s0_first);

    assert_eq!(a, attribute(words, s1_first));
    // The shorter turn comes first: S0 is the diarizer's first speaker, so the first word, with no
    // turn within a second, falls back to it; S1 speaks the most during the other two.
    let speakers: Vec<Option<usize>> = a.words.iter().map(|w| w.speaker).collect();
    assert_eq!(speakers, [Some(0), Some(1), Some(1)]);
}
