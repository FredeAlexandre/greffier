//! Naming and merging speakers: the summary's proposals, confirming or correcting a name, merging
//! two speakers that are the same voice (and undoing the merge), and the resulting files (sheet,
//! readable transcription, structured transcription).

mod bench;

use bench::{Bench, word, turn};
use greffier_core::adapters::{Adapters, SummarySpeaker, ReviewResult, SummaryResult};
use greffier_core::fake::{FakeAgent, FakeDiarizer, FakeTranscriber};
use greffier_core::{Command, RecordingId, Role, Status};

/// Three utterances: SPEAKER_00 greets, SPEAKER_01 answers, SPEAKER_02 (actually SPEAKER_00's
/// voice) follows up. The summary agent recognizes Alexandre and Khalid, sees that SPEAKER_02 is
/// probably Alexandre, and does not know who SPEAKER_03 is, who says only one word.
fn adapters() -> Adapters {
    let words = vec![
        word(0.0, 0.5, "Bonjour"),
        word(0.5, 0.8, "à"),
        word(0.8, 1.5, "tous."),
        word(3.0, 3.4, "Salut"),
        word(3.4, 4.0, "Alexandre."),
        word(6.0, 6.5, "On"),
        word(6.5, 7.0, "commence ?"),
        word(9.0, 10.0, "Oui."),
    ];
    let turns = vec![turn(0.0, 1.6, "SPEAKER_00"), turn(2.9, 4.1, "SPEAKER_01"), turn(5.9, 7.1, "SPEAKER_02"), turn(8.9, 10.1, "SPEAKER_03")];
    let speakers = vec![
        SummarySpeaker { speaker: "SPEAKER_00".into(), proposed_name: "Alexandre".into(), justification: "Khalid l'appelle Alexandre à 0:00:03.".into(), same_voice_as: None },
        SummarySpeaker { speaker: "SPEAKER_01".into(), proposed_name: "Khalid".into(), justification: "Répond à Alexandre à 0:00:03.".into(), same_voice_as: None },
        SummarySpeaker { speaker: "SPEAKER_02".into(), proposed_name: "Alexandre".into(), justification: "Même voix qu'Alexandre, qui relance à 0:00:06.".into(), same_voice_as: Some("SPEAKER_00".into()) },
        SummarySpeaker { speaker: "SPEAKER_03".into(), proposed_name: String::new(), justification: "Ne dit que « Oui » à 0:00:09 ; personne ne le nomme.".into(), same_voice_as: None },
    ];
    let mut a = bench::adapters();
    a.transcriber = Box::new(FakeTranscriber::fixed(bench::STAGE_DURATION, words));
    a.diarizer = Box::new(FakeDiarizer::fixed(bench::STAGE_DURATION, turns));
    a.agent = Box::new(FakeAgent::new(
        bench::STAGE_DURATION,
        |_| Ok(ReviewResult::default()),
        bench::STAGE_DURATION,
        move |_| Ok((bench::SUMMARY.to_string(), SummaryResult { speakers: speakers.clone(), ..bench::summary_result() })),
    ));
    a
}

fn done_recording() -> (Bench, RecordingId) {
    let mut bench = Bench::with(adapters());
    let id = bench.recording_to_process();
    bench.execute(Command::Process(id));
    bench.advance_until(id, |s| *s == Status::Done);
    (bench, id)
}

fn file(bench: &Bench, id: RecordingId, role: Role) -> String {
    let name = bench.recording(id).folder_name.clone();
    bench.read(&bench.greffier.folder().file(&name, role))
}

/// A table of the sheet's front matter: the `key:` line and its indented lines.
fn block(sheet: &str, key: &str) -> String {
    let mut lines = sheet.lines().skip_while(|l| *l != format!("{key}:"));
    let first = lines.next().unwrap_or_else(|| panic!("no {key} in the sheet:\n{sheet}"));
    std::iter::once(first).chain(lines.take_while(|l| l.starts_with("  "))).map(|l| format!("{l}\n")).collect()
}

