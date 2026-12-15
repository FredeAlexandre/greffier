//! Trimming a media before processing: while the core looks for the meeting's end, then
//! proposes it, the recording's page shows it in place of the processing card, and the timeline
//! shows the end as a handle (the part after it shaded), which the user drags to adjust before
//! « Recadrer ». « Recadrer… » on a recording not processed yet looks for the end again; when none
//! is found, the user places it by hand.

use rune::{El, Phase, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Progress, Spinner};

use greffier_core::trim::{MIN_KEPT, TrimOrigin, TrimState};
use greffier_core::{Command, Recording, RecordingId, Role, Status};

use crate::ui::{self, card, glyph, heading, muted};
use crate::{App, Toast};

impl App {
    /// The end the recording's media would be trimmed at: the proposed one (the media's
    /// end when none was found), or where the user moved it; during the trim, the one chosen.
    /// `None` without an end to show.
    pub fn trim_end(&self, id: RecordingId) -> Option<f64> {
        let moved = self.moved_trim_ends.get(&id).copied();
        match self.core.trim(id)? {
            TrimState::Analyzing => None,
            TrimState::Proposed { end, .. } => Some(moved.unwrap_or(end)),
            TrimState::NotFound => Some(moved.unwrap_or(self.core.recording(id)?.duration)),
            TrimState::Trimming { end, .. } => Some(end),
        }
    }

    /// Moves the end to trim at (dragging the timeline's handle), within the media.
    pub fn move_trim_end(&mut self, id: RecordingId, t: f64) {
        let Some(m) = self.core.recording(id) else { return };
        self.moved_trim_ends.insert(id, t.clamp(MIN_KEPT, m.duration));
    }

    /// « Recadrer »: trims the media at the end shown. The end moved stays until the trim
    /// succeeds: if it fails, the handle stays where the user put it.
    pub fn accept_trim(&mut self, id: RecordingId) {
        let Some(end) = self.trim_end(id) else { return };
        match self.try_command(Command::Trim { recording: id, start: 0.0, end }) {
            Ok(()) if self.core.trim(id).is_none() => _ = self.moved_trim_ends.remove(&id),
            Ok(()) => {}
            Err(rejection) => self.toast = Some(Toast { text: format!("Recadrage impossible : {}", sentence(&rejection.to_string())), recording: Some(id), until: self.clock + 8.0, error: true }),
        }
    }

    /// « Ignorer » / « Annuler »: the media stays whole, the recording goes on.
    pub fn decline_trim(&mut self, id: RecordingId) {
        self.moved_trim_ends.remove(&id);
        self.command(Command::DeclineTrim(id));
    }

    /// « Recadrer… » on a recording not processed yet: its end is looked for again.
    pub fn find_trim_end(&mut self, id: RecordingId) {
        self.moved_trim_ends.remove(&id);
        if let Err(rejection) = self.try_command(Command::FindEnd(id)) {
            self.toast = Some(Toast { text: format!("Recadrage impossible : {}", sentence(&rejection.to_string())), recording: Some(id), until: self.clock + 8.0, error: true });
        }
    }

    /// « Écouter la fin »: plays the last seconds before the end shown, and stops there.
    pub fn listen_to_trim_end(&mut self, id: RecordingId) {
        if let Some(end) = self.trim_end(id) {
            self.seek_and_play(end - 10.0);
            self.listen_until = Some(end);
        }
    }

    /// An end is proposed. Found on its own (a capture stopped, an import) while Greffier is
    /// not in front (stopped from the shortcut or the menu bar, the window closed), a
    /// notification says so: else processing would wait for an answer nobody sees. Clicked, it
    /// opens the recording.
    pub(crate) fn trim_proposed(&mut self, id: RecordingId, end: f64) {
        if self.core.trim_origin(id) == Some(TrimOrigin::Asked) {
            return;
        }
        let Some(m) = self.core.recording(id) else { return };
        let body = if self.core.trim_then_processes(id) {
            "Ouvre Greffier pour recadrer ou tout garder : le traitement attend ta réponse."
        } else {
            "Ouvre Greffier pour recadrer ou tout garder."
        };
        self.notify(rune_notify::Notification::new(format!("trim:{}", m.folder_name), format!("Fin de réunion détectée à {}", clock(end))).body(body).info("folder", m.folder_name.clone()));
    }

