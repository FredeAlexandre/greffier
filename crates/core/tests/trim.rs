//! Trimming a recording: finding the meeting's end on the Mac-audio track, the proposal held
//! before processing, and the trim itself (the original to the Trash, the meeting following the
//! trimmed recording).

mod bench;

use greffier_core::trim::{EndDetection, find_end, meeting_end};

/// One level per 100 ms window, as the energy extraction gives it.
const WINDOW: f64 = 0.1;
/// Digital silence: what the Mac-audio track holds once the call is over.
const SILENCE: f32 = -120.0;
const SPEECH: f32 = -24.0;

/// `seconds` of a level.
fn level(level: f32, seconds: f64) -> Vec<f32> {
    vec![level; (seconds / WINDOW).round() as usize]
}

/// `seconds` of conversation: 1.5 s of voice, 0.5 s of pause between words (quiet, not digital
/// silence), over and over.
fn speech(seconds: f64) -> Vec<f32> {
    let mut v = Vec::new();
    while (v.len() as f64) * WINDOW < seconds {
        v.extend(level(SPEECH, 1.5));
        v.extend(level(-65.0, 0.5));
    }
    v.truncate((seconds / WINDOW).round() as usize);
    v
}

fn concat(parts: &[Vec<f32>]) -> Vec<f32> {
    parts.concat()
}

/// The end found on the Mac audio alone (no microphone track).
fn end(levels: &[f32]) -> Option<f64> {
    meeting_end(levels, &[], WINDOW, &EndDetection::default())
}

/// The end found on the Mac audio, with the microphone's levels.
fn end_with_microphone(mac_audio: &[f32], microphone: &[f32]) -> Option<f64> {
    meeting_end(mac_audio, microphone, WINDOW, &EndDetection::default())
}

/// The end found is within a few seconds of `expected` (it carries a small margin after the
/// last sound, never before it).
fn assert_near(found: Option<f64>, expected: f64) {
    let found = found.unwrap_or_else(|| panic!("no end found, expected {expected} s"));
    assert!((expected..=expected + 10.0).contains(&found), "end found at {found} s, expected a few seconds after {expected} s");
}

#[test]
fn the_end_is_the_last_conversation_before_a_long_digital_silence() {
    // 25 min of meeting, then 3 h of silence.
    let levels = concat(&[speech(1500.0), level(SILENCE, 3.0 * 3600.0)]);
    assert_near(end(&levels), 1500.0);
}

#[test]
fn an_isolated_notification_in_the_silence_is_ignored() {
    // A Slack notification (1 s) an hour after the meeting.
    let levels = concat(&[speech(1500.0), level(SILENCE, 3600.0), level(-30.0, 1.0), level(SILENCE, 3600.0)]);
    assert_near(end(&levels), 1500.0);
}

#[test]
fn a_few_scattered_blips_are_not_the_meeting() {
    // Three notifications a minute apart, each under a second.
    let blips: Vec<Vec<f32>> = (0..3).flat_map(|_| [level(-30.0, 0.6), level(SILENCE, 60.0)]).collect();
    let levels = concat(&[speech(900.0), level(SILENCE, 1200.0), blips.concat(), level(SILENCE, 1200.0)]);
    assert_near(end(&levels), 900.0);
}

#[test]
fn the_meeting_exit_sound_right_after_the_last_words_is_part_of_the_meeting() {
    // The call tool's exit chime, 4 s after the last words.
    let levels = concat(&[speech(600.0), level(SILENCE, 4.0), level(-28.0, 0.8), level(SILENCE, 1800.0)]);
    assert_near(end(&levels), 604.8);
}

#[test]
fn activity_up_to_the_end_gives_no_proposal() {
    assert_eq!(end(&speech(3600.0)), None);
}

#[test]
fn a_trailing_silence_shorter_than_the_minimum_gives_no_proposal() {
    let min = EndDetection::default().min_silence;
    let levels = concat(&[speech(1200.0), level(SILENCE, min - 30.0)]);
    assert_eq!(end(&levels), None);
}

#[test]
fn a_trailing_silence_just_over_the_minimum_gives_a_proposal() {
    let min = EndDetection::default().min_silence;
    let levels = concat(&[speech(1200.0), level(SILENCE, min + 10.0)]);
    assert_near(end(&levels), 1200.0);
}

#[test]
fn no_levels_or_only_silence_gives_no_proposal() {
    assert_eq!(end(&[]), None);
    assert_eq!(end(&level(SILENCE, 3600.0)), None);
    // Blips alone are not a meeting either.
    assert_eq!(end(&concat(&[level(SILENCE, 600.0), level(-30.0, 1.0), level(SILENCE, 900.0)])), None);
}

#[test]
fn the_proposed_end_never_passes_the_recording() {
    // A margin wider than the silence that follows: clamped to the end of the levels.
    let params = EndDetection { min_silence: 60.0, margin: 120.0, ..EndDetection::default() };
    let levels = concat(&[speech(300.0), level(SILENCE, 90.0)]);
    assert_eq!(meeting_end(&levels, &[], WINDOW, &params), Some(390.0));
}

#[test]
fn the_threshold_separates_quiet_noise_from_activity() {
    // A noise floor just under the threshold for an hour after the meeting is silence.
    let params = EndDetection::default();
    let levels = concat(&[speech(1200.0), level(params.threshold - 3.0, 3600.0)]);
    assert_near(end(&levels), 1200.0);
}

// The cases of the first QA pass: a sound of a few seconds in the silence is not the meeting.

#[test]
fn a_3_s_notification_long_after_the_call_does_not_move_the_end() {
    // Speech to 180 s, a 3 s notification at 380 s, then 400 s of silence.
    let levels = concat(&[speech(180.0), level(SILENCE, 200.0), level(-30.0, 3.0), level(SILENCE, 400.0)]);
    assert_near(end(&levels), 180.0);
}

#[test]
fn a_3_s_notification_does_not_cut_the_silence_that_follows_the_call() {
    // The same with only 200 s of silence after the notification: the silence after the call,
    // notification aside, still lasts 403 s.
    let levels = concat(&[speech(180.0), level(SILENCE, 200.0), level(-30.0, 3.0), level(SILENCE, 200.0)]);
    assert_near(end(&levels), 180.0);
}

#[test]
fn two_short_sounds_close_together_are_not_the_meeting() {
    // Two 1.3 s sounds 4 s apart, 10 minutes after the call.
    let sounds = concat(&[level(-30.0, 1.3), level(SILENCE, 4.0), level(-30.0, 1.3)]);
    let levels = concat(&[speech(600.0), level(SILENCE, 600.0), sounds, level(SILENCE, 600.0)]);
    assert_near(end(&levels), 600.0);
}

#[test]
fn a_silent_mac_audio_with_one_system_sound_gives_no_proposal() {
    // An in-person meeting: the Mac audio only plays a 2.5 s system sound at the start. Proposing
    // an end at 0:07 would send the whole meeting to the Trash.
    let levels = concat(&[level(SILENCE, 2.0), level(-30.0, 2.5), level(SILENCE, 3600.0)]);
    assert_eq!(end(&levels), None);
}

#[test]
fn a_short_video_watched_after_the_call_is_not_the_meeting() {
    // A 20 s clip played half an hour after the call.
    let levels = concat(&[speech(1500.0), level(SILENCE, 1800.0), level(-28.0, 20.0), level(SILENCE, 1800.0)]);
    assert_near(end(&levels), 1500.0);
}

#[test]
fn a_long_pause_in_the_call_keeps_the_end_at_the_last_conversation() {
    // Two minutes of silence in the middle of the meeting (a screen share without words).
    let levels = concat(&[speech(900.0), level(SILENCE, 120.0), speech(600.0), level(SILENCE, 1800.0)]);
    assert_near(end(&levels), 1620.0);
}

#[test]
fn an_end_that_would_keep_less_than_a_minute_is_not_proposed() {
    // 40 s of conversation at the start, then silence: too little to be sure it was the meeting.
    let levels = concat(&[speech(40.0), level(SILENCE, 3600.0)]);
    assert_eq!(end(&levels), None);
}

// The cases of the second QA pass: a short burst right after the meeting is still the meeting.

#[test]
fn a_short_goodbye_after_a_stretch_where_only_the_user_speaks_belongs_to_the_meeting() {
    // 25 min of call, 90 s where only the user speaks (the Mac audio is quiet), then a 10 s
    // goodbye from the others.
    let levels = concat(&[speech(1500.0), level(SILENCE, 90.0), speech(10.0), level(SILENCE, 3600.0)]);
    assert_near(end(&levels), 1600.0);
}