#[test]
fn summary_proposes_a_name_and_a_rationale_for_each_speaker() {
    let (bench, id) = done_recording();
    let r = bench.recording(id);
    let seen: Vec<(String, Option<String>, String)> = r.speakers.iter().map(|l| (l.label.clone(), l.proposal.clone(), l.justification.clone())).collect();
    assert_eq!(
        seen,
        [
            ("SPEAKER_00".into(), Some("Alexandre".into()), "Khalid l'appelle Alexandre à 0:00:03.".into()),
            ("SPEAKER_01".into(), Some("Khalid".into()), "Répond à Alexandre à 0:00:03.".into()),
            ("SPEAKER_02".into(), Some("Alexandre".into()), "Même voix qu'Alexandre, qui relance à 0:00:06.".into()),
            ("SPEAKER_03".into(), None, "Ne dit que « Oui » à 0:00:09 ; personne ne le nomme.".into()),
        ]
    );
    assert_eq!(r.speakers[2].suggested_merge, Some(0));
    assert!(r.speakers.iter().all(|l| l.name.is_none()), "a proposal is not a confirmed name");

    let sheet = file(&bench, id, Role::Sheet);
    assert_eq!(
        block(&sheet, "propositions"),
        "propositions:\n  SPEAKER_00:\n    nom: \"Alexandre\"\n    justification: \"Khalid l'appelle Alexandre à 0:00:03.\"\n  SPEAKER_01:\n    nom: \"Khalid\"\n    justification: \"Répond à Alexandre à 0:00:03.\"\n  SPEAKER_02:\n    nom: \"Alexandre\"\n    justification: \"Même voix qu'Alexandre, qui relance à 0:00:06.\"\n    meme_voix_que: SPEAKER_00\n  SPEAKER_03:\n    nom: \"\"\n    justification: \"Ne dit que « Oui » à 0:00:09 ; personne ne le nomme.\"\n",
    );
}

/// The utterance lines of the readable transcription.
fn readable_utterances(md: &str) -> Vec<String> {
    md.lines().filter(|l| l.starts_with('[')).map(String::from).collect()
}

fn json(bench: &Bench, id: RecordingId) -> serde_json::Value {
    serde_json::from_str(&file(bench, id, Role::StructuredTranscription)).expect("structured transcription")
}

#[test]
fn confirming_then_correcting_a_name_writes_it_to_the_sheet_and_the_readable_transcript() {
    let (mut bench, id) = done_recording();

    bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alexandre".into() });
    bench.execute(Command::NameSpeaker { recording: id, speaker: 1, name: "Khalid".into() });
    assert_eq!(block(&file(&bench, id, Role::Sheet), "locuteurs"), "locuteurs:\n  SPEAKER_00: \"Alexandre\"\n  SPEAKER_01: \"Khalid\"\n");

    // Correcting: a name other than the proposed one, surrounding spaces removed.
    bench.execute(Command::NameSpeaker { recording: id, speaker: 1, name: "  Jérôme ".into() });
    let r = bench.recording(id);
    assert_eq!(r.speakers[1].name.as_deref(), Some("Jérôme"));
    assert_eq!(r.speakers[1].display_name(), "Jérôme");
    assert_eq!(block(&file(&bench, id, Role::Sheet), "locuteurs"), "locuteurs:\n  SPEAKER_00: \"Alexandre\"\n  SPEAKER_01: \"Jérôme\"\n");
    assert_eq!(
        readable_utterances(&file(&bench, id, Role::ReadableTranscription)),
        ["[0:00:00] Alexandre : Bonjour à tous.", "[0:00:03] Jérôme : Salut Alexandre.", "[0:00:06] SPEAKER_02 : On commence ?", "[0:00:09] SPEAKER_03 : Oui."]
    );

    // The structured transcription keeps the labels, and gives the mapping.
    let j = json(&bench, id);
    assert_eq!(j["utterances"][1]["speaker"], "SPEAKER_01");
    assert_eq!(j["words"][3]["speaker"], "SPEAKER_01");
    assert_eq!(j["names"], serde_json::json!({ "SPEAKER_00": "Alexandre", "SPEAKER_01": "Jérôme" }));

    let rejection = bench.greffier.execute(Command::NameSpeaker { recording: id, speaker: 1, name: "  ".into() });
    assert!(rejection.is_err(), "an empty name");
    assert!(bench.greffier.execute(Command::NameSpeaker { recording: id, speaker: 9, name: "Odile".into() }).is_err(), "unknown speaker");
}

