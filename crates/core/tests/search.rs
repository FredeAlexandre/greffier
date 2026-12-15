//! ⌘K search: a word from a title, a summary or a transcription, across all recordings, and the
//! moment at which to open the recording (the utterance, or the topic of a summary line). Then the
//! agents' search (`greffier search`) on the same index, and its read-only use of the cache.

mod bench;

use bench::Bench;
use greffier_core::{Command, DateTime, RecordingId, Role};
use greffier_core::search::{Found, Location, NearbyUtterance, SearchQuery, SearchReport, SearchResult};

const RELEASE: &str = "2026-11-20 10h00 - Revue de release";

/// What we look at in a result: where, at what moment, and the highlighted passage.
fn outline(r: &SearchResult) -> (Location, Option<f64>, &str) {
    (r.location, r.instant, &r.excerpt[r.highlight.0..r.highlight.1])
}

#[test]
fn a_summary_line_opens_the_recording_at_its_topic() {
    let bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;

    let results = bench.greffier.search("prévient");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].recording, id);
    assert_eq!(outline(&results[0]), (Location::Summary, Some(5.0), "prévient"));
    assert_eq!(results[0].excerpt, "Alexandre prévient le support.");
}

#[test]
fn a_decision_opens_the_recording_at_its_own_moment() {
    let bench = Bench::on_fixtures();

    let results = bench.greffier.search("vendredi");

    let found: Vec<_> = results.iter().map(outline).collect();
    assert_eq!(
        found,
        [
            // En bref and Actions have no moment: the recording opens at the start.
            (Location::Summary, None, "vendredi"),
            (Location::Summary, Some(2.0), "vendredi"),
            (Location::Summary, None, "vendredi"),
            (Location::Transcription, Some(2.0), "vendredi"),
        ]
    );
    assert_eq!(results[1].excerpt, "(0:00:02) Release lundi si la recette passe vendredi.");
    assert_eq!(results[2].excerpt, "Khalid — lancer la recette — vendredi");
}

#[test]
fn an_utterance_opens_the_recording_at_its_start_with_its_speaker() {
    let bench = Bench::on_fixtures();
    let id = bench.named_recording("2026-11-18 09h15 - Réunion").id;

    let results = bench.greffier.search("mesures");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].recording, id);
    assert_eq!(outline(&results[0]), (Location::Transcription, Some(6.5), "mesures"));
    assert_eq!(results[0].excerpt, "Il reste deux mesures à refaire.");
    assert_eq!(results[0].speaker.as_deref(), Some("SPEAKER_00"));
}

#[test]
fn title_is_found_without_a_timestamp() {
    let bench = Bench::on_fixtures();

    let results = bench.greffier.search("revue");

    assert_eq!(results.iter().map(outline).collect::<Vec<_>>(), [(Location::Title, None, "Revue")]);
    assert_eq!(results[0].excerpt, "Revue de release");
}

#[test]
fn case_and_accents_do_not_matter() {
    let bench = Bench::on_fixtures();

    let results = bench.greffier.search("  PREVIENS le Support ");

    assert_eq!(results.iter().map(outline).collect::<Vec<_>>(), [(Location::Transcription, Some(5.0), "préviens le support")]);
    assert!(bench.greffier.search("").is_empty());
    assert!(bench.greffier.search("kangourou").is_empty());
}

#[test]
fn search_follows_changes_made_in_the_app() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording("2026-11-18 09h15 - Réunion").id;

    bench.execute(Command::NameSpeaker { recording: id, speaker: 0, name: "Odile".into() });

    assert_eq!(bench.greffier.search("mesures")[0].speaker.as_deref(), Some("Odile"));
}

#[test]
fn search_follows_a_summary_edited_outside_the_app() {
    let mut bench = Bench::on_fixtures();
    let path = bench.greffier.folder().file(RELEASE, Role::Summary);
    let md = bench.read(&path).replace("- Alexandre prévient le support.", "- Alexandre prévient le support.\n- Le kangourou du support est en congé.");
    std::fs::write(&path, md).unwrap();

    bench.greffier.rescan_folder();

    assert_eq!(bench.greffier.search("kangourou").iter().map(outline).collect::<Vec<_>>(), [(Location::Summary, Some(5.0), "kangourou")]);
}