#[test]
fn a_goodbye_three_minutes_after_the_others_last_spoke_belongs_to_the_meeting() {
    // 3 min where only the user speaks, then a 20 s goodbye.
    let levels = concat(&[speech(1500.0), level(SILENCE, 180.0), speech(20.0), level(SILENCE, 3600.0)]);
    assert_near(end(&levels), 1700.0);
}

#[test]
fn short_bursts_close_to_one_another_after_the_meeting_extend_it_link_by_link() {
    // A chime 60 s after the call, then a short exchange 100 s after the chime.
    let levels = concat(&[speech(1200.0), level(SILENCE, 60.0), level(-28.0, 1.0), level(SILENCE, 100.0), speech(8.0), level(SILENCE, 3600.0)]);
    assert_near(end(&levels), 1369.0);
}

/// A microphone track: the room's noise floor, around −62 dBFS.
const ROOM: f32 = -62.0;

/// `seconds` of the user speaking into the microphone (voice and short pauses, as [`speech`]).
fn voice(seconds: f64) -> Vec<f32> {
    speech(seconds).into_iter().map(|l| if l == SPEECH { -30.0 } else { ROOM }).collect()
}

/// `seconds` of the microphone while the user works alone after the meeting: the room's noise,
/// a key pressed now and then (one window), a short burst of typing every few minutes.
fn work_alone(seconds: f64) -> Vec<f32> {
    let n = (seconds / WINDOW).round() as usize;
    (0..n).map(|i| if i % 70 == 0 || (i % 3000 < 10 && i % 2 == 0) { -38.0 } else { ROOM + (i % 5) as f32 * 0.5 }).collect()
}

#[test]
fn an_in_person_meeting_with_a_clip_on_the_mac_is_not_cut_after_the_clip() {
    // 62 minutes in person: the Mac audio is silent but for a 2-minute clip at minute 10, the
    // microphone hears the meeting throughout.
    let mac_audio = concat(&[level(SILENCE, 600.0), level(-28.0, 120.0), level(SILENCE, 3000.0)]);
    let microphone = voice(3720.0);
    assert_eq!(end_with_microphone(&mac_audio, &microphone), None);
}

#[test]
fn a_user_still_talking_long_after_the_call_keeps_the_recording_whole() {
    // The call ends at 25 min, the user goes on talking for 10 minutes (in person, on the phone).
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    let microphone = concat(&[voice(1500.0), voice(600.0), level(ROOM, 3000.0)]);
    assert_eq!(end_with_microphone(&mac_audio, &microphone), None);
}

#[test]
fn a_microphone_with_only_the_room_and_a_few_keys_after_the_call_does_not_hold_the_end() {
    // The 24/11 case: the call ends at 25:13, then hours of solo work: the microphone only hears
    // the room and the keyboard.
    let mac_audio = concat(&[speech(1513.0), level(SILENCE, 2.0 * 3600.0)]);
    let microphone = concat(&[voice(1513.0), work_alone(2.0 * 3600.0)]);
    assert_near(end_with_microphone(&mac_audio, &microphone), 1513.0);
}

#[test]
fn a_few_words_said_after_the_call_do_not_hold_the_end() {
    // The user says a few words to someone in the room after the call: 15 s.
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    let microphone = concat(&[voice(1500.0), level(ROOM, 300.0), voice(15.0), level(ROOM, 3285.0)]);
    assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0);
}

// The cases of the fourth QA pass: the user's closing words, a wrap-up after a pause, and
// microphones as they are (loud typing, a quiet voice, an open space, a mic switched mid-way).

/// A deterministic pseudo-random sequence (xorshift), for fixtures that look like real levels.
struct Noise(u64);

impl Noise {
    /// A number in `0.0..1.0`.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    /// A number in `a..b`.
    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

/// `seconds` of a voice `rise` dB over a room at `room` (± 3 dB from word to word), with the
/// pauses and dips of speech: 1.5 s of voice, a fifth of its windows 8 dB lower (consonants,
/// a softer word), then 0.5 s of the room.
fn voice_over(room: f32, rise: f32, seconds: f64, seed: u64) -> Vec<f32> {
    let mut noise = Noise(seed | 1);
    let n = (seconds / WINDOW).round() as usize;
    (0..n)
        .map(|i| match i % 20 {
            15.. => room + noise.between(0.0, 2.0),
            _ if noise.next() < 0.2 => room + rise - 8.0 + noise.between(-3.0, 3.0),
            _ => room + rise + noise.between(-3.0, 3.0),
        })
        .collect()
}

/// `seconds` of the microphone during solo work, typing modelled sparse: the room at `room`
/// (± 1 dB), and runs of typing (5 to 20 s, a keystroke in about a third of the windows, each in
/// one window alone, at 20 to 30 dB over the room) between pauses of 2 to 30 s; and every 4
/// minutes a 3 s flurry of keys at a steady 25 dB over the room. Real keyboards are not that
/// sparse: a key's press and release, about 100 ms apart, fill two windows in a row
/// ([`typing_with_releases`]).
fn sparse_typing(room: f32, seconds: f64, seed: u64) -> Vec<f32> {
    let mut noise = Noise(seed | 1);
    let n = (seconds / WINDOW).round() as usize;
    let mut v = Vec::with_capacity(n);
    while v.len() < n {
        let run = (noise.between(5.0, 20.0) / WINDOW as f32) as usize;
        v.extend((0..run).map(|_| if noise.next() < 0.35 { room + noise.between(20.0, 30.0) } else { room + noise.between(0.0, 3.0) }));
        let pause = (noise.between(2.0, 30.0) / WINDOW as f32) as usize;
        v.extend((0..pause).map(|_| room + noise.between(-1.0, 1.0)));
    }
    v.truncate(n);
    let (period, flurry) = ((240.0 / WINDOW) as usize, (3.0 / WINDOW) as usize);
    for start in (period / 2..n).step_by(period) {
        for l in v.iter_mut().skip(start).take(flurry) {
            *l = room + 25.0;
        }
    }
    v
}

/// An open space: the room at −45 dBFS, colleagues talking a few metres away (bursts 4 to 7 dB
/// over it), and typing.
const OPEN_SPACE: f32 = -45.0;

fn open_space(seconds: f64, seed: u64) -> Vec<f32> {
    let mut noise = Noise(seed | 1);
    let mut v = sparse_typing(OPEN_SPACE, seconds, seed);
    let mut i = 0;
    while i < v.len() {
        let gap = (noise.between(5.0, 40.0) / WINDOW as f32) as usize;
        let talk = (noise.between(2.0, 8.0) / WINDOW as f32) as usize;
        for l in v.iter_mut().skip(i + gap).take(talk) {
            *l = l.max(OPEN_SPACE + noise.between(4.0, 7.0));
        }
        i += gap + talk;
    }
    v
}

/// An end is proposed after the call, which ends at `call_end` seconds, and at most the closing
/// reach later: typing as loud and dense as speech after the call (a flurry of keys) may be taken
/// for the user's closing words, which only keeps a little more.
fn assert_proposed_after(found: Option<f64>, call_end: f64) {
    let p = EndDetection::default();
    let found = found.unwrap_or_else(|| panic!("no end found, the call ends at {call_end} s"));
    assert!((call_end..=call_end + p.closing_reach + p.margin).contains(&found), "end found at {found} s, the call ends at {call_end} s");
}

/// The end is `None`, or keeps everything up to `kept` seconds: never a cut of meeting content.
fn assert_keeps(found: Option<f64>, kept: f64) {
    assert!(found.is_none_or(|e| e >= kept), "end proposed at {found:?} s, cutting what goes on to {kept} s");
}

#[test]
fn the_users_closing_words_after_the_others_last_word_are_kept() {
    // The others' last word at 1500 s, then the user speaks alone for 10 to 55 s.
    for talk in [10.0, 30.0, 55.0] {
        let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
        let microphone = concat(&[voice(1500.0), voice(talk), level(ROOM, 3600.0 - talk)]);
        assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0 + talk);
    }
}

#[test]
fn the_users_closing_words_after_a_short_pause_extend_the_end_link_by_link() {
    // A minute of silence after the call, then 20 s of the user, 40 s of silence, 15 s more.
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    let microphone = concat(&[voice(1500.0), level(ROOM, 60.0), voice(20.0), level(ROOM, 40.0), voice(15.0), level(ROOM, 3465.0)]);
    assert_near(end_with_microphone(&mac_audio, &microphone), 1635.0);
}