    /// The media was trimmed: the player opens the trimmed file.
    pub(crate) fn trimmed(&mut self, id: RecordingId) {
        self.moved_trim_ends.remove(&id);
        if self.page == crate::Page::Recording(id) {
            // The trimmed file, from where playback was if that is still in it; from its start
            // if it was at the cut (the handle dropped there puts the playhead on it).
            self.load_video(id);
            self.pause();
            let duration = self.duration();
            self.seek(if self.pos < duration - 1.0 { self.pos } else { 0.0 });
        }
        self.toast = Some(Toast { text: "Enregistrement recadré : l'original est dans la corbeille.".into(), recording: Some(id), until: self.clock + 6.0, error: false });
    }

    /// The trim failed: the original did not move, the proposal stays.
    pub(crate) fn trim_failed(&mut self, id: RecordingId, message: &str) {
        eprintln!("greffier: trim: {message}");
        self.toast = Some(Toast { text: format!("Recadrage impossible : {}. L'original n'a pas bougé.", sentence(message)), recording: Some(id), until: self.clock + 8.0, error: true });
    }

    /// The search for the end is over without one. Looked for on its own, the recording goes on and
    /// a toast says so; asked by hand, the card says what to do.
    pub(crate) fn no_end_found(&mut self, id: RecordingId, failure: Option<&str>) {
        if let Some(message) = failure {
            eprintln!("greffier: Mac audio levels: {message}");
        }
        if self.core.trim(id).is_some() {
            return;
        }
        let text = match failure {
            Some(message) => format!("Le son du Mac n'a pas pu être lu ({}) : aucune fin de réunion proposée.", sentence(message)),
            None => "Aucune fin de réunion détectée : l'enregistrement reste entier.".to_string(),
        };
        self.toast = Some(Toast { text, recording: Some(id), until: self.clock + 6.0, error: failure.is_some() });
    }
}

/// A message from the system, to go inside a sentence: without its final period.
fn sentence(message: &str) -> &str {
    message.trim().trim_end_matches('.').trim_end()
}

/// Whether « Recadrer… » applies: a recording not processed yet (no stage done, not in the queue),
/// with an MP4 media, and no trim pending.
pub fn can_trim(s: &App, m: &Recording) -> bool {
    m.completed_stage.is_none()
        && matches!(m.status, Status::ToProcess | Status::CaptureInterrupted | Status::Failed { .. })
        && m.files.contains(&Role::Media)
        && s.core.media_file(m.id).is_some_and(|f| f.extension().is_some_and(|e| e == "mp4"))
        && s.core.trim(m.id).is_none()
}

/// The « Recadrer… » button of a recording not processed yet.
pub fn find_button(m: &Recording, k: &Kit) -> El {
    let id = m.id;
    Button::new("Recadrer…")
        .icon(&ui::SCISSORS)
        .variant(ButtonVariant::Outline)
        .help("Cherche la fin de la réunion pour couper ce qui suit, ou place-la à la main")
        .on_press(move |s: &mut App| s.find_trim_end(id))
        .build(k)
        .key("trim-find")
}

/// « 0:25:13 »: hours, minutes and seconds, as the player and the timeline say it, seconds cut
/// as the player cuts them (a media trimmed at 575.5 s plays to 0:09:35).
pub fn clock(t: f64) -> String {
    ui::ts(t)
}