// --- The cache in the app folder -------------------------------------------------------------

fn cache_file(cache: &std::path::Path, name: &str) -> std::path::PathBuf {
    cache.join(format!("{name}.json"))
}

#[test]
fn cache_rebuilds_itself_if_missing() {
    let mut bench = Bench::on_fixtures();
    let cache = bench.enable_search_cache();
    assert!(cache_file(&cache, RELEASE).is_file());
    assert!(cache_file(&cache, "2026-11-18 09h15 - Réunion").is_file());

    std::fs::remove_dir_all(&cache).unwrap();
    bench.reopen();
    bench.enable_search_cache();

    assert!(bench.read(&cache_file(&cache, RELEASE)).contains("Alexandre prévient le support."));
    assert_eq!(bench.greffier.search("prévient").len(), 1);
}

#[test]
fn cache_follows_changes_to_the_recordings_folder() {
    let mut bench = Bench::on_fixtures();
    let cache = bench.enable_search_cache();
    let path = bench.greffier.folder().file(RELEASE, Role::Summary);
    let md = bench.read(&path).replace("- Alexandre prévient le support.", "- Le kangourou du support est en congé.");
    std::fs::write(&path, md).unwrap();

    bench.greffier.rescan_folder();

    let json = bench.read(&cache_file(&cache, RELEASE));
    assert!(json.contains("kangourou") && !json.contains("prévient"));

    // A folder deleted in the Finder: its entry leaves the cache.
    std::fs::remove_dir_all(bench.folder.join(RELEASE)).unwrap();
    bench.greffier.rescan_folder();
    assert!(!cache_file(&cache, RELEASE).exists());
    assert!(bench.greffier.search("kangourou").is_empty());
}

#[test]
fn a_stale_or_unreadable_cache_is_rebuilt_at_launch() {
    let mut bench = Bench::on_fixtures();
    let cache = bench.enable_search_cache();
    // App closed: the summary changes, and another recording's cache gets corrupted.
    let path = bench.greffier.folder().file(RELEASE, Role::Summary);
    let md = bench.read(&path).replace("- Alexandre prévient le support.", "- Le kangourou du support est en congé.");
    std::fs::write(&path, md).unwrap();
    std::fs::write(cache_file(&cache, "2026-11-18 09h15 - Réunion"), "{pas du json").unwrap();

    bench.reopen();
    bench.enable_search_cache();

    assert_eq!(bench.greffier.search("kangourou").len(), 1);
    assert!(bench.greffier.search("prévient").is_empty());
    assert_eq!(bench.greffier.search("mesures").len(), 1);
    assert!(bench.read(&cache_file(&cache, "2026-11-18 09h15 - Réunion")).contains("mesures"));
}

#[test]
fn a_changed_title_follows_in_search_and_cache() {
    let mut bench = Bench::on_fixtures();
    let cache = bench.enable_search_cache();
    let id = bench.named_recording(RELEASE).id;

    bench.execute(Command::ChangeTitle { recording: id, title: "Revue de sortie".into() });

    assert_eq!(bench.greffier.search("sortie").iter().map(outline).collect::<Vec<_>>(), [(Location::Title, None, "sortie")]);
    assert_eq!(bench.greffier.search("prévient")[0].recording, id);
    assert!(!cache_file(&cache, RELEASE).exists());
    assert!(cache_file(&cache, "2026-11-20 10h00 - Revue de sortie").is_file());
}

#[test]
fn a_long_passage_is_cut_between_two_words_around_the_found_word() {
    let mut bench = Bench::on_fixtures();
    let path = bench.greffier.folder().file(RELEASE, Role::Summary);
    let is_long = "Alexandre rappelle que la recette de vendredi conditionne tout le calendrier de la publication, puis il présente le kangourou mascotte de la nouvelle version, que toute l'équipe trouve réussi même si le support préfère attendre les retours des clients avant de valider.";
    let md = bench.read(&path).replace("- Alexandre prévient le support.", &format!("- {is_long}"));
    std::fs::write(&path, md).unwrap();
    bench.greffier.rescan_folder();

    let r = &bench.greffier.search("kangourou")[0];

    assert_eq!(r.excerpt, "…de la publication, puis il présente le kangourou mascotte de la nouvelle version, que toute l'équipe trouve réussi même si le support…");
    assert_eq!(&r.excerpt[r.highlight.0..r.highlight.1], "kangourou");
}

