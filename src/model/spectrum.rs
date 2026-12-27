//! The Spectrum window's curves: which tracks, over which range, and a quiet worker that computes
//! them on the rayon pool. Like the spectrogram lanes, each track has at most one request in
//! flight and the view asks every frame, so the newest wins once the track is free.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        mpsc::{Receiver, Sender},
    },
};

use crate::{
    audio::{
        manager::BufferId,
        spectrum::{Request, Spectrum, compute},
    },
    model::{Model, track::TrackId},
};

/// What a curve shows: a request on a buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub buffer_id: BufferId,
    pub request: Request,
}

/// A track's last computed curve and the request in flight.
#[derive(Debug, Default)]
struct Curve {
    shown: Option<(Key, Arc<Spectrum>)>,
    in_flight: Option<Key>,
}

struct Done {
    track_id: TrackId,
    key: Key,
    spectrum: Spectrum,
}

pub struct SpectrumWorker {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// To wake the UI when a curve is done; set by the first drain.
    ctx: Option<egui::Context>,
    curves: HashMap<TrackId, Curve>,
}

impl Default for SpectrumWorker {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self {
            tx,
            rx,
            ctx: None,
            curves: HashMap::new(),
        }
    }
}

impl std::fmt::Debug for SpectrumWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpectrumWorker")
            .field("curves", &self.curves.len())
            .finish_non_exhaustive()
    }
}

impl SpectrumWorker {
    /// The last curve computed for `track_id`, and what it is of.
    pub fn shown(&self, track_id: TrackId) -> Option<(&Key, &Arc<Spectrum>)> {
        let (key, spectrum) = self.curves.get(&track_id)?.shown.as_ref()?;
        Some((key, spectrum))
    }

    pub fn is_computing(&self, track_id: TrackId) -> bool {
        self.curves
            .get(&track_id)
            .is_some_and(|curve| curve.in_flight.is_some())
    }

    #[cfg(test)]
    fn in_flight(&self) -> usize {
        self.curves
            .values()
            .filter(|curve| curve.in_flight.is_some())
            .count()
    }
}

impl Model {
    /// The tracks the Spectrum window shows: the selected tracks, or else the visible ones, in
    /// track order.
    pub fn spectrum_tracks(&self) -> Vec<TrackId> {
        let order = &self.tracks.tracks_order;
        let selection = &self.tracks.track_selection;
        let selected: Vec<TrackId> = order
            .iter()
            .copied()
            .filter(|&id| selection.is_selected(id))
            .collect();
        if !selected.is_empty() {
            return selected;
        }
        order
            .iter()
            .copied()
            .filter(|&id| self.tracks.get_track(id).is_some_and(|track| track.visible))
            .collect()
    }

    /// What the curve of `track_id` should show now: the waveform selection, or else the
    /// visible range, with the settings.
    pub fn spectrum_key(&self, track_id: TrackId) -> Option<Key> {
        let track = self.tracks.get_track(track_id)?;
        let range = self
            .tracks
            .auto_fit_local_ix_range(track_id, &self.audio)
            .ok()
            .flatten()?;
        let spectrogram = &self.user_config.spectrogram;
        Some(Key {
            buffer_id: track.buffer_id(),
            request: Request {
                start: usize::try_from(range.start).ok()?,
                end: usize::try_from(range.end).ok()?,
                sample_rate: track.sample_rate,
                fft_size: spectrogram.fft_size(),
                window: spectrogram.window,
                whole: self.user_config.spectrum.method.whole(),
            },
        })
    }