#[test]
fn hours_of_sparse_typing_after_the_call_do_not_hold_the_end() {
    // The 24/11 case: the call ends at 25:13, then two hours of typing, each key alone in its
    // window, and key flurries, at 20 to 30 dB over the room. Keys pressed and released in two
    // windows close to the voice are a known limit (see the test after the fixture below).
    let mac_audio = concat(&[speech(1513.0), level(SILENCE, 2.0 * 3600.0)]);
    for seed in [1, 3, 5, 7] {
        let microphone = concat(&[voice(1513.0), sparse_typing(ROOM, 2.0 * 3600.0, seed)]);
        assert_proposed_after(end_with_microphone(&mac_audio, &microphone), 1513.0);
    }
}

#[test]
fn in_an_open_space_the_colleagues_and_the_keyboard_do_not_hold_the_end() {
    // A room at −45 dBFS, the user's voice 20 dB over it during the call; after it, colleagues a
    // few metres away and typing.
    let mac_audio = concat(&[speech(1513.0), level(SILENCE, 2.0 * 3600.0)]);
    let microphone = concat(&[voice_over(OPEN_SPACE, 20.0, 1513.0, 4), open_space(2.0 * 3600.0, 5)]);
    assert_proposed_after(end_with_microphone(&mac_audio, &microphone), 1513.0);
}

#[test]
fn in_an_open_space_a_talk_after_the_call_is_not_cut() {
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    let microphone = concat(&[voice_over(OPEN_SPACE, 20.0, 1500.0, 6), voice_over(OPEN_SPACE, 18.0, 600.0, 7), open_space(3000.0, 8)]);
    assert_keeps(end_with_microphone(&mac_audio, &microphone), 2100.0);
}

#[test]
fn with_a_quiet_microphone_an_in_person_meeting_is_not_cut_after_a_clip() {
    // The voices only 12 to 18 dB over a noisy room; the Mac audio silent but for a 90 s clip at
    // 10 minutes.
    for rise in [12.0, 15.0, 18.0] {
        let mac_audio = concat(&[level(SILENCE, 600.0), level(-28.0, 90.0), level(SILENCE, 3000.0)]);
        let microphone = voice_over(-50.0, rise, 3690.0, 9);
        assert_keeps(end_with_microphone(&mac_audio, &microphone), 3690.0);
    }
}

#[test]
fn with_a_quiet_microphone_a_presentation_before_a_short_goodbye_is_not_cut() {
    // A 25-minute call, then the user presents alone for 10 minutes (the others silent), then a
    // 3 s goodbye from them.
    for rise in [12.0, 18.0] {
        let mac_audio = concat(&[speech(1500.0), level(SILENCE, 600.0), level(-30.0, 3.0), level(SILENCE, 3600.0)]);
        let microphone = concat(&[voice_over(-50.0, rise, 2100.0, 10), level(-50.0, 3603.0)]);
        assert_keeps(end_with_microphone(&mac_audio, &microphone), 2103.0);
    }
}

#[test]
fn with_a_quiet_microphone_a_talk_after_the_call_is_not_cut() {
    // The user goes on talking for 10 minutes after the call, 18 dB over the room.
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    let microphone = concat(&[voice_over(-50.0, 18.0, 1500.0, 11), voice_over(-50.0, 18.0, 600.0, 12), level(-50.0, 3000.0)]);
    assert_keeps(end_with_microphone(&mac_audio, &microphone), 2100.0);
}

#[test]
fn digital_silence_on_the_microphone_is_not_its_noise_floor() {
    // AirPods for the first 15 minutes of the call (the Mac's microphone track is digital
    // silence), then the built-in microphone: the room and the keyboard after the call.
    let mac_audio = concat(&[speech(1513.0), level(SILENCE, 2.0 * 3600.0)]);
    let microphone = concat(&[level(SILENCE, 900.0), voice(613.0), sparse_typing(ROOM, 2.0 * 3600.0, 13)]);
    assert_proposed_after(end_with_microphone(&mac_audio, &microphone), 1513.0);
    // With the microphone silent through the whole call, the room after it is no speech either.
    let microphone = concat(&[level(SILENCE, 1513.0), sparse_typing(ROOM, 2.0 * 3600.0, 14)]);
    assert_proposed_after(end_with_microphone(&mac_audio, &microphone), 1513.0);
}

#[test]
fn a_short_wrap_up_after_a_long_pause_belongs_to_the_meeting() {
    // A 20-minute call, a 5-minute pause, then 30 to 40 s of call.
    for wrap_up in [30.0, 35.0, 40.0] {
        let levels = concat(&[speech(1200.0), level(SILENCE, 300.0), speech(wrap_up), level(SILENCE, 3600.0)]);
        assert_near(end(&levels), 1500.0 + wrap_up);
    }
}

#[test]
fn a_ringtone_a_few_minutes_after_the_call_is_still_not_the_meeting() {
    // An 8 s ringtone, and a 10 s one, five to nine minutes after the call.
    for (after, ring) in [(300.0, 8.0), (540.0, 10.0)] {
        let levels = concat(&[speech(1200.0), level(SILENCE, after), level(-26.0, ring), level(SILENCE, 3600.0)]);
        assert_near(end(&levels), 1200.0);
    }
}

// The cases of the fifth QA pass: closing words as people say them (short sentences, a goodbye),
// a wrap-up where the user does most of the talking, a voice measured despite loud sounds.

/// `seconds` of the user speaking in short sentences, `rise` dB over a room at `room`: sentences
/// of 0.8 to 3 s (words of 0.2 to 0.6 s at the voice ± 3 dB, a fifth of their windows 8 dB lower,
/// with 0.1 to 0.3 s between words), between pauses of `pauses` seconds; it ends on a word.
fn sentences(room: f32, rise: f32, seconds: f64, pauses: (f32, f32), seed: u64) -> Vec<f32> {
    let mut noise = Noise(seed | 1);
    let n = (seconds / WINDOW).round() as usize;
    let quiet = |noise: &mut Noise| room + noise.between(0.0, 2.0);
    let mut v = Vec::with_capacity(n + 40);
    let mut last_word = 0;
    while v.len() < n {
        let sentence_end = v.len() + (noise.between(0.8, 3.0) / WINDOW as f32) as usize;
        while v.len() < sentence_end.min(n) {
            for _ in 0..(noise.between(0.2, 0.6) / WINDOW as f32).round() as usize {
                let dip = if noise.next() < 0.2 { 8.0 } else { 0.0 };
                v.push(room + rise - dip + noise.between(-3.0, 3.0));
            }
            last_word = v.len();
            for _ in 0..(noise.between(0.1, 0.3) / WINDOW as f32).round() as usize {
                v.push(quiet(&mut noise));
            }
        }
        for _ in 0..(noise.between(pauses.0, pauses.1) / WINDOW as f32).round() as usize {
            v.push(quiet(&mut noise));
        }
    }
    v.truncate(last_word.min(n));
    v
}

/// The seconds `levels` last.
fn seconds(levels: &[f32]) -> f64 {
    levels.len() as f64 * WINDOW
}

#[test]
fn closing_words_in_short_sentences_with_natural_pauses_are_kept() {
    // The others' last word at 1500 s, then the user speaks in short sentences, 1.4 to 1.8 s
    // apart (the VM case) or 1.2 to 2.5 s apart, for half a minute to a minute.
    for seed in 1..=9 {
        for (talk, pauses) in [(32.5, (1.4, 1.8)), (55.0, (1.2, 2.5))] {
            let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
            let closing = sentences(ROOM, 32.0, talk, pauses, seed);
            let microphone = concat(&[voice(1500.0), closing.clone(), level(ROOM, 3600.0)]);
            assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0 + seconds(&closing));
        }
    }
}

#[test]
fn closing_words_in_short_sentences_are_kept_with_a_quiet_microphone_and_in_an_open_space() {
    for seed in 1..=3 {
        // A voice 12 dB over a noisy room.
        let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
        let closing = sentences(-50.0, 12.0, 40.0, (1.2, 2.5), seed);
        let microphone = concat(&[voice_over(-50.0, 12.0, 1500.0, seed), closing.clone(), level(-50.0, 3600.0)]);
        assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0 + seconds(&closing));
        // An open space, colleagues and the keyboard after the closing words.
        let mac_audio = concat(&[speech(1500.0), level(SILENCE, 2.0 * 3600.0)]);
        let closing = sentences(OPEN_SPACE, 18.0, 40.0, (1.2, 2.5), seed);
        let microphone = concat(&[voice_over(OPEN_SPACE, 20.0, 1500.0, seed), closing.clone(), open_space(2.0 * 3600.0, seed + 10)]);
        assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0 + seconds(&closing));
    }
}