#[test]
fn merging_two_speakers_joins_them_everywhere() {
    let (mut bench, id) = done_recording();
    bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alexandre".into() });
    let (alexandre, speaker_02) = (bench.recording(id).speaking_time(0), bench.recording(id).speaking_time(2));
    assert!(alexandre > 0.0 && speaker_02 > 0.0);

    bench.execute(Command::MergeSpeakers { recording: id, speaker: 2, into: 0 });
    let r = bench.recording(id);
    // Timeline and speaker list: one track fewer, SPEAKER_02's utterance goes to Alexandre.
    assert_eq!(r.active_speakers().collect::<Vec<_>>(), [0, 1, 3]);
    let displayed: Vec<usize> = r.utterances.iter().map(|x| r.displayed_speaker(x.speaker)).collect();
    assert_eq!(displayed, [0, 1, 0, 3]);
    // Speaking time: SPEAKER_02's is added to Alexandre's.
    assert!((r.speaking_time(0) - (alexandre + speaker_02)).abs() < 1e-9, "SPEAKER_02's speaking time goes to Alexandre");
    let total: f64 = r.active_speakers().map(|i| r.speaking_time(i)).sum();
    assert!((total - 1.0).abs() < 1e-9, "the remaining speakers' shares add up to 100% ({total})");
    assert_eq!(r.speakers[2].suggested_merge, None, "the suggested merge is done");

    assert_eq!(
        readable_utterances(&file(&bench, id, Role::ReadableTranscription)),
        ["[0:00:00] Alexandre : Bonjour à tous.", "[0:00:03] SPEAKER_01 : Salut Alexandre.", "[0:00:06] Alexandre : On commence ?", "[0:00:09] SPEAKER_03 : Oui."]
    );
    let sheet = file(&bench, id, Role::Sheet);
    assert_eq!(block(&sheet, "locuteurs"), "locuteurs:\n  SPEAKER_00: \"Alexandre\"\n  SPEAKER_02: \"Alexandre\"\n", "the names, merges included");
    assert_eq!(block(&sheet, "fusions"), "fusions:\n  SPEAKER_02: SPEAKER_00\n");
    let j = json(&bench, id);
    assert_eq!(j["utterances"][2]["speaker"], "SPEAKER_02", "the structured transcription keeps the original label");
    assert_eq!(j["speakers"], serde_json::json!(["SPEAKER_00", "SPEAKER_01", "SPEAKER_02", "SPEAKER_03"]));
    assert_eq!(j["merges"], serde_json::json!({ "SPEAKER_02": "SPEAKER_00" }));
    assert_eq!(j["names"], serde_json::json!({ "SPEAKER_00": "Alexandre", "SPEAKER_02": "Alexandre" }));
}

