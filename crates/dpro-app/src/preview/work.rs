//! The drawer's work (TD-0009 A6.3): the Summary's pass over a plan, and All changes' sorts and
//! filters. At [`INLINE_MAX`] changes or fewer it runs inline, within U2's budget (U29); above,
//! on a thread of its own, which wakes the UI thread when its answer is in. A stale answer is
//! dropped by the drawer: its request or generation is no longer the newest.

use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use super::{
    ActionLabels, Filtered, PlanRows, PreviewEffect, PreviewModel, PreviewMsg, Sorted,
    model::INLINE_MAX,
    rows::{COL_ACTION, COL_SUBJECT},
};
use crate::table::{FilterIndex, SortKeys};

/// Runs the drawer's work and brings its answers back.
pub struct PreviewWorker {
    wake: Arc<dyn Fn() + Send + Sync>,
    send: Sender<PreviewMsg>,
    done: Receiver<PreviewMsg>,
    /// All changes' labels in the window's locale: sorts and filters read the cells' text.
    labels: Arc<ActionLabels>,
}

impl PreviewWorker {
    /// A worker that calls `wake` on a work thread once its answer can be polled. Starts no
    /// thread until work comes.
    #[must_use]
    pub fn new(wake: Box<dyn Fn() + Send + Sync>) -> Self {
        let (send, done) = mpsc::channel();
        Self {
            wake: Arc::from(wake),
            send,
            done,
            labels: Arc::new(ActionLabels::default()),
        }
    }

    /// The labels sorts and filters read, once per locale.
    pub fn set_labels(&mut self, labels: ActionLabels) {
        self.labels = Arc::new(labels);
    }

    /// Runs `effect` if it's the drawer's work: inline for a plan of [`INLINE_MAX`] changes or
    /// fewer, whose answer comes back at once, else on a thread ([`poll`](Self::poll) brings
    /// it). Gives any other effect back.
    ///
    /// # Errors
    /// `effect` isn't work: the caller carries it out.
    pub fn run(&mut self, effect: PreviewEffect) -> Result<Option<PreviewMsg>, PreviewEffect> {
        let changes = match &effect {
            PreviewEffect::Build { plan, .. }
            | PreviewEffect::SortChanges { plan, .. }
            | PreviewEffect::FilterChanges { plan, .. } => plan.0.changes().len(),
            _ => return Err(effect),
        };
        if u64::try_from(changes).unwrap_or(u64::MAX) <= INLINE_MAX {
            return Ok(work(effect, &self.labels));
        }
        let send = self.send.clone();
        let wake = Arc::clone(&self.wake);
        let labels = Arc::clone(&self.labels);
        let spawned = thread::Builder::new()
            .name("dpro-preview-work".into())
            .spawn(move || {
                if let Some(msg) = work(effect, &labels)
                    && send.send(msg).is_ok()
                {
                    wake();
                }
            });
        // No thread: nothing comes back, and the drawer keeps its state. The table keeps its old
        // order, and a Summary stays at Building, its Cancel working.
        drop(spawned);
        Ok(None)
    }

    /// An answer from a work thread, if one is in.
    pub fn poll(&mut self) -> Option<PreviewMsg> {
        self.done.try_recv().ok()
    }
}

impl std::fmt::Debug for PreviewWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewWorker").finish_non_exhaustive()
    }
}

/// The work `effect` asks for, and its answer; `None` for an effect that isn't work.
fn work(effect: PreviewEffect, labels: &ActionLabels) -> Option<PreviewMsg> {
    Some(match effect {
        PreviewEffect::Build { req, plan, made_at } => PreviewMsg::Built {
            req,
            model: Box::new(PreviewModel::build(&plan.0, made_at)),
        },
        PreviewEffect::SortChanges {
            generation,
            by,
            plan,
        } => {
            let rows = PlanRows::new(&plan.0, labels);
            let order = SortKeys::build(&rows, by.0).order(by.1);
            PreviewMsg::ChangesSorted(Box::new(Sorted {
                generation,
                by,
                rows: order,
            }))
        }
        PreviewEffect::FilterChanges {
            generation,
            query,
            plan,
        } => {
            let rows = PlanRows::new(&plan.0, labels);
            let index = FilterIndex::build(&rows, &[COL_ACTION, COL_SUBJECT]);
            let mut matched = Vec::new();
            index.filter(&query, None, &mut matched);
            PreviewMsg::ChangesFiltered(Box::new(Filtered {
                generation,
                query,
                rows: matched,
            }))
        }
        _ => return None,
    })
}