// --- The agents' search (`greffier search`) -----------------------------------------------------

const WORKSHOP: &str = "2026-11-21 14h00 - Atelier marque-pages";

const WORKSHOP_SUMMARY: &str = "## En bref\n\nLes bookmarks restent synchronisés.\n\n## Sujets abordés\n\n### Synchronisation (0:00:04)\n\n- Le serveur synchronise les bookmarks.\n- Les bookmarks partagés suivent.\n";

/// Adds a recording folder with these utterances (speaker, start, text) and this summary, as if
/// written outside the app, and rereads the folder.
fn add_recording(bench: &mut Bench, name: &str, utterances: &[(&str, f64, &str)], summary: Option<&str>) -> RecordingId {
    let folder = bench.folder.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let utterances: Vec<_> = utterances.iter().map(|(speaker, start, text)| serde_json::json!({ "speaker": speaker, "start": start, "end": start + 1.0, "text": text })).collect();
    std::fs::write(folder.join(format!("{name} - transcription.json")), serde_json::json!({ "version": 1, "utterances": utterances }).to_string()).unwrap();
    if let Some(md) = summary {
        std::fs::write(folder.join(format!("{name} - bilan.md")), md).unwrap();
    }
    bench.greffier.rescan_folder();
    bench.named_recording(name).id
}

/// The fixtures, and a workshop on bookmarks the day after the release review.
fn with_workshop() -> (Bench, RecordingId) {
    let mut bench = Bench::on_fixtures();
    let id = add_recording(
        &mut bench,
        WORKSHOP,
        &[
            ("SPEAKER_00", 0.0, "On regarde les marque-pages aujourd’hui."),
            ("SPEAKER_01", 4.0, "Les bookmarks du navigateur sont synchronisés avec le serveur."),
            ("SPEAKER_00", 9.0, "Le serveur des bookmarks tombe le lundi."),
            ("SPEAKER_01", 15.0, "Et l’équipe support le sait."),
            ("SPEAKER_00", 20.0, "On synchronise les bookmarks chaque nuit, et les bookmarks partagés aussi."),
        ],
        Some(WORKSHOP_SUMMARY),
    );
    (bench, id)
}

fn query(text: &str) -> SearchQuery {
    SearchQuery { text: text.into(), ..SearchQuery::default() }
}

/// What we look at in a result found by an agent: where, at what moment, which utterance.
fn spot(r: &Found) -> (Location, Option<f64>, Option<usize>) {
    (r.location, r.instant, r.utterance)
}

fn spots(report: &SearchReport) -> Vec<(Location, Option<f64>, Option<usize>)> {
    report.results.iter().map(spot).collect()
}

fn highlighted(r: &Found) -> Vec<&str> {
    r.highlights.iter().map(|&(a, b)| &r.excerpt[a..b]).collect()
}

#[test]
fn every_word_of_the_query_must_be_in_the_line_in_any_order() {
    let (bench, id) = with_workshop();

    let report = bench.greffier.find(&query("serveur bookmarks"));

    assert!(report.results.iter().all(|r| r.recording == id));
    assert_eq!(
        spots(&report),
        [(Location::Summary, Some(4.0), None), (Location::Transcription, Some(4.0), Some(1)), (Location::Transcription, Some(9.0), Some(2))]
    );
    assert_eq!(report.results[1].excerpt, "Les bookmarks du navigateur sont synchronisés avec le serveur.");
    assert_eq!(report.results[1].speaker.as_deref(), Some("SPEAKER_01"));
}