#[test]
fn a_named_speaker_merged_into_an_unnamed_speaker_gives_it_its_name() {
    let (mut bench, id) = done_recording();
    bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alexandre".into() });
    bench.execute(Command::MergeSpeakers { recording: id, speaker: 0, into: 2 });
    let r = bench.recording(id);
    assert_eq!(r.active_speakers().collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(r.speakers[2].name.as_deref(), Some("Alexandre"));
    assert_eq!(r.speakers[2].name_lent_by, Some(0), "lent by the merged voice, until split");
    assert_eq!(r.speaker_name(0), Some("Alexandre"), "the merged voice displays the remaining one's name");
    assert_eq!(readable_utterances(&file(&bench, id, Role::ReadableTranscription))[0], "[0:00:00] Alexandre : Bonjour à tous.");

    // Naming a merged speaker names the one that replaces it.
    bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alex".into() });
    assert_eq!(bench.recording(id).speakers[2].name.as_deref(), Some("Alex"));
    assert_eq!(block(&file(&bench, id, Role::Sheet), "locuteurs"), "locuteurs:\n  SPEAKER_00: \"Alex\"\n  SPEAKER_02: \"Alex\"\n");
}

#[test]
fn a_merge_never_makes_a_loop() {
    let (mut bench, id) = done_recording();
    bench.execute(Command::MergeSpeakers { recording: id, speaker: 1, into: 2 });
    bench.execute(Command::MergeSpeakers { recording: id, speaker: 3, into: 1 });
    let r = bench.recording(id);
    assert_eq!(r.active_speakers().collect::<Vec<_>>(), [0, 2]);
    assert_eq!(r.displayed_speaker(3), 2, "merged into an already merged speaker: goes to the end of the chain");

    for (speaker, into) in [(1, 3), (2, 3), (3, 3), (1, 9)] {
        let rejection = bench.greffier.execute(Command::MergeSpeakers { recording: id, speaker, into });
        assert!(rejection.is_err(), "{speaker} into {into}: already the same voice or unknown");
    }
    let r = bench.recording(id);
    assert_eq!(r.utterances.iter().map(|x| r.displayed_speaker(x.speaker)).collect::<Vec<_>>(), [0, 2, 2, 2]);
}

/// Names Alexandre and Khalid, merges SPEAKER_02 into Alexandre.
fn named_and_merged_recording() -> (Bench, RecordingId) {
    let (mut bench, id) = done_recording();
    bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alexandre".into() });
    bench.execute(Command::NameSpeaker { recording: id, speaker: 1, name: "Khalid".into() });
    bench.execute(Command::MergeSpeakers { recording: id, speaker: 2, into: 0 });
    (bench, id)
}

#[test]
fn names_merges_and_proposals_persist_across_launches() {
    let (mut bench, id) = named_and_merged_recording();
    let before = bench.recording(id).speakers.clone();
    let name = bench.recording(id).folder_name.clone();

    bench.reopen();
    assert_eq!(bench.named_recording(&name).speakers, before);
}

#[test]
fn without_sheet_the_structured_transcription_is_enough_to_recover_names_and_merges() {
    let (mut bench, id) = named_and_merged_recording();
    let name = bench.recording(id).folder_name.clone();
    std::fs::remove_file(bench.greffier.folder().file(&name, Role::Sheet)).unwrap();

    bench.reopen();
    let r = bench.named_recording(&name);
    let names: Vec<Option<&str>> = r.speakers.iter().map(|l| l.name.as_deref()).collect();
    assert_eq!(names, [Some("Alexandre"), Some("Khalid"), None, None]);
    assert_eq!(r.active_speakers().collect::<Vec<_>>(), [0, 1, 3]);
    assert_eq!(r.speaker_name(2), Some("Alexandre"));
}

#[test]
fn undoing_a_merge_gives_the_speaker_back_their_utterances() {
    let (mut bench, id) = named_and_merged_recording();
    bench.execute(Command::SplitSpeaker { recording: id, speaker: 2 });
    let r = bench.recording(id);
    assert_eq!(r.active_speakers().collect::<Vec<_>>(), [0, 1, 2, 3]);
    assert_eq!(r.speakers[2].name, None);
    assert_eq!(r.speakers[2].proposal.as_deref(), Some("Alexandre"), "the agent's proposal stays");
    assert_eq!(readable_utterances(&file(&bench, id, Role::ReadableTranscription))[2], "[0:00:06] SPEAKER_02 : On commence ?");
    assert!(!file(&bench, id, Role::Sheet).contains("fusions:"));

    assert!(bench.greffier.execute(Command::SplitSpeaker { recording: id, speaker: 2 }).is_err(), "it is no longer merged");
}

#[test]
fn search_follows_names_and_merges() {
    let speaker = |bench: &Bench| bench.greffier.search("commence")[0].speaker.clone();
    let (mut bench, id) = done_recording();
    assert_eq!(speaker(&bench).as_deref(), Some("Alexandre ?"), "the agent's proposal, to be confirmed");

    bench.execute(Command::MergeSpeakers { recording: id, speaker: 2, into: 1 });
    bench.execute(Command::NameSpeaker { recording: id, speaker: 2, name: "Odile".into() });
    assert_eq!(speaker(&bench).as_deref(), Some("Odile"), "the voice that replaces it, with the given name");

    bench.execute(Command::SplitSpeaker { recording: id, speaker: 2 });
    assert_eq!(speaker(&bench).as_deref(), Some("Alexandre ?"));
}

/// The three files that carry names and merges: sheet, readable transcription, structured
/// transcription.
fn name_files(bench: &Bench, id: RecordingId) -> [String; 3] {
    [Role::Sheet, Role::ReadableTranscription, Role::StructuredTranscription].map(|role| file(bench, id, role))
}

/// The displayed name of each speaker (merges followed), as the timeline and the speaker list show
/// it.
fn displayed_names(bench: &Bench, id: RecordingId) -> Vec<String> {
    let r = bench.recording(id);
    (0..r.speakers.len()).map(|i| r.speakers[r.displayed_speaker(i)].display_name()).collect()
}

/// Restarts the core when `relaunch`, then gives the recording's (possibly new) id back.
fn maybe_reopen(bench: &mut Bench, id: RecordingId, relaunch: bool) -> RecordingId {
    if !relaunch {
        return id;
    }
    let name = bench.recording(id).folder_name.clone();
    bench.reopen();
    bench.named_recording(&name).id
}

#[test]
fn splitting_gives_back_the_confirmed_name_and_the_files_from_before_the_merge() {
    for relaunch in [false, true] {
        let (mut bench, id) = done_recording();
        bench.execute(Command::NameSpeaker { recording: id, speaker: 1, name: "Khalid".into() });
        bench.execute(Command::NameSpeaker { recording: id, speaker: 2, name: "Aref".into() });
        let (speakers, files) = (bench.recording(id).speakers.clone(), name_files(&bench, id));

        bench.execute(Command::MergeSpeakers { recording: id, speaker: 2, into: 1 });
        // While merged, Aref is Khalid everywhere.
        assert_eq!(displayed_names(&bench, id), ["Alexandre ?", "Khalid", "Khalid", "SPEAKER_03"]);
        assert_eq!(bench.recording(id).speaker_name(2), Some("Khalid"));
        assert_eq!(readable_utterances(&file(&bench, id, Role::ReadableTranscription))[2], "[0:00:06] Khalid : On commence ?");
        assert_eq!(block(&file(&bench, id, Role::Sheet), "locuteurs"), "locuteurs:\n  SPEAKER_01: \"Khalid\"\n  SPEAKER_02: \"Khalid\"\n");
        assert_eq!(json(&bench, id)["names"], serde_json::json!({ "SPEAKER_01": "Khalid", "SPEAKER_02": "Khalid" }));

        let id = maybe_reopen(&mut bench, id, relaunch);
        assert_eq!(displayed_names(&bench, id), ["Alexandre ?", "Khalid", "Khalid", "SPEAKER_03"], "relaunch: {relaunch}");
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 2 });
        assert_eq!(bench.recording(id).speakers, speakers, "relaunch: {relaunch}");
        assert_eq!(displayed_names(&bench, id), ["Alexandre ?", "Khalid", "Aref", "SPEAKER_03"]);
        assert_eq!(name_files(&bench, id), files, "relaunch: {relaunch}");
    }
}

