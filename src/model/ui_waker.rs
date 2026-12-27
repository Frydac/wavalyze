//! Waking the UI when a background worker is done.
//!
//! Natively the worker asks egui for a repaint itself. On wasm it must not touch the
//! [`egui::Context`]: the context's lock (`parking_lot`) can't wait there, so it panics when the
//! UI thread happens to hold it. There the UI keeps repainting while work is in flight instead.

/// Hands out [`Wake`]s for workers; set up by the first [`Self::poll`].
#[derive(Default)]
pub(super) struct UiWaker {
    ctx: Option<egui::Context>,
}

/// Goes along with one piece of work.
pub(super) struct Wake(#[cfg(not(target_arch = "wasm32"))] Option<egui::Context>);

impl UiWaker {
    /// For work about to start. Call it on the UI thread.
    pub fn start(&self) -> Wake {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Wake(self.ctx.clone())
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(ctx) = &self.ctx {
                ctx.request_repaint();
            }
            Wake()
        }
    }

    /// Call it every frame on the UI thread, after taking in results. `busy`: work is in flight.
    pub fn poll(&mut self, ctx: &egui::Context, busy: bool) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        if cfg!(target_arch = "wasm32") && busy {
            ctx.request_repaint();
        }
    }
}

impl Wake {
    /// The result was sent. Called on the worker.
    pub fn done(self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ctx) = self.0 {
            ctx.request_repaint();
        }
    }
}