#[test]
fn a_short_goodbye_right_after_the_others_is_kept() {
    // « Merci, bonne journée » 8 s after the others' last word: one 3 s sentence.
    for seed in 1..=9 {
        let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
        let goodbye = sentences(ROOM, 32.0, 3.0, (0.3, 0.6), seed);
        let microphone = concat(&[voice(1500.0), level(ROOM, 8.0), goodbye.clone(), level(ROOM, 3600.0)]);
        assert_near(end_with_microphone(&mac_audio, &microphone), 1508.0 + seconds(&goodbye));
    }
}

/// When the last window of `levels` louder than `above` ends, in seconds from their start.
fn last_heard(levels: &[f32], above: f32) -> f64 {
    levels.iter().rposition(|&l| l > above).map_or(0.0, |i| (i + 1) as f64 * WINDOW)
}

#[test]
fn a_wrap_up_where_the_user_does_most_of_the_talking_belongs_to_the_meeting() {
    let others = |s: f64| level(SPEECH, s);
    // The user speaking for `s` seconds, the room after their last word.
    let user = |s: f64| {
        let mut v = sentences(ROOM, 32.0, s, (0.5, 1.5), 1);
        v.resize((s / WINDOW).round() as usize, ROOM);
        v
    };
    let cases = [
        // A 30 s wrap-up 5 minutes after the call, where the others say 11.6 s.
        (300.0, concat(&[others(5.8), level(SILENCE, 12.0), others(5.8), level(SILENCE, 6.4)]), concat(&[level(ROOM, 5.8), user(12.0), level(ROOM, 5.8), user(6.4)])),
        // 5 minutes after the call, the user speaks 40 s, then the others 8 s.
        (300.0, concat(&[level(SILENCE, 40.0), others(8.0)]), concat(&[user(40.0), level(ROOM, 8.0)])),
        // 3 minutes after the call, the others say 4 s, then the user speaks 80 s.
        (180.0, concat(&[others(4.0), level(SILENCE, 80.0)]), concat(&[level(ROOM, 4.0), user(80.0)])),
    ];
    for (pause, mac, mic) in cases {
        let mac_audio = concat(&[speech(1200.0), level(SILENCE, pause), mac.clone(), level(SILENCE, 3600.0)]);
        let microphone = concat(&[voice(1200.0), level(ROOM, pause), mic.clone(), level(ROOM, 3600.0)]);
        let last_sound = 1200.0 + pause + last_heard(&mac, SILENCE + 1.0).max(last_heard(&mic, ROOM + 5.0));
        assert_near(end_with_microphone(&mac_audio, &microphone), last_sound);
    }
}

#[test]
fn the_user_talking_alone_minutes_after_the_call_does_not_revive_it() {
    // A minute of the user, 5 minutes after the call, with nothing on the Mac audio: a phone
    // call, a word with someone in the room.
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    let microphone = concat(&[voice(1500.0), level(ROOM, 300.0), sentences(ROOM, 32.0, 60.0, (0.5, 1.5), 2), level(ROOM, 3600.0)]);
    assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0);
}

#[test]
fn loud_sounds_during_the_meeting_do_not_raise_the_voice_closing_words_are_measured_by() {
    // A tenth of the meeting's windows 12 dB over the user's voice (a door, a cup, a laugh close
    // to the microphone), then 40 s of closing words at the voice.
    let mut noise = Noise(21);
    let meeting: Vec<f32> = voice(1500.0).into_iter().map(|l| if noise.next() < 0.1 { -18.0 } else { l }).collect();
    let closing = sentences(ROOM, 32.0, 40.0, (1.2, 2.5), 22);
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    let microphone = concat(&[meeting, closing.clone(), level(ROOM, 3600.0)]);
    assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0 + seconds(&closing));
}

#[test]
fn closing_words_softer_than_the_meeting_voice_are_kept() {
    // The user leans back once the call is over: 8 to 10 dB under the voice of the meeting.
    for softer in [8.0, 10.0] {
        let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
        let closing = sentences(ROOM, 32.0 - softer, 40.0, (1.2, 2.5), 23);
        let microphone = concat(&[voice_over(ROOM, 32.0, 1500.0, 24), closing.clone(), level(ROOM, 3600.0)]);
        assert_near(end_with_microphone(&mac_audio, &microphone), 1500.0 + seconds(&closing));
    }
}

/// `seconds` of typing as real keyboards sound in 100 ms windows: each key's press and release
/// in two windows in a row, `rise` dB over the room at `room` (± 2 dB), about five keys a second
/// in runs of 5 to 20 s, between pauses of 2 to 30 s.
fn typing_with_releases(room: f32, rise: f32, seconds: f64, seed: u64) -> Vec<f32> {
    let mut noise = Noise(seed | 1);
    let n = (seconds / WINDOW).round() as usize;
    let mut v = Vec::with_capacity(n + 300);
    while v.len() < n {
        let run_end = v.len() + (noise.between(5.0, 20.0) / WINDOW as f32) as usize;
        while v.len() < run_end {
            v.push(room + rise + noise.between(-2.0, 2.0));
            v.push(room + rise + noise.between(-2.0, 2.0));
            for _ in 0..noise.between(0.0, 1.0).round() as usize {
                v.push(room + noise.between(0.0, 2.0));
            }
        }
        for _ in 0..(noise.between(2.0, 30.0) / WINDOW as f32) as usize {
            v.push(room + noise.between(-1.0, 1.0));
        }
    }
    v.truncate(n);
    v
}

#[test]
fn known_limit_typing_close_to_the_voice_withholds_the_proposal() {
    // Documents an accepted limit (ADR 0007), not a wish: QA measured real typing recordings
    // with the same 100 ms windows, where 56 to 99 % of the active windows sit in runs of two
    // (press and release) and typing phrases reach 48 to 85 % density, over the 35 % bar. The
    // 24/11 case with such typing 5 dB under the user's voice: the keys pass for speech, through
    // the closing words and the 90 s guard, and no end is proposed. Nothing is cut; the user
    // trims by hand. Follow-up (issue to open after #47): tell loud typing from speech.
    let mac_audio = concat(&[speech(1513.0), level(SILENCE, 2.0 * 3600.0)]);
    for seed in [1, 3, 5] {
        let microphone = concat(&[voice(1513.0), typing_with_releases(ROOM, 27.0, 2.0 * 3600.0, seed)]);
        assert_eq!(end_with_microphone(&mac_audio, &microphone), None, "seed {seed}");
    }
}

#[test]
fn the_end_found_says_when_the_others_fell_silent_and_until_when_the_user_concluded() {
    let params = EndDetection::default();
    let mac_audio = concat(&[speech(1500.0), level(SILENCE, 3600.0)]);
    // The others' last word ends at 1499.5 s; the user's closing words at 1529.5 s.
    let microphone = concat(&[voice(1500.0), voice(30.0), level(ROOM, 3570.0)]);
    let found = find_end(&mac_audio, &microphone, WINDOW, &params).expect("an end");
    assert!((found.others - 1499.5).abs() < 0.05, "{found:?}");
    assert!(found.closing.is_some_and(|c| (c - 1529.5).abs() < 0.05), "{found:?}");
    assert!((found.end - (1529.5 + params.margin)).abs() < 0.05, "{found:?}");
    // Without closing words, the others set the end.
    let found = find_end(&mac_audio, &concat(&[voice(1500.0), level(ROOM, 3600.0)]), WINDOW, &params).expect("an end");
    assert_eq!(found.closing, None);
    assert!((found.end - (found.others + params.margin)).abs() < 0.05, "{found:?}");
}

#[test]
fn a_long_ring_within_reach_only_moves_the_end_later() {
    // A FaceTime or phone ring of 25 s, five minutes after the call: taken for a wrap-up, it
    // keeps five more minutes; it never cuts the meeting.
    let levels = concat(&[speech(1200.0), level(SILENCE, 300.0), level(-26.0, 25.0), level(SILENCE, 3600.0)]);
    assert_near(end(&levels), 1525.0);
}

// --- The proposal before processing, and the trim ---------------------------------------------

use std::path::{Path, PathBuf};

use bench::Bench;
use greffier_core::adapters::{Adapters, MeetingLevels};
use greffier_core::fake::{FakeAudioLevels, FakeCapture, FakeTrash, FakeTrimmer};
use greffier_core::folder::{Import, mp4_creation_date, mp4_duration};
use greffier_core::trim::{TrimOrigin, TrimState};
use greffier_core::{Command, DateTime, Event, MeetingId, Reason, Rejection, Role, Settings, Stage, Status};