#[test]
fn a_name_lent_to_the_remaining_voice_at_merge_goes_back_at_split() {
    for relaunch in [false, true] {
        let (mut bench, id) = done_recording();
        bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alexandre".into() });
        let (speakers, files) = (bench.recording(id).speakers.clone(), name_files(&bench, id));

        bench.execute(Command::MergeSpeakers { recording: id, speaker: 0, into: 2 });
        assert_eq!(displayed_names(&bench, id), ["Alexandre", "Khalid ?", "Alexandre", "SPEAKER_03"]);

        let id = maybe_reopen(&mut bench, id, relaunch);
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 0 });
        assert_eq!(bench.recording(id).speakers, speakers, "SPEAKER_02 had no name before the merge (relaunch: {relaunch})");
        assert_eq!(displayed_names(&bench, id), ["Alexandre", "Khalid ?", "Alexandre ?", "SPEAKER_03"]);
        assert_eq!(name_files(&bench, id), files, "relaunch: {relaunch}");
    }
}

#[test]
fn a_name_corrected_while_merged_stays_with_the_remaining_voice() {
    for relaunch in [false, true] {
        let (mut bench, id) = done_recording();
        bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alexandre".into() });
        bench.execute(Command::MergeSpeakers { recording: id, speaker: 0, into: 2 });
        // Correcting the merged voice names the one that remains: it is its own name from now on.
        bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alex".into() });
        assert_eq!(displayed_names(&bench, id), ["Alex", "Khalid ?", "Alex", "SPEAKER_03"]);

        let id = maybe_reopen(&mut bench, id, relaunch);
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 0 });
        assert_eq!(displayed_names(&bench, id), ["Alexandre", "Khalid ?", "Alex", "SPEAKER_03"], "relaunch: {relaunch}");
        assert_eq!(block(&file(&bench, id, Role::Sheet), "locuteurs"), "locuteurs:\n  SPEAKER_00: \"Alexandre\"\n  SPEAKER_02: \"Alex\"\n");
    }
}