/// The card shown in place of the processing card while the trim is pending.
pub fn card_for(s: &App, m: &Recording, state: TrimState, k: &Kit) -> El {
    let id = m.id;
    let then_process = s.core.trim_then_processes(id);
    let origin = s.core.trim_origin(id).unwrap_or(TrimOrigin::Asked);
    let by_hand = origin == TrimOrigin::Asked;
    let decline = |label: &str| Button::new(label).variant(ButtonVariant::Ghost).on_press(move |s: &mut App| s.decline_trim(id)).build(k).key("trim-decline");
    let title = |icon: El, label: String| row().gap(10.0).center_y().child(icon).child(heading(k, &label));
    let accept = || Button::new("Recadrer").icon(&ui::SCISSORS).variant(ButtonVariant::Submit).on_press(move |s: &mut App| s.accept_trim(id)).build(k).key("trim-accept");
    let listen = || Button::new("Écouter la fin").icon(&ui::PLAY).variant(ButtonVariant::Outline).on_press(move |s: &mut App| s.listen_to_trim_end(id)).build(k).key("trim-listen");
    // What happens after: queued, the import's question, the recording left to process, or
    // nothing to say (asked by hand: the user goes back to the page).
    let after = match origin {
        _ if then_process => "Le traitement attend ta réponse.",
        // Imported in the window, which then asks; from the command line, which said not to process.
        TrimOrigin::Imported if s.process_imported.contains(&id) => "Greffier te demandera ensuite quand lancer le traitement.",
        TrimOrigin::Imported | TrimOrigin::Stopped => "Ensuite, l'enregistrement attendra que tu lances le traitement.",
        TrimOrigin::Asked => "",
    };
    match state {
        TrimState::Analyzing => {
            let label = if then_process {
                "Ignorer et traiter tout"
            } else if by_hand {
                "Annuler"
            } else {
                "Ignorer"
            };
            let progress = s.core.trim_progress(id).unwrap_or(0.0) as f32;
            card(k)
                .key("trim-searching")
                .gap(14.0)
                .child(title(Spinner::new().size(16.0).build(k), "Recherche de la fin de la réunion…".into()))
                .child(muted(k, format!("L'enregistrement dure {}. Greffier écoute le son du Mac pour repérer où la réunion s'est arrêtée. {after}", clock(m.duration)).trim_end().to_string()))
                .child(Progress::new(Some(progress)).build(k).key("trim-progress"))
                .child(row().gap(8.0).child(decline(label)))
        }
        TrimState::Proposed { end: found, others, closing } => {
            let end = s.trim_end(id).unwrap_or(found);
            // The handle at the very end: « Recadrer » would keep everything.
            let cuts = end < m.duration - 0.5;
            let adjust = if (end - found).abs() >= 0.5 {
                format!("Fin choisie : {}. Déplace la poignée sur la timeline pour l'ajuster.", clock(end))
            } else {
                "Déplace la poignée sur la timeline pour ajuster la fin.".to_string()
            };
            let label = if then_process {
                "Garder tout et traiter"
            } else if by_hand {
                "Annuler"
            } else {
                "Garder tout"
            };
            card(k)
                .key("trim-proposal")
                .gap(14.0)
                .child(title(glyph(&ui::SCISSORS, 18.0, k.c.text_accent), format!("Fin de réunion détectée à {}", clock(found))))
                .child(muted(k, {
                    // What set the end: the others' last sound, or the user's closing words after it.
                    let heard = match closing {
                        Some(closing) => format!("les autres se taisent à {} et tu conclus jusqu'à {}", clock(others), clock(closing)),
                        None => format!("le son du Mac se tait à {}", clock(others)),
                    };
                    format!("L'enregistrement dure {}, mais {heard} : la suite n'est sans doute plus la réunion.", clock(m.duration))
                }))
                .child(muted(k, adjust))
                .child(muted(
                    k,
                    if cuts {
                        format!("Recadrer garde les {} du début, sans réencoder la vidéo, et met l'original à la corbeille. {after}", clock(end))
                    } else {
                        format!("La fin est au bout de l'enregistrement : rien ne serait coupé. Ramène la poignée avant pour recadrer. {after}")
                    }
                    .trim_end()
                    .to_string(),
                ))
                .child(if cuts { row().gap(8.0).child(accept()).child(listen()) } else { row().gap(8.0) }.child(decline(label)))
        }
        TrimState::NotFound => {
            let end = s.trim_end(id).unwrap_or(m.duration);
            let placed = end < m.duration - 0.5;
            let mut body = card(k)
                .key("trim-by-hand")
                .gap(14.0)
                .child(title(glyph(&ui::SCISSORS, 18.0, k.c.text_accent), "Aucune fin de réunion détectée".into()))
                .child(muted(k, "Greffier n'a pas pu repérer la fin de la réunion d'après le son du Mac. Place-la à la main : glisse la poignée sur la timeline, écoute, puis recadre."));
            if placed {
                body = body.child(muted(k, format!("Recadrer garde les {} du début, sans réencoder la vidéo, et met l'original à la corbeille.", clock(end))));
            }
            let mut buttons = row().gap(8.0);
            if placed {
                buttons = buttons.child(accept()).child(listen());
            }
            body.child(buttons.child(decline("Annuler")))
        }
        TrimState::Trimming { start, end } => card(k)
            .key("trim-running")
            .gap(14.0)
            .child(title(Spinner::new().size(16.0).build(k), "Recadrage en cours…".into()))
            .child(muted(k, format!("L'enregistrement durera {} ; l'original part à la corbeille.", clock(end - start))))
            .child(Progress::new(Some(s.core.trim_progress(id).unwrap_or(0.0) as f32)).build(k).key("trim-progress")),
    }
}