/// The capture runs 20 times faster than time: a 25-minute recording takes 75 s of bench time.
const SPEED: f64 = 20.0;

/// Mac-audio levels for a recording of `duration` seconds: conversation until `end`, then digital
/// silence.
fn call_ending_at(duration: f64, end: f64) -> MeetingLevels {
    let mut levels = speech(end.min(duration));
    levels.extend(level(SILENCE, (duration - end).max(0.0)));
    MeetingLevels { window: WINDOW, mac_audio: levels, microphone: Vec::new() }
}

/// The bench's adapters, the capture sped up, the Mac audio holding a call that ends at `end`
/// (the whole recording when `None`), analyzed in 1 s.
fn adapters_with_call(end: Option<f64>) -> Adapters {
    Adapters {
        capture: Box::new(FakeCapture::new(SPEED, 0.0)),
        audio_levels: Box::new(FakeAudioLevels::new(1.0, move |r| Ok(Some(call_ending_at(r.duration, end.unwrap_or(r.duration)))))),
        ..bench::adapters()
    }
}

/// Records `minutes` of meeting.
fn record_minutes(bench: &mut Bench, minutes: f64) -> MeetingId {
    bench.record(minutes * 60.0 / SPEED)
}

/// Lets the analysis run and returns the proposed end.
fn proposal(bench: &mut Bench, id: MeetingId) -> f64 {
    let events = bench.advance(1.5);
    let end = events.iter().find_map(|e| match e {
        Event::TrimProposed { meeting, end } if *meeting == id => Some(*end),
        _ => None,
    });
    let end = end.unwrap_or_else(|| panic!("no proposal: {events:?}"));
    assert!(matches!(bench.greffier.trim(id), Some(TrimState::Proposed { end: e, .. }) if e == end));
    end
}

fn recording_file(bench: &Bench, id: MeetingId) -> PathBuf {
    bench.greffier.recording_file(id).expect("a recording")
}

/// Accepts the trim and lets it run.
fn trim(bench: &mut Bench, id: MeetingId, start: f64, end: f64) -> Vec<Event> {
    bench.execute(Command::Trim { meeting: id, start, end });
    assert!(matches!(bench.greffier.trim(id), Some(TrimState::Trimming { .. })), "{:?}", bench.greffier.trim(id));
    bench.advance(1.5)
}

fn processing_events(events: &[Event]) -> Vec<&Event> {
    events.iter().filter(|e| matches!(e, Event::StageDone { .. } | Event::StageFailed { .. } | Event::SummaryReady { .. })).collect()
}

/// The files other than the recording left in the meeting's folder (a temporary trim copy would
/// show here).
fn stray_files(bench: &Bench, id: MeetingId) -> Vec<String> {
    let folder = bench.greffier.meeting_folder(id).expect("folder");
    let known: Vec<PathBuf> = Role::ALL.iter().map(|r| bench.greffier.folder().file(&bench.meeting(id).folder_name, *r)).collect();
    std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).filter(|p| !known.contains(p)).map(|p| p.display().to_string()).collect()
}

#[test]
fn a_long_recording_followed_by_silence_is_held_with_a_proposed_end() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let id = record_minutes(&mut bench, 40.0);
    assert_eq!(bench.greffier.trim(id), Some(TrimState::Analyzing));
    assert_eq!(bench.meeting(id).status, Status::ToProcess, "not queued while the end is looked for");
    assert!(bench.greffier.busy(), "the analysis needs time to move");

    let end = proposal(&mut bench, id);
    assert!((1500.0..1510.0).contains(&end), "{end}");
    let events = bench.advance(10.0);
    assert!(processing_events(&events).is_empty(), "{events:?}");
    assert_eq!(bench.meeting(id).status, Status::ToProcess, "not queued while the user decides");
}