#[test]
fn splitting_one_merge_of_a_chain_undoes_only_that_one() {
    for relaunch in [false, true] {
        // Alexandre (SPEAKER_00) into SPEAKER_03, then SPEAKER_03 into SPEAKER_01: neither had a
        // name, both bear Alexandre's.
        let (mut bench, id) = done_recording();
        bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Alexandre".into() });
        let (alone, alone_files) = (bench.recording(id).speakers.clone(), name_files(&bench, id));
        bench.execute(Command::MergeSpeakers { recording: id, speaker: 0, into: 3 });
        let (first, first_files) = (bench.recording(id).speakers.clone(), name_files(&bench, id));
        bench.execute(Command::MergeSpeakers { recording: id, speaker: 3, into: 1 });
        assert_eq!(displayed_names(&bench, id), ["Alexandre", "Alexandre", "Alexandre ?", "Alexandre"]);
        let id = maybe_reopen(&mut bench, id, relaunch);
        assert_eq!(displayed_names(&bench, id), ["Alexandre", "Alexandre", "Alexandre ?", "Alexandre"], "relaunch: {relaunch}");
        let both = bench.recording(id).speakers.clone();

        // Undoing the last merge: back to the first merge alone.
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 3 });
        assert_eq!(bench.recording(id).speakers, first, "relaunch: {relaunch}");
        assert_eq!(name_files(&bench, id), first_files, "relaunch: {relaunch}");
        let id = maybe_reopen(&mut bench, id, relaunch);
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 0 });
        assert_eq!(bench.recording(id).speakers, alone, "relaunch: {relaunch}");
        assert_eq!(name_files(&bench, id), alone_files, "relaunch: {relaunch}");

        // Undoing the first merge while the second stays: the name leaves both voices that only
        // bore it through the merges.
        bench.execute(Command::MergeSpeakers { recording: id, speaker: 0, into: 3 });
        bench.execute(Command::MergeSpeakers { recording: id, speaker: 3, into: 1 });
        assert_eq!(bench.recording(id).speakers, both);
        let id = maybe_reopen(&mut bench, id, relaunch);
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 0 });
        assert_eq!(displayed_names(&bench, id), ["Alexandre", "Khalid ?", "Alexandre ?", "Khalid ?"], "relaunch: {relaunch}");
        assert_eq!(bench.recording(id).speaker_name(3), None);
    }
}

#[test]
fn a_merge_into_a_named_voice_keeps_the_merged_name_through_a_chain() {
    for relaunch in [false, true] {
        // Aref (SPEAKER_02) into SPEAKER_00, which takes his name, then SPEAKER_00 into Khalid.
        let (mut bench, id) = done_recording();
        bench.execute(Command::NameSpeaker { recording: id, speaker: 1, name: "Khalid".into() });
        bench.execute(Command::NameSpeaker { recording: id, speaker: 2, name: "Aref".into() });
        let alone = bench.recording(id).speakers.clone();
        bench.execute(Command::MergeSpeakers { recording: id, speaker: 2, into: 0 });
        let first = bench.recording(id).speakers.clone();
        bench.execute(Command::MergeSpeakers { recording: id, speaker: 0, into: 1 });
        assert_eq!(displayed_names(&bench, id), ["Khalid", "Khalid", "Khalid", "SPEAKER_03"]);

        let id = maybe_reopen(&mut bench, id, relaunch);
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 0 });
        assert_eq!(bench.recording(id).speakers, first, "relaunch: {relaunch}");
        assert_eq!(displayed_names(&bench, id), ["Aref", "Khalid", "Aref", "SPEAKER_03"]);
        let id = maybe_reopen(&mut bench, id, relaunch);
        bench.execute(Command::SplitSpeaker { recording: id, speaker: 2 });
        assert_eq!(bench.recording(id).speakers, alone, "relaunch: {relaunch}");
    }
}