/// The width of the handle's time label: room for « 1:02:13 ».
const LABEL_W: f32 = 56.0;
/// The handle's width, its hit area around the line.
const HANDLE_W: f32 = 18.0;

/// Over the timeline's tracks: the part after the end to trim at, shaded, and the handle that
/// moves it, both where the timeline's view (zoomed in or not) shows the end. `x` places an
/// instant in the tracks' band, `width` is that band's width, `left` where it starts and `height`
/// the tracks' height.
///
/// The handle follows the pointer over the band: the end is the instant under it, in the view as
/// it is, so a zoom or a pan during the drag keeps the handle under the finger. It stays within
/// the band; to go further, zoom out or pan, then drag again. Its drag is its own: the tracks
/// under it do not scrub, and the wheel and pinch go on zooming and panning the timeline.
pub fn timeline_overlay(s: &App, m: &Recording, k: &Kit, x: impl Fn(f64) -> f32, width: f32, left: f32, height: f32) -> Vec<El> {
    let Some(end) = s.trim_end(m.id) else { return Vec::new() };
    let at = x(end);
    let id = m.id;
    let accent = k.c.text_accent;
    let mut overlay = Vec::new();
    if at < width {
        // A tint of the text colour: dark over a light timeline, light over a dark one.
        let from = at.max(0.0);
        overlay.push(el().key("trim-shade").absolute(left + from, -4.0).size(width - from, height + 8.0).radius(4.0).fill(k.c.text_base.alpha(0.16)).inert());
    }
    if !(-HANDLE_W / 2.0..=width + HANDLE_W / 2.0).contains(&at) {
        return overlay;
    }
    // Hours, minutes and seconds, as the player, the card and the ruler (« 0:28:05 »): about the
    // handle, but always whole on the band, left of the handle at its right edge.
    let label_x = (at - LABEL_W / 2.0).clamp(0.0, (width - LABEL_W).max(0.0)) - (at - HANDLE_W / 2.0);
    let label = text(clock(end)).font(ui::tnum(k.ty.text_xsmall_medium)).color(rune::Color::WHITE).px(5.0).py(1.0).radius(4.0).fill(accent);
    let handle = col()
        .key("trim-handle")
        .absolute(left + at - HANDLE_W / 2.0, -20.0)
        .size(HANDLE_W, height + 24.0)
        .items_center()
        .cursor(rune::Cursor::ResizeColumn)
        .help("Fin de la réunion : glisse pour l'ajuster")
        .child(label.key("trim-label").absolute(label_x, 0.0).w(LABEL_W).align(rune::Align::Center))
        .child(el().mt(16.0).size(3.0, height + 8.0).radius(1.5).fill(accent))
        .on_drag(move |s: &mut App, drag, _| match drag.phase {
            Phase::Down => {
                // Where the handle was grabbed, on the band; and the end to put back on a cancel.
                drag.data = at;
                s.trim_grab = Some((id, s.moved_trim_ends.get(&id).copied()));
            }
            Phase::Move => {
                let len = s.timeline_length();
                let t = s.timeline.time((drag.data + drag.dx).clamp(0.0, width), len, width);
                s.move_trim_end(id, t);
            }
            Phase::Up => {
                let grab = s.trim_grab.take();
                if drag.cancelled() {
                    if let Some((_, before)) = grab.filter(|g| g.0 == id) {
                        match before {
                            Some(t) => _ = s.moved_trim_ends.insert(id, t),
                            None => _ = s.moved_trim_ends.remove(&id),
                        }
                    }
                } else if let Some(end) = s.trim_end(id) {
                    // The playhead goes to the end chosen: Space plays what follows it.
                    s.seek(end);
                }
            }
        });
    overlay.push(handle);
    overlay
}