#[test]
fn trimming_replaces_the_recording_and_sends_the_original_to_the_trash() {
    let trash = FakeTrash::new();
    let mut bench = Bench::with(Adapters { trash: Box::new(trash.clone()), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    let file = recording_file(&bench, id);
    let original = std::fs::read(&file).unwrap();

    let events = trim(&mut bench, id, 0.0, end);

    assert!(events.contains(&Event::Trimmed(id)), "{events:?}");
    assert_eq!(trashed_names(&trash), [file_name(&file)], "the untrimmed original goes to the Trash, under its name");
    assert_eq!(std::fs::read(trash.folder().join(file.file_name().unwrap())).unwrap(), original, "untouched");
    assert_eq!(recording_file(&bench, id), file, "the trimmed recording takes its place");
    assert_eq!(mp4_duration(&file), Some(end));
    assert_eq!(bench.meeting(id).duration, end);
    assert_eq!(bench.greffier.trim(id), None);
    assert!(stray_files(&bench, id).is_empty(), "{:?}", stray_files(&bench, id));
    // The sheet says the new duration, read back at the next launch.
    let name = bench.meeting(id).folder_name.clone();
    bench.reopen();
    assert_eq!(bench.named_meeting(&name).duration, end);
}

#[test]
fn a_trimmed_recording_is_processed_as_it_would_have_been() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    trim(&mut bench, id, 0.0, end);
    assert_eq!(bench.advance_until(id, |s| *s == Status::Done), [Stage::Transcription, Stage::Review, Stage::Summary]);
}

#[test]
fn declining_the_proposal_keeps_the_whole_recording_and_processes_it() {
    let trash = FakeTrash::new();
    let mut bench = Bench::with(Adapters { trash: Box::new(trash.clone()), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    proposal(&mut bench, id);
    let duration = bench.meeting(id).duration;

    bench.execute(Command::DeclineTrim(id));

    assert_eq!(bench.greffier.trim(id), None);
    assert_eq!(bench.meeting(id).duration, duration);
    assert!(trash.trashed().is_empty());
    assert_eq!(bench.meeting(id).status, Status::Pending(Stage::Transcription));
}

#[test]
fn without_processing_on_stop_the_settled_meeting_waits_for_its_process_button() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    bench.execute(Command::ChangeSettings(Settings { process_on_stop: false, ..Settings::default() }));
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    trim(&mut bench, id, 0.0, end);
    bench.advance(5.0);
    assert_eq!(bench.meeting(id).status, Status::ToProcess);
}

#[test]
fn a_recording_active_to_the_end_gets_no_proposal_and_is_queued_after_the_analysis() {
    let mut bench = Bench::with(adapters_with_call(None));
    let id = record_minutes(&mut bench, 40.0);
    let events = bench.advance(1.5);
    assert!(!events.iter().any(|e| matches!(e, Event::TrimProposed { .. })), "{events:?}");
    assert!(events.contains(&Event::NoEndFound(id)), "the UI learns at once that the search is over: {events:?}");
    assert_eq!(bench.greffier.trim(id), None);
    assert!(bench.meeting(id).status.in_queue(), "{:?}", bench.meeting(id).status);
}

#[test]
fn a_medium_without_a_mac_audio_track_gets_no_proposal() {
    let mut bench = Bench::with(Adapters { capture: Box::new(FakeCapture::new(SPEED, 0.0)), audio_levels: Box::new(FakeAudioLevels::new(1.0, |_| Ok(None))), ..bench::adapters() });
    let id = record_minutes(&mut bench, 40.0);
    let events = bench.advance(1.5);
    assert!(events.contains(&Event::NoEndFound(id)), "{events:?}");
    assert_eq!(bench.greffier.trim(id), None);
    assert!(bench.meeting(id).status.in_queue());
}

#[test]
fn an_analysis_that_fails_lets_the_meeting_go_on() {
    let mut bench = Bench::with(Adapters { capture: Box::new(FakeCapture::new(SPEED, 0.0)), audio_levels: Box::new(FakeAudioLevels::new(1.0, |_| Err("illisible".into()))), ..bench::adapters() });
    let id = record_minutes(&mut bench, 40.0);
    let events = bench.advance(1.5);
    assert!(events.contains(&Event::EndSearchFailed { meeting: id, message: "illisible".into() }), "the user is told why: {events:?}");
    assert_eq!(bench.greffier.trim(id), None);
    assert!(bench.meeting(id).status.in_queue());
}

#[test]
fn a_recording_too_short_to_hold_a_long_silence_is_not_analyzed() {
    let mut bench = Bench::with(adapters_with_call(Some(60.0)));
    let id = record_minutes(&mut bench, 5.0);
    assert_eq!(bench.greffier.trim(id), None);
    assert_eq!(bench.meeting(id).status, Status::Pending(Stage::Transcription));
}

#[test]
fn a_recording_without_the_mac_audio_source_is_not_analyzed() {
    let mut bench = Bench::with(adapters_with_call(Some(600.0)));
    bench.execute(Command::ChangeSettings(Settings { sources: greffier_core::adapters::Sources { mac_audio: false, ..Default::default() }, ..Settings::default() }));
    let id = record_minutes(&mut bench, 40.0);
    assert_eq!(bench.greffier.trim(id), None);
    assert_eq!(bench.meeting(id).status, Status::Pending(Stage::Transcription));
}

#[test]
fn markers_follow_the_trimmed_recording() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    bench.execute(Command::StartRecording);
    for minute in [1.0, 10.0, 30.0] {
        let now = bench.greffier.recording().unwrap().duration;
        bench.advance((minute * 60.0 - now) / SPEED);
        bench.execute(Command::AddMarker);
    }
    bench.advance(10.0 * 60.0 / SPEED);
    let id = bench.finish_recording();
    let markers = |bench: &Bench| bench.meeting(id).markers.iter().map(|m| (m.instant.round(), m.label.clone())).collect::<Vec<_>>();
    assert_eq!(markers(&bench).len(), 3);
    proposal(&mut bench, id);

    // The start trimmed too: what is kept starts at 2 min.
    trim(&mut bench, id, 120.0, 1500.0);

    assert_eq!(bench.meeting(id).duration, 1380.0);
    // The marker at 1 min is before the new start, the one at 30 min after the new end.
    assert_eq!(markers(&bench), [(480.0, "Repère 2".to_string())]);
    let name = bench.meeting(id).folder_name.clone();
    bench.reopen();
    assert_eq!(bench.named_meeting(&name).markers.len(), 1);
}

#[test]
fn a_failed_trim_leaves_the_original_in_place_and_the_proposal_open() {
    let trash = FakeTrash::new();
    let mut bench = Bench::with(Adapters { trash: Box::new(trash.clone()), trimmer: Box::new(FakeTrimmer::new(1.0).failing("export impossible")), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    let file = recording_file(&bench, id);
    let original = std::fs::read(&file).unwrap();

    let events = trim(&mut bench, id, 0.0, end);

    assert!(events.iter().any(|e| matches!(e, Event::TrimFailed { meeting, .. } if *meeting == id)), "{events:?}");
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert!(trash.trashed().is_empty());
    assert!(matches!(bench.greffier.trim(id), Some(TrimState::Proposed { end: e, .. }) if e == end), "the user can try again or decline");
    assert_eq!(bench.meeting(id).status, Status::ToProcess);
    assert!(stray_files(&bench, id).is_empty(), "{:?}", stray_files(&bench, id));
}

#[test]
fn a_trimmed_file_of_the_wrong_length_is_discarded() {
    let trash = FakeTrash::new();
    let mut bench = Bench::with(Adapters { trash: Box::new(trash.clone()), trimmer: Box::new(FakeTrimmer::new(1.0).wrong_length()), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    let file = recording_file(&bench, id);
    let original = std::fs::read(&file).unwrap();

    let events = trim(&mut bench, id, 0.0, end);

    assert!(events.iter().any(|e| matches!(e, Event::TrimFailed { .. })), "{events:?}");
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert!(trash.trashed().is_empty());
    assert!(stray_files(&bench, id).is_empty(), "{:?}", stray_files(&bench, id));
}

#[test]
fn a_trash_that_refuses_the_original_leaves_it_in_place() {
    let mut bench = Bench::with(Adapters { trash: Box::new(FakeTrash::new().broken("corbeille pleine")), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    let file = recording_file(&bench, id);
    let original = std::fs::read(&file).unwrap();

    let events = trim(&mut bench, id, 0.0, end);

    assert!(events.iter().any(|e| matches!(e, Event::TrimFailed { .. })), "{events:?}");
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert!(stray_files(&bench, id).is_empty(), "{:?}", stray_files(&bench, id));
}

#[test]
fn processing_waits_for_the_trim_decision() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let id = record_minutes(&mut bench, 40.0);
    let refused = bench.greffier.execute(Command::Process(id)).unwrap_err();
    assert_eq!(refused, Rejection::Impossible(Reason::EndBeingSought));
    // The card's button reads « Ignorer », « Ignorer et traiter tout » or « Annuler ».
    assert_eq!(refused.to_string(), "Greffier cherche encore la fin de la réunion : attends sa proposition, ou arrête la recherche dans sa fenêtre");
    assert_eq!(refused.english(), "Greffier is still looking for the meeting's end: processing waits for its proposal, or for the user to stop the search in Greffier's window");
    proposal(&mut bench, id);
    let refused = bench.greffier.execute(Command::Process(id)).unwrap_err();
    assert_eq!(refused, Rejection::Impossible(Reason::EndToConfirm));
    // The command line says it in English: the decision is the user's, in Greffier's window.
    // Neither names a button: the card's read « Garder tout », « Garder tout et traiter » or
    // « Annuler », depending on where the trim comes from.
    assert_eq!(refused.to_string(), "la fin de la réunion est à confirmer avant le traitement : recadre l'enregistrement, ou garde-le entier");
    assert_eq!(refused.english(), "Greffier proposes an end for this meeting's recording: the user trims it or keeps it whole in Greffier's window before processing");
    assert_eq!(bench.greffier.execute(Command::Redo { meeting: id, stage: Stage::Transcription }).unwrap_err(), Rejection::Impossible(Reason::EndToConfirm));
    assert_eq!(bench.meeting(id).status, Status::ToProcess);
}

#[test]
fn declining_during_the_analysis_stops_it_and_lets_the_meeting_go_on() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let id = record_minutes(&mut bench, 40.0);
    bench.execute(Command::DeclineTrim(id));
    let events = bench.advance(2.0);
    assert!(!events.iter().any(|e| matches!(e, Event::TrimProposed { .. })), "{events:?}");
    assert_eq!(bench.greffier.trim(id), None);
    assert!(bench.meeting(id).status.in_queue());
}

#[test]
fn the_range_must_fall_within_the_recording() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let id = record_minutes(&mut bench, 40.0);
    proposal(&mut bench, id);
    for (start, end) in [(-1.0, 600.0), (600.0, 600.0), (700.0, 600.0), (0.0, 0.5)] {
        let r = bench.greffier.execute(Command::Trim { meeting: id, start, end });
        assert_eq!(r, Err(Rejection::Impossible(Reason::OutsideRecording)), "{start}..{end}");
    }
}

#[test]
fn keeping_the_whole_recording_as_the_range_is_a_decline() {
    let trash = FakeTrash::new();
    let mut bench = Bench::with(Adapters { trash: Box::new(trash.clone()), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    proposal(&mut bench, id);
    let duration = bench.meeting(id).duration;
    bench.execute(Command::Trim { meeting: id, start: 0.0, end: duration });
    assert_eq!(bench.greffier.trim(id), None);
    assert!(trash.trashed().is_empty());
    assert!(bench.meeting(id).status.in_queue());
}

#[test]
fn the_trim_is_unavailable_once_a_stage_is_done() {
    let mut bench = Bench::new();
    let id = bench.meeting_to_process();
    bench.execute(Command::Process(id));
    bench.advance_until(id, |s| *s == Status::Done);
    let r = bench.greffier.execute(Command::Trim { meeting: id, start: 0.0, end: 2.0 }).unwrap_err();
    assert_eq!(r, Rejection::Impossible(Reason::AlreadyTranscribed));
    assert_eq!(r.english(), "the meeting already has a transcription: it can no longer be trimmed");
}

#[test]
fn deleting_a_meeting_with_a_pending_trim_forgets_the_trim() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let id = record_minutes(&mut bench, 40.0);
    bench.execute(Command::Delete(id));
    bench.advance(2.0);
    assert_eq!(bench.greffier.trim(id), None);
    assert!(!bench.greffier.busy());
}

/// Files outside the meetings folder, as on the desktop.
fn outside(bench: &Bench) -> PathBuf {
    let d = bench.folder.with_extension("outside");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn import(bench: &mut Bench, media: &Path) -> MeetingId {
    let import = Import { recording: media.to_path_buf(), transcription: None, summary: None, start: DateTime::new(2026, 11, 24, 13, 48), title: "Point client".into(), find_end: true };
    bench
        .execute(Command::Import(import))
        .iter()
        .find_map(|e| match e {
            Event::MeetingImported(id) => Some(*id),
            _ => None,
        })
        .expect("imported")
}

#[test]
fn an_import_told_not_to_look_for_the_end_is_left_to_process() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let recorded = record_minutes(&mut bench, 40.0);
    bench.execute(Command::DeclineTrim(recorded));
    let desktop = outside(&bench);
    let media = desktop.join("réunion.mp4");
    std::fs::copy(recording_file(&bench, recorded), &media).unwrap();
    let import = Import { find_end: false, ..Import::new(media, DateTime::new(2026, 11, 24, 13, 48), "Point client") };
    let id = bench.execute(Command::Import(import)).iter().find_map(|e| if let Event::MeetingImported(id) = e { Some(*id) } else { None }).expect("imported");
    assert_eq!(bench.greffier.trim(id), None, "no search for the end");
    assert_eq!(bench.meeting(id).status, Status::ToProcess);
    let _ = std::fs::remove_dir_all(desktop);
}

#[test]
fn an_imported_long_recording_gets_a_proposal_and_its_trim_leaves_the_users_original_alone() {
    let trash = FakeTrash::new();
    let mut bench = Bench::with(Adapters { trash: Box::new(trash.clone()), ..adapters_with_call(Some(1500.0)) });
    // A 40-minute Greffier recording from elsewhere, on the desktop.
    let recorded = record_minutes(&mut bench, 40.0);
    bench.execute(Command::DeclineTrim(recorded));
    let desktop = outside(&bench);
    let media = desktop.join("réunion.mp4");
    std::fs::copy(recording_file(&bench, recorded), &media).unwrap();
    let before = std::fs::read(&media).unwrap();

    let id = import(&mut bench, &media);
    assert_eq!(bench.greffier.trim(id), Some(TrimState::Analyzing));
    let end = proposal(&mut bench, id);
    let copy = recording_file(&bench, id);
    trim(&mut bench, id, 0.0, end);

    assert_eq!(trashed_names(&trash), [file_name(&copy)], "the meeting's copy goes to the Trash");
    assert_eq!(std::fs::read(&media).unwrap(), before, "the user's original does not move");
    assert_eq!(bench.meeting(id).duration, end);
    // An import is processed when the user says so.
    assert_eq!(bench.meeting(id).status, Status::ToProcess);
    let _ = std::fs::remove_dir_all(desktop);
}

#[test]
fn the_trimmed_recording_keeps_its_creation_date() {
    let mut bench = Bench::new();
    // A Greffier recording (video and three audio tracks) cut short, which states its creation date.
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mp4/avassetwriter-cut.mp4");
    let date = mp4_creation_date(&fixture).expect("the fixture states its creation date");
    let desktop = outside(&bench);
    let media = desktop.join("réunion.mp4");
    std::fs::copy(&fixture, &media).unwrap();
    let id = import(&mut bench, &media);
    assert_eq!(bench.greffier.trim(id), None, "too short to look for its end");

    // Trimmed by hand.
    trim(&mut bench, id, 0.0, 3.0);

    let file = recording_file(&bench, id);
    assert_eq!(mp4_duration(&file), Some(3.0));
    assert_eq!(mp4_creation_date(&file), Some(date));
    let _ = std::fs::remove_dir_all(desktop);
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

fn trashed_names(trash: &FakeTrash) -> Vec<String> {
    trash.trashed().iter().map(|p| file_name(p)).collect()
}

// --- Looking for the end again, by hand ---------------------------------------------------------

/// A 40-minute recording not processed yet whose proposal was lost (the app quit), its call
/// ending at `end`.
fn unprocessed_recording(end: Option<f64>) -> (Bench, MeetingId) {
    let mut bench = Bench::with(adapters_with_call(end));
    bench.execute(Command::ChangeSettings(Settings { process_on_stop: false, ..Settings::default() }));
    let id = record_minutes(&mut bench, 40.0);
    let name = bench.meeting(id).folder_name.clone();
    // The app quits with the search running: at the next launch, nothing is pending.
    bench.reopen_with(adapters_with_call(end));
    let id = bench.named_meeting(&name).id;
    assert_eq!(bench.greffier.trim(id), None, "the proposal does not survive a restart");
    (bench, id)
}

#[test]
fn the_end_can_be_looked_for_again_on_a_meeting_not_processed_yet() {
    let (mut bench, id) = unprocessed_recording(Some(1500.0));
    bench.execute(Command::FindEnd(id));
    assert_eq!(bench.greffier.trim(id), Some(TrimState::Analyzing));
    assert!(!bench.greffier.trim_then_processes(id), "asked by hand: processing stays the user's");
    assert_eq!(bench.greffier.trim_origin(id), Some(TrimOrigin::Asked));
    let end = proposal(&mut bench, id);
    trim(&mut bench, id, 0.0, end);
    assert_eq!(bench.meeting(id).duration, end);
    assert_eq!(bench.meeting(id).status, Status::ToProcess);
}

#[test]
fn when_no_end_is_found_on_request_the_user_places_it_by_hand() {
    let (mut bench, id) = unprocessed_recording(None);
    bench.execute(Command::FindEnd(id));
    let events = bench.advance(1.5);
    assert!(events.contains(&Event::NoEndFound(id)), "{events:?}");
    assert_eq!(bench.greffier.trim(id), Some(TrimState::NotFound), "the user can still place the end");
    assert!(matches!(bench.greffier.execute(Command::Process(id)), Err(Rejection::Impossible(_))));

    trim(&mut bench, id, 0.0, 600.0);
    assert_eq!(bench.meeting(id).duration, 600.0);
    assert_eq!(bench.greffier.trim(id), None);
}

#[test]
fn a_failed_search_on_request_also_lets_the_user_place_the_end() {
    let mut bench = Bench::with(Adapters { capture: Box::new(FakeCapture::new(SPEED, 0.0)), audio_levels: Box::new(FakeAudioLevels::new(1.0, |_| Err("illisible".into()))), ..bench::adapters() });
    bench.execute(Command::ChangeSettings(Settings { process_on_stop: false, ..Settings::default() }));
    let id = record_minutes(&mut bench, 40.0);
    bench.advance(1.5);
    bench.execute(Command::FindEnd(id));
    let events = bench.advance(1.5);
    assert!(events.iter().any(|e| matches!(e, Event::EndSearchFailed { .. })), "{events:?}");
    assert_eq!(bench.greffier.trim(id), Some(TrimState::NotFound));
}

#[test]
fn cancelling_a_trim_asked_by_hand_leaves_the_meeting_to_process() {
    let (mut bench, id) = unprocessed_recording(None);
    bench.execute(Command::FindEnd(id));
    bench.advance(1.5);
    bench.execute(Command::DeclineTrim(id));
    assert_eq!(bench.greffier.trim(id), None);
    bench.advance(2.0);
    assert_eq!(bench.meeting(id).status, Status::ToProcess);
}

#[test]
fn the_end_is_looked_for_on_request_even_in_a_short_recording() {
    let mut bench = Bench::with(adapters_with_call(Some(60.0)));
    bench.execute(Command::ChangeSettings(Settings { process_on_stop: false, ..Settings::default() }));
    let id = record_minutes(&mut bench, 4.0);
    assert_eq!(bench.greffier.trim(id), None, "not looked for at stop");
    bench.execute(Command::FindEnd(id));
    bench.advance(1.5);
    // Too short to hold a long silence: the user places the end.
    assert_eq!(bench.greffier.trim(id), Some(TrimState::NotFound));
}

#[test]
fn looking_for_the_end_is_refused_once_processing_has_started_or_a_stage_is_done() {
    let mut bench = Bench::new();
    let id = bench.meeting_to_process();
    bench.execute(Command::Process(id));
    assert_eq!(bench.greffier.execute(Command::FindEnd(id)), Err(Rejection::Impossible(Reason::BeingProcessed)), "queued");
    bench.advance_until(id, |s| *s == Status::Done);
    assert_eq!(bench.greffier.execute(Command::FindEnd(id)), Err(Rejection::Impossible(Reason::AlreadyTranscribed)), "processed");
}

#[test]
fn the_search_reports_its_progress_and_says_whether_processing_follows() {
    let mut bench = Bench::with(Adapters { audio_levels: Box::new(FakeAudioLevels::new(2.0, |r| Ok(Some(call_ending_at(r.duration, 1500.0))))), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    assert!(bench.greffier.trim_then_processes(id), "stopped with processing on stop");
    bench.advance(1.0);
    let progress = bench.greffier.trim_progress(id).expect("a progress");
    assert!((0.3..0.7).contains(&progress), "{progress}");
}

// --- A safe swap, and what an interrupted trim leaves ---------------------------------------------

/// The staging folder of a meeting's trim, where the trimmed copy is written and the original
/// waits during the swap.
fn staging(bench: &Bench, id: MeetingId) -> PathBuf {
    bench.greffier.meeting_folder(id).unwrap().join(greffier_core::trim::STAGING_FOLDER)
}

#[test]
fn a_read_only_meeting_folder_refuses_the_trim_and_keeps_the_original() {
    use std::os::unix::fs::PermissionsExt;
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    let file = recording_file(&bench, id);
    let original = std::fs::read(&file).unwrap();
    let folder = bench.greffier.meeting_folder(id).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();

    let refused = bench.greffier.execute(Command::Trim { meeting: id, start: 0.0, end });
    let events = bench.advance(1.5);

    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(refused.is_err() || events.iter().any(|e| matches!(e, Event::TrimFailed { .. })), "{refused:?} {events:?}");
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert!(stray_files(&bench, id).is_empty(), "{:?}", stray_files(&bench, id));
}

#[test]
fn a_trimmed_copy_left_by_an_interrupted_trim_is_removed_at_the_next_launch() {
    let (bench, id) = unprocessed_recording(None);
    let file = recording_file(&bench, id);
    let original = std::fs::read(&file).unwrap();
    let staging = staging(&bench, id);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("recadrage.mp4"), b"half an export").unwrap();
    let name = bench.meeting(id).folder_name.clone();

    let mut bench = bench;
    bench.reopen();

    assert!(!staging.exists(), "the leftover is gone");
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert_eq!(bench.greffier.recording_file(bench.named_meeting(&name).id), Some(file));
}

#[test]
fn an_original_set_aside_by_an_interrupted_swap_is_put_back_at_the_next_launch() {
    let (bench, id) = unprocessed_recording(None);
    let file = recording_file(&bench, id);
    let original = std::fs::read(&file).unwrap();
    let duration = bench.meeting(id).duration;
    let staging = staging(&bench, id);
    let name = bench.meeting(id).folder_name.clone();
    // The app stopped dead in the middle of the swap: the original set aside, the trimmed copy
    // already in its place.
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::rename(&file, staging.join(file.file_name().unwrap())).unwrap();
    std::fs::write(&file, b"trimmed copy").unwrap();

    let mut bench = bench;
    bench.reopen();

    assert_eq!(std::fs::read(&file).unwrap(), original, "the original, which the sheet describes, is back");
    assert!(!staging.exists());
    assert_eq!(bench.named_meeting(&name).duration, duration);

    // The same with the trimmed copy not yet in place: the meeting gets its recording back.
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::rename(&file, staging.join(file.file_name().unwrap())).unwrap();
    bench.reopen();
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert!(!staging.exists());
}

#[test]
fn a_core_opened_to_read_leaves_a_trim_under_way_alone() {
    // The command line's search opens the folder while the app may be trimming: the original set
    // aside, the copy in place. Only the app's launch puts things back.
    let (bench, id) = unprocessed_recording(None);
    let file = recording_file(&bench, id);
    let staging = staging(&bench, id);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::rename(&file, staging.join(file.file_name().unwrap())).unwrap();
    std::fs::write(&file, b"trimmed copy").unwrap();
    let sheets = |bench: &Bench| std::fs::read_dir(bench.folder.join(&bench.meeting(id).folder_name)).unwrap().flatten().map(|e| (e.file_name(), std::fs::read(e.path()).ok())).collect::<Vec<_>>();
    let before = sheets(&bench);

    let _reader = greffier_core::Greffier::open(&bench.folder, bench::adapters());

    assert!(staging.join(file.file_name().unwrap()).exists(), "the original stays set aside");
    assert_eq!(std::fs::read(&file).unwrap(), b"trimmed copy");
    assert_eq!(sheets(&bench), before, "nothing written");
    let _ = std::fs::remove_dir_all(staging);
}

#[test]
fn the_staging_folder_is_never_taken_for_the_recording() {
    let (mut bench, id) = unprocessed_recording(None);
    let file = recording_file(&bench, id);
    let staging = staging(&bench, id);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("recadrage.mp4"), b"half an export").unwrap();
    // Seen by the folder's watch while a trim runs: nothing changed for the meeting.
    let events = bench.greffier.rescan_folder();
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(bench.greffier.recording_file(id), Some(file));
    let _ = std::fs::remove_dir_all(staging);
}

// --- Round 3: where a trim comes from, its progress, a crash before the sheet, a deletion ------

#[test]
fn a_pending_trim_says_where_it_comes_from() {
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    bench.execute(Command::ChangeSettings(Settings { process_on_stop: false, ..Settings::default() }));
    let id = record_minutes(&mut bench, 40.0);
    assert_eq!(bench.greffier.trim_origin(id), Some(TrimOrigin::Stopped));
    assert!(!bench.greffier.trim_then_processes(id), "processing on stop is off");
    bench.execute(Command::DeclineTrim(id));
    let desktop = outside(&bench);
    let media = desktop.join("réunion.mp4");
    std::fs::copy(recording_file(&bench, id), &media).unwrap();
    let imported = import(&mut bench, &media);
    assert_eq!(bench.greffier.trim_origin(imported), Some(TrimOrigin::Imported));
    assert_eq!(bench.greffier.trim_origin(id), None);
    let _ = std::fs::remove_dir_all(desktop);
}

#[test]
fn the_trimmed_copy_being_written_reports_its_progress() {
    let mut bench = Bench::with(Adapters { trimmer: Box::new(FakeTrimmer::new(2.0)), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    bench.execute(Command::Trim { meeting: id, start: 0.0, end });
    bench.advance(1.0);
    let progress = bench.greffier.trim_progress(id).expect("a progress while trimming");
    assert!((0.3..0.7).contains(&progress), "{progress}");
}

#[test]
fn a_crash_after_the_swap_but_before_the_sheet_leaves_a_sheet_that_matches_the_recording() {
    // A 5-minute recording stands for the trimmed copy of a 40-minute one.
    let mut bench = Bench::with(adapters_with_call(Some(1500.0)));
    bench.execute(Command::ChangeSettings(Settings { process_on_stop: false, ..Settings::default() }));
    let short = record_minutes(&mut bench, 5.0);
    let long = record_minutes(&mut bench, 40.0);
    bench.execute(Command::DeclineTrim(long));
    let (short_file, long_file) = (recording_file(&bench, short), recording_file(&bench, long));
    let short_duration = bench.meeting(short).duration;
    let name = bench.meeting(long).folder_name.clone();
    let sheet = bench.greffier.folder().file(&name, Role::Sheet);
    // The app stopped dead after the original went to the Trash and the copy took its place, before
    // the sheet was written: the staging folder is still there, empty.
    std::fs::copy(&short_file, &long_file).unwrap();
    std::fs::create_dir_all(staging(&bench, long)).unwrap();

    bench.reopen();

    assert!(!staging(&bench, bench.named_meeting(&name).id).exists());
    let reread = bench.named_meeting(&name);
    assert!((reread.duration - short_duration).abs() < 0.05, "the meeting says {} s, its recording {short_duration} s", reread.duration);
    let id = reread.id;
    bench.reopen();
    assert!((bench.named_meeting(&name).duration - short_duration).abs() < 0.05, "the sheet was fixed: {}", bench.read(&sheet));
    let _ = id;
}

#[test]
fn deleting_a_meeting_during_its_trim_stops_the_trim_before_the_folder_goes() {
    let trash = FakeTrash::new();
    let mut bench = Bench::with(Adapters { trash: Box::new(trash.clone()), trimmer: Box::new(FakeTrimmer::new(5.0)), ..adapters_with_call(Some(1500.0)) });
    let id = record_minutes(&mut bench, 40.0);
    let end = proposal(&mut bench, id);
    let name = bench.meeting(id).folder_name.clone();
    bench.execute(Command::Trim { meeting: id, start: 0.0, end });
    bench.advance(0.5);
    assert!(staging(&bench, id).join("recadrage.mp4").exists(), "the copy is being written");

    bench.execute(Command::Delete(id));

    let trashed = trash.folder().join(&name);
    assert!(trashed.is_dir());
    assert!(!trashed.join(greffier_core::trim::STAGING_FOLDER).exists(), "the trim was stopped and its copy removed before the folder went");
    bench.advance(6.0);
    assert!(!bench.greffier.busy());
}