#[test]
fn a_quoted_phrase_must_be_in_the_line_as_it_is() {
    let (bench, _) = with_workshop();

    let phrase = bench.greffier.find(&query("\"serveur des bookmarks\""));
    let words = bench.greffier.find(&query("serveur des bookmarks"));
    let mixed = bench.greffier.find(&query("lundi \"le serveur\""));

    assert_eq!(spots(&phrase), [(Location::Transcription, Some(9.0), Some(2))]);
    assert_eq!(spots(&words), [(Location::Transcription, Some(9.0), Some(2))]);
    assert_eq!(highlighted(&words.results[0]), ["serveur", "des", "bookmarks"]);
    assert_eq!(highlighted(&phrase.results[0]), ["serveur des bookmarks"]);
    assert_eq!(spots(&mixed), [(Location::Transcription, Some(9.0), Some(2))]);
}

#[test]
fn the_agents_search_ignores_case_accents_and_apostrophes() {
    let (bench, _) = with_workshop();

    let report = bench.greffier.find(&query("L'EQUIPE Support"));

    assert_eq!(spots(&report), [(Location::Transcription, Some(15.0), Some(3))]);
    assert_eq!(highlighted(&report.results[0]), ["l’équipe", "support"]);
}

#[test]
fn a_single_word_is_found_as_by_the_quick_search() {
    let (bench, _) = with_workshop();

    for word in ["vendredi", "prévient", "mesures", "revue"] {
        let found = bench.greffier.find(&query(word));
        let quick = bench.greffier.search(word);
        let found: Vec<_> = found.results.iter().map(|r| (r.recording, r.location, r.instant, r.speaker.clone(), r.excerpt.clone(), r.highlights.clone())).collect();
        let quick: Vec<_> = quick.into_iter().map(|r| (r.recording, r.location, r.instant, r.speaker, r.excerpt, vec![r.highlight])).collect();
        assert_eq!(found, quick, "{word}");
    }
    let empty = bench.greffier.find(&query("  \"\" "));
    assert!(empty.results.is_empty());
    assert_eq!((empty.total, empty.recordings), (0, 0));
}

#[test]
fn recent_recordings_come_first_and_in_each_the_summary_before_the_transcription() {
    let (bench, workshop) = with_workshop();
    let release = bench.named_recording(RELEASE).id;
    let bench_test = bench.named_recording("2026-11-18 09h15 - Réunion").id;
    let unlimited = SearchQuery { text: "le".into(), summary_lines: usize::MAX, utterances: usize::MAX, results: usize::MAX, ..SearchQuery::default() };

    let report = bench.greffier.find(&unlimited);

    let mut recordings: Vec<_> = report.results.iter().map(|r| r.recording).collect();
    recordings.dedup();
    assert_eq!(recordings, [workshop, release, bench_test]);
    let rank = |l: Location| match l {
        Location::Title => 0,
        Location::Summary => 1,
        Location::Transcription => 2,
    };
    for pair in report.results.windows(2).filter(|p| p[0].recording == p[1].recording) {
        assert!((rank(pair[0].location), pair[0].utterance) <= (rank(pair[1].location), pair[1].utterance), "{pair:?}");
    }
    let release_spots: Vec<_> = report.results.iter().filter(|r| r.recording == release).map(spot).collect();
    assert_eq!(release_spots[0], (Location::Title, None, None));
    assert!(release_spots.contains(&(Location::Summary, Some(0.0), None)));
    assert_eq!(release_spots.last(), Some(&(Location::Transcription, Some(5.0), Some(2))));
}

#[test]
fn dates_keep_the_recordings_started_between_two_days_included() {
    let (bench, _) = with_workshop();
    let release = bench.named_recording(RELEASE).id;
    // The hours do not count: the release review started at 10h00 on the 20th.
    let between = SearchQuery { since: Some(DateTime::new(2026, 11, 19, 23, 59)), until: Some(DateTime::new(2026, 11, 20, 0, 0)), ..query("le") };

    let report = bench.greffier.find(&between);

    assert!(!report.results.is_empty());
    assert!(report.results.iter().all(|r| r.recording == release));
    assert_eq!(report.recordings, 1);
}