    /// The Spectrum window wants the curve of `track_id` to show `key`: start computing it,
    /// unless it is shown already or the track's curve is busy (the view asks again next
    /// frame).
    pub fn want_spectrum(&mut self, track_id: TrackId, key: Key) {
        let worker = &mut self.spectra;
        let curve = worker.curves.entry(track_id).or_default();
        let shown = curve.shown.as_ref().is_some_and(|(shown, _)| *shown == key);
        if shown || curve.in_flight.is_some() {
            return;
        }
        let Ok(buffer) = self.audio.buffer_arc(key.buffer_id) else {
            return;
        };
        curve.in_flight = Some(key);
        let tx = worker.tx.clone();
        let ctx = worker.ctx.clone();
        rayon::spawn(move || {
            let spectrum = compute(&buffer, &key.request);
            let _ = tx.send(Done {
                track_id,
                key,
                spectrum,
            });
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Take in finished curves, and forget those of closed tracks. Returns whether any
    /// arrived.
    pub fn drain_spectra(&mut self, ctx: &egui::Context) -> bool {
        let worker = &mut self.spectra;
        if worker.ctx.is_none() {
            worker.ctx = Some(ctx.clone());
        }
        let mut any = false;
        while let Ok(Done {
            track_id,
            key,
            spectrum,
        }) = worker.rx.try_recv()
        {
            any = true;
            let curve = worker.curves.entry(track_id).or_default();
            curve.in_flight = None;
            curve.shown = Some((key, Arc::new(spectrum)));
        }
        let tracks = &self.tracks;
        worker.curves.retain(|&id, curve| {
            let buffer_id = tracks.get_track(id).map(|track| track.buffer_id());
            // The track is gone, or shows another buffer now: drop its old curve.
            if let Some((key, _)) = &curve.shown
                && Some(key.buffer_id) != buffer_id
            {
                curve.shown = None;
            }
            buffer_id.is_some() || curve.in_flight.is_some()
        });
        any
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        model::{
            Model,
            selection_info::{SelectionInfo, SelectionInfoE},
            test_support::write_test_wav,
            track_selection::TrackSelectionMode,
        },
        wav,
    };

    fn drain_all(model: &mut Model, ctx: &egui::Context) {
        let start = std::time::Instant::now();
        while model.spectra.in_flight() > 0 {
            model.drain_spectra(ctx);
            assert!(start.elapsed().as_secs() < 10, "worker did not finish");
            std::thread::yield_now();
        }
    }

    #[test]
    fn curves_follow_the_selected_tracks_or_else_the_visible_ones() {
        let mut model = Model::default();
        let path = write_test_wav("spectrum_tracks", 3);
        model.load_wav(&wav::ReadConfig::new(path)).unwrap();
        let ids = model.tracks.tracks_order.clone();
        assert_eq!(model.spectrum_tracks(), ids);

        model.tracks.get_track_mut(ids[0]).unwrap().visible = false;
        assert_eq!(model.spectrum_tracks(), ids[1..]);

        let order = ids.clone();
        let selection = &mut model.tracks.track_selection;
        selection.apply(ids[2], TrackSelectionMode::Replace, &order);
        selection.apply(ids[0], TrackSelectionMode::Toggle, &order);
        assert_eq!(model.spectrum_tracks(), [ids[0], ids[2]]);
    }

    #[test]
    fn a_curve_is_computed_once_per_key_and_the_newest_wins() {
        let mut model = Model::default();
        let path = write_test_wav("spectrum_worker", 1);
        model.load_wav(&wav::ReadConfig::new(path)).unwrap();
        let id = model.tracks.tracks_order[0];
        let ctx = egui::Context::default();
        // No layout ran, so no visible range: a selection.
        assert!(model.spectrum_key(id).is_none());
        model.tracks.selection_info = SelectionInfoE::IsSelected(SelectionInfo {
            ix_rng: (0..64).into(),
            ..Default::default()
        });
        let mut key = model.spectrum_key(id).expect("the selection");
        // Clamped to the buffer.
        assert_eq!(key.request.start, 0);
        assert!((1..=64).contains(&key.request.end));
        assert!(key.request.end > key.request.start);

        model.want_spectrum(id, key);
        assert!(model.spectra.is_computing(id));
        // Busy: a newer request waits for the next frame.
        let mut newer = key;
        newer.request.whole = true;
        model.want_spectrum(id, newer);
        drain_all(&mut model, &ctx);
        assert_eq!(model.spectra.shown(id).unwrap().0, &key);

        model.want_spectrum(id, newer);
        drain_all(&mut model, &ctx);
        let (shown, spectrum) = model.spectra.shown(id).unwrap();
        assert_eq!(shown, &newer);
        assert_eq!(spectrum.frames, 1);

        // Shown already: nothing to do.
        key = newer;
        model.want_spectrum(id, key);
        assert!(!model.spectra.is_computing(id));
    }
}
