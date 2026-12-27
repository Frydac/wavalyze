//! The quiet spectrogram worker: renders lane images on the rayon pool, outside `JobManager`
//! (no progress entries). Each lane has at most one request in flight; finished images come back
//! through a channel and are uploaded as textures when drained, once per frame.

use std::sync::mpsc::{Receiver, Sender};

use crate::{
    audio::spectrogram::{Image, render},
    model::{
        Model,
        track::{
            TrackId,
            spectrogram::{Key, Shown},
        },
    },
};

struct Done {
    track_id: TrackId,
    key: Key,
    image: Image,
}

pub struct SpectrogramWorker {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// To wake the UI when an image is done; set by the first drain.
    ctx: Option<egui::Context>,
    in_flight: usize,
}

impl Default for SpectrogramWorker {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self {
            tx,
            rx,
            ctx: None,
            in_flight: 0,
        }
    }
}

impl std::fmt::Debug for SpectrogramWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpectrogramWorker")
            .field("in_flight", &self.in_flight)
            .finish_non_exhaustive()
    }
}

impl SpectrogramWorker {
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }
}

impl Model {
    /// The spectrogram lane of `track_id` wants to show `key`: start computing it, unless it is
    /// shown already or the lane's worker is busy (the view asks again next frame).
    pub fn want_spectrogram(&mut self, track_id: TrackId, key: Key) {
        let Some(track) = self.tracks.get_track_mut(track_id) else {
            return;
        };
        // A new floor or ceiling only recolors; the FFT stays.
        track.spectrogram.recolor(&key.request.settings);
        if !track.spectrogram.should_send(&key) {
            return;
        }
        let Ok(buffer) = self.audio.buffer_arc(key.buffer_id) else {
            return;
        };
        track.spectrogram.mark_sent(key);
        let worker = &mut self.spectrograms;
        worker.in_flight += 1;
        let tx = worker.tx.clone();
        let ctx = worker.ctx.clone();
        rayon::spawn(move || {
            let image = render(&buffer, &key.request);
            let _ = tx.send(Done {
                track_id,
                key,
                image,
            });
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Upload finished spectrogram images to their lanes. Returns whether any arrived.
    pub fn drain_spectrograms(&mut self, ctx: &egui::Context) -> bool {
        let worker = &mut self.spectrograms;
        if worker.ctx.is_none() {
            worker.ctx = Some(ctx.clone());
        }
        let mut any = false;
        while let Ok(Done {
            track_id,
            key,
            image,
        }) = worker.rx.try_recv()
        {
            worker.in_flight = worker.in_flight.saturating_sub(1);
            any = true;
            let Some(track) = self.tracks.get_track_mut(track_id) else {
                continue;
            };
            let texture = ctx.load_texture(
                format!("spectrogram {track_id:?}"),
                egui::ColorImage::new([image.columns, image.rows], image.pixels),
                egui::TextureOptions::LINEAR,
            );
            let buffer_id = track.buffer_id();
            track.spectrogram.receive(
                Shown {
                    key,
                    texture,
                    columns: image.columns,
                    rows: image.rows,
                    db: image.db,
                },
                buffer_id,
            );
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        audio::spectrogram::{Request, Settings},
        model::{Model, test_support::write_test_wav, track::spectrogram::Key},
        wav,
    };

    fn key(model: &Model, track_id: crate::model::track::TrackId, width: usize) -> Key {
        let track = model.tracks.get_track(track_id).unwrap();
        Key {
            buffer_id: track.buffer_id(),
            request: Request {
                ix_start: 0.0,
                ix_end: 1000.0,
                width,
                height: 8,
                sample_rate: track.sample_rate,
                settings: Settings::default(),
            },
        }
    }

    /// Wait for the worker and drain, like frames would.
    fn drain_all(model: &mut Model, ctx: &egui::Context) {
        let start = std::time::Instant::now();
        while model.spectrograms.in_flight() > 0 {
            model.drain_spectrograms(ctx);
            assert!(start.elapsed().as_secs() < 10, "worker did not finish");
            std::thread::yield_now();
        }
    }

    #[test]
    fn one_request_per_lane_in_flight_and_the_newest_wins() {
        let mut model = Model::default();
        let path = write_test_wav("one_request_per_lane_in_flight", 1);
        model.load_wav(&wav::ReadConfig::new(path)).unwrap();
        let id = model.tracks.tracks_order[0];
        let ctx = egui::Context::default();

        let first = key(&model, id, 10);
        model.want_spectrogram(id, first);
        // Busy: a newer request waits; asking again for the same is a no-op.
        model.want_spectrogram(id, key(&model, id, 20));
        model.want_spectrogram(id, first);
        assert_eq!(model.spectrograms.in_flight(), 1);
        drain_all(&mut model, &ctx);
        let shown = model
            .tracks
            .get_track(id)
            .unwrap()
            .spectrogram
            .shown()
            .unwrap();
        assert_eq!(shown.key, first);
        assert_eq!(shown.db.len(), shown.columns * shown.rows);

        // The view asks for the newest again next frame.
        let newest = key(&model, id, 20);
        model.want_spectrogram(id, newest);
        drain_all(&mut model, &ctx);
        let track = model.tracks.get_track(id).unwrap();
        assert_eq!(track.spectrogram.shown().unwrap().key, newest);
        assert!(!track.spectrogram.is_computing());

        // Shown already: nothing to do.
        model.want_spectrogram(id, newest);
        assert_eq!(model.spectrograms.in_flight(), 0);
    }

    #[test]
    fn a_new_floor_or_ceiling_recolors_without_a_new_fft() {
        let mut model = Model::default();
        let path = write_test_wav("new_floor_recolors", 1);
        model.load_wav(&wav::ReadConfig::new(path)).unwrap();
        let id = model.tracks.tracks_order[0];
        let ctx = egui::Context::default();
        let first = key(&model, id, 10);
        model.want_spectrogram(id, first);
        drain_all(&mut model, &ctx);

        let mut recolored = first;
        recolored.request.settings.db_floor = -60.0;
        model.want_spectrogram(id, recolored);
        assert_eq!(model.spectrograms.in_flight(), 0);
        let shown = model
            .tracks
            .get_track(id)
            .unwrap()
            .spectrogram
            .shown()
            .unwrap();
        assert_eq!(shown.key, recolored);

        // Another FFT size needs a new image.
        let mut resized = recolored;
        resized.request.settings.fft_size = 512;
        model.want_spectrogram(id, resized);
        assert_eq!(model.spectrograms.in_flight(), 1);
        drain_all(&mut model, &ctx);
    }
}