#[test]
fn a_speaker_keeps_only_their_utterances() {
    let (bench, _) = with_workshop();

    // SPEAKER_02 was merged into Alexandre; the summary line naming Alexandre is not his.
    let alexandre = bench.greffier.find(&SearchQuery { speaker: Some("alexandre".into()), ..query("support") });
    let khalid = bench.greffier.find(&SearchQuery { speaker: Some("KHALID".into()), ..query("recette") });

    assert_eq!(spots(&alexandre), [(Location::Transcription, Some(5.0), Some(2))]);
    assert_eq!(alexandre.results[0].speaker.as_deref(), Some("Alexandre"));
    assert_eq!(spots(&khalid), [(Location::Transcription, Some(2.0), Some(1))]);
    assert_eq!(khalid.results[0].speaker.as_deref(), Some("Khalid ?"));
}

#[test]
fn locations_keep_only_the_lines_found_there() {
    let (bench, _) = with_workshop();

    let summary = bench.greffier.find(&SearchQuery { locations: vec![Location::Summary], ..query("vendredi") });
    let title_and_transcription = bench.greffier.find(&SearchQuery { locations: vec![Location::Title, Location::Transcription], ..query("release") });

    assert_eq!(spots(&summary), [(Location::Summary, None, None), (Location::Summary, Some(2.0), None), (Location::Summary, None, None)]);
    assert_eq!(spots(&title_and_transcription), [(Location::Title, None, None), (Location::Transcription, Some(0.0), Some(0))]);
}

#[test]
fn limits_per_recording_keep_the_first_lines_and_the_report_counts_them_all() {
    let (bench, id) = with_workshop();

    let report = bench.greffier.find(&SearchQuery { summary_lines: 2, utterances: 1, ..query("bookmarks") });

    assert_eq!(spots(&report), [(Location::Summary, None, None), (Location::Summary, Some(4.0), None), (Location::Transcription, Some(4.0), Some(1))]);
    assert!(report.results.iter().all(|r| r.recording == id));
    assert_eq!((report.total, report.recordings), (6, 1));
}

#[test]
fn the_total_limit_cuts_the_results_and_the_report_counts_them_all() {
    let (bench, _) = with_workshop();
    let unlimited = bench.greffier.find(&SearchQuery { summary_lines: usize::MAX, utterances: usize::MAX, results: usize::MAX, ..query("le") });

    let report = bench.greffier.find(&SearchQuery { summary_lines: usize::MAX, utterances: usize::MAX, results: 3, ..query("le") });

    assert_eq!(report.results, unlimited.results[..3]);
    assert_eq!((report.total, report.recordings), (unlimited.results.len(), 3));
    assert_eq!((unlimited.total, unlimited.recordings), (unlimited.results.len(), 3));
}

#[test]
fn every_word_found_is_highlighted_once() {
    let (bench, _) = with_workshop();

    let twice = bench.greffier.find(&SearchQuery { locations: vec![Location::Transcription], ..query("nuit bookmarks") });
    // "marks" is inside "bookmarks": one highlight.
    let overlapping = bench.greffier.find(&query("tombe bookmarks marks"));

    assert_eq!(twice.results[0].excerpt, "On synchronise les bookmarks chaque nuit, et les bookmarks partagés aussi.");
    assert_eq!(highlighted(&twice.results[0]), ["bookmarks", "nuit", "bookmarks"]);
    assert_eq!(highlighted(&overlapping.results[0]), ["bookmarks", "tombe"]);
}

#[test]
fn context_gives_the_utterances_around_the_one_found() {
    let (bench, _) = with_workshop();
    let around = |text: &str, context: usize| {
        let report = bench.greffier.find(&SearchQuery { context, ..query(text) });
        report.results.into_iter().find(|r| r.location == Location::Transcription).expect("an utterance")
    };
    let indexes = |nearby: &[NearbyUtterance]| nearby.iter().map(|u| u.index).collect::<Vec<_>>();

    let r = around("tombe", 1);
    assert_eq!((indexes(&r.before), indexes(&r.after)), (vec![1], vec![3]));
    assert_eq!(
        r.before[0],
        NearbyUtterance { index: 1, start: 4.0, speaker: Some("SPEAKER_01".into()), text: "Les bookmarks du navigateur sont synchronisés avec le serveur.".into() }
    );
    // Cut at the start and at the end of the transcription.
    let r = around("regarde", 2);
    assert_eq!((indexes(&r.before), indexes(&r.after)), (vec![], vec![1, 2]));
    let r = around("nuit", 2);
    assert_eq!((indexes(&r.before), indexes(&r.after)), (vec![2, 3], vec![]));
    // Without context, nothing around.
    let r = around("tombe", 0);
    assert!(r.before.is_empty() && r.after.is_empty());
}

#[test]
fn a_wide_excerpt_is_cut_around_the_first_word_found_and_a_short_line_is_whole() {
    let mut bench = Bench::on_fixtures();
    let long = "Alexandre rappelle que la recette de vendredi conditionne tout le calendrier de la publication, et que le support doit être prévenu avant lundi, puis il présente le kangourou mascotte de la nouvelle version, que toute l'équipe trouve réussi même si le support préfère attendre les retours des clients avant de valider la mascotte, et Khalid propose de la montrer aux clients pendant la démo de jeudi pour avoir leur avis.";
    let short = "Khalid trouve que la recette de vendredi et la publication de lundi laissent trop peu de temps pour corriger les retours du support et du kangourou.";
    add_recording(&mut bench, WORKSHOP, &[("SPEAKER_00", 0.0, long), ("SPEAKER_01", 30.0, short)], None);

    let report = bench.greffier.find(&query("kangourou mascotte"));
    let quick = bench.greffier.search("kangourou");

    // About 200 characters, a third of them before the first word; the second "mascotte" is
    // beyond the excerpt.
    let r = &report.results[0];
    assert_eq!(
        r.excerpt,
        "…le support doit être prévenu avant lundi, puis il présente le kangourou mascotte de la nouvelle version, que toute l'équipe trouve réussi même si le support préfère attendre les retours des…"
    );
    assert!(r.excerpt.chars().count() > quick[0].excerpt.chars().count());
    assert_eq!(highlighted(r), ["kangourou", "mascotte"]);
    let r = &bench.greffier.find(&query("kangourou")).results[1];
    assert_eq!(r.excerpt, short);
    assert_eq!(highlighted(r), ["kangourou"]);
    assert!(quick[1].excerpt.starts_with('…'));
}

// --- The cache read by another process -------------------------------------------------------

/// The cache folder's files: names and bytes.
fn snapshot(cache: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(cache).unwrap().map(|f| f.unwrap()).map(|f| (f.file_name().to_string_lossy().into_owned(), std::fs::read(f.path()).unwrap())).collect()
}

#[test]
fn the_command_line_reads_the_cache_without_ever_writing_into_it() {
    let (mut bench, _) = with_workshop();
    let cache = bench.enable_search_cache();
    let release = cache_file(&cache, RELEASE);
    // An entry up to date (changed here only to see that it is read), a stale one, a missing
    // one, one whose recording is gone, and an interrupted write.
    let tampered = bench.read(&release).replace("prévient le support", "prévient le kangourou");
    std::fs::write(&release, tampered).unwrap();
    let transcription = bench.folder.join("2026-11-18 09h15 - Réunion/2026-11-18 09h15 - Réunion - transcription.json");
    std::fs::write(&transcription, bench.read(&transcription).replace("deux mesures", "trois mesures")).unwrap();
    std::fs::remove_file(cache_file(&cache, WORKSHOP)).unwrap();
    std::fs::write(cache_file(&cache, "2026-11-01 09h00 - Réunion"), "{}").unwrap();
    std::fs::write(cache.join(".2026-11-01 09h00 - Réunion.json.partial"), "{").unwrap();
    let before = snapshot(&cache);

    bench.reopen();
    bench.greffier.read_search_cache(&cache);

    let found = |bench: &Bench, text: &str| bench.greffier.find(&query(text)).total;
    assert_eq!(found(&bench, "prévient le kangourou"), 1);
    assert_eq!((found(&bench, "trois mesures"), found(&bench, "deux mesures")), (1, 0));
    assert_eq!(found(&bench, "tombe"), 1);
    // A change while it runs: still nothing written.
    std::fs::write(&transcription, bench.read(&transcription).replace("trois mesures", "quatre mesures")).unwrap();
    bench.greffier.rescan_folder();
    assert_eq!(found(&bench, "quatre mesures"), 1);
    assert_eq!(snapshot(&cache), before);
}
