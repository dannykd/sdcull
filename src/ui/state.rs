//! App state and every state transition (decisions, undo, navigation, sessions, trash).
//! Blocking work lives in `work.rs`; this file only mutates state.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use rune::{AppHandle, TextEdit};

use crate::model::{CloudConfig, Decision, ExportProgress, Photo, Provider, Source};

use super::previews::Previews;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Home,
    Cull,
    Review,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Keep,
    Delete,
    Undecided,
}

/// One undoable decision.
#[derive(Clone, Debug, PartialEq)]
pub struct Undo {
    pub idx: usize,
    pub prev: Decision,
}

/// A decided card on its way off screen (it keeps its element so the motion is continuous).
#[derive(Clone, Debug, PartialEq)]
pub struct Fly {
    pub idx: usize,
    pub keep: bool,
}

#[derive(Default)]
pub enum Status<T> {
    #[default]
    Idle,
    Busy,
    Done(T),
}

#[derive(Default)]
pub struct ExportState {
    pub running: bool,
    pub progress: ExportProgress,
    pub cancel: Arc<AtomicBool>,
    pub result: Option<Result<ExportProgress, String>>,
}

pub struct SettingsForm {
    pub provider: Provider,
    pub account: TextEdit,
    pub region: TextEdit,
    pub endpoint: TextEdit,
    pub bucket: TextEdit,
    pub prefix: TextEdit,
    pub key_id: TextEdit,
    pub secret: TextEdit,
    pub test: Status<Result<(), String>>,
    pub save: Status<Result<(), String>>,
}

impl Default for SettingsForm {
    fn default() -> Self {
        SettingsForm {
            provider: Provider::R2,
            account: TextEdit::default(),
            region: TextEdit::default(),
            endpoint: TextEdit::default(),
            bucket: TextEdit::default(),
            prefix: TextEdit::default(),
            key_id: TextEdit::default(),
            secret: TextEdit::default().secure(),
            test: Status::Idle,
            save: Status::Idle,
        }
    }
}

impl SettingsForm {
    pub fn load(&mut self, cfg: &CloudConfig) {
        self.provider = cfg.provider;
        self.account = TextEdit::new(cfg.r2_account_id.clone());
        self.region = TextEdit::new(cfg.region.clone());
        self.endpoint = TextEdit::new(cfg.endpoint.clone());
        self.bucket = TextEdit::new(cfg.bucket.clone());
        self.prefix = TextEdit::new(cfg.prefix.clone());
        self.key_id = TextEdit::new(cfg.access_key_id.clone());
        self.secret = TextEdit::default().secure();
    }

    pub fn config(&self) -> CloudConfig {
        let f = |e: &TextEdit| e.text.trim().to_owned();
        CloudConfig {
            provider: self.provider,
            r2_account_id: f(&self.account),
            region: f(&self.region),
            endpoint: f(&self.endpoint),
            bucket: f(&self.bucket),
            prefix: f(&self.prefix).trim_matches('/').to_owned(),
            access_key_id: f(&self.key_id),
        }
    }
}

#[derive(Default)]
pub struct State {
    pub handle: Option<AppHandle<State>>,
    pub screen: Screen,

    // Home
    pub sources: Vec<Source>,
    /// Name of the card/folder being scanned.
    pub scanning: Option<String>,
    pub scan_error: Option<String>,
    pub drop_hover: bool,
    /// Root of the card being ejected.
    pub ejecting: Option<PathBuf>,
    /// Result of the last eject: (ok, message), shown on the home screen.
    pub eject_notice: Option<(bool, String)>,

    // Session
    pub root: Option<PathBuf>,
    pub source_name: String,
    pub photos: Vec<Photo>,
    pub index_of: HashMap<String, usize>,
    pub decisions: HashMap<String, Decision>,
    /// Current shot; `photos.len()` means "past the end" (all done).
    pub cur: usize,
    pub history: Vec<Undo>,
    pub flying: Vec<Fly>,
    /// Horizontal drag offset of the current card, in points.
    pub drag_dx: f32,
    pub dragging: bool,
    pub previews: Previews,
    pub saver: Option<Sender<(PathBuf, HashMap<String, Decision>)>>,

    // Review
    pub filter: Filter,
    /// Photo indices shown in the review grid (recomputed on filter change, stable while flipping).
    pub review_list: Vec<usize>,
    pub trash_confirm: bool,
    pub trashing: bool,
    pub notice: Option<(bool, String)>,

    // Export + cloud
    pub online: Option<bool>,
    pub cloud: CloudConfig,
    pub secret_saved: bool,
    pub export: ExportState,
    pub settings_open: bool,
    pub form: SettingsForm,
}

/// Past this many points a released drag decides the shot.
pub const SWIPE_THRESHOLD: f32 = 120.0;

impl State {
    pub fn with_handle(handle: AppHandle<State>) -> State {
        State { handle: Some(handle), ..State::default() }
    }

    pub fn decision(&self, idx: usize) -> Decision {
        self.photos.get(idx).and_then(|p| self.decisions.get(&p.id)).copied().unwrap_or_default()
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let (mut keep, mut del) = (0, 0);
        for p in &self.photos {
            match self.decisions.get(&p.id) {
                Some(Decision::Keep) => keep += 1,
                Some(Decision::Delete) => del += 1,
                _ => {}
            }
        }
        (keep, del, self.photos.len() - keep - del)
    }

    pub fn cloud_ready(&self) -> bool {
        let c = &self.cloud;
        let target = match c.provider {
            Provider::R2 => !c.r2_account_id.is_empty() || !c.endpoint.is_empty(),
            Provider::S3 => !c.region.is_empty() || !c.endpoint.is_empty(),
        };
        target && !c.bucket.is_empty() && !c.access_key_id.is_empty() && self.secret_saved
    }

    /// Start culling `photos` from `root`, restoring saved decisions.
    pub fn begin_session(&mut self, root: PathBuf, name: String, photos: Vec<Photo>, decisions: HashMap<String, Decision>) {
        self.index_of = photos.iter().enumerate().map(|(i, p)| (p.id.clone(), i)).collect();
        self.decisions = decisions.into_iter().filter(|(_, d)| *d != Decision::Undecided).collect();
        self.cur = photos
            .iter()
            .position(|p| !self.decisions.contains_key(&p.id))
            .unwrap_or(photos.len());
        self.photos = photos;
        self.root = Some(root);
        self.source_name = name;
        self.history.clear();
        self.flying.clear();
        self.drag_dx = 0.0;
        self.dragging = false;
        self.previews.clear();
        self.scanning = None;
        self.scan_error = None;
        self.notice = None;
        self.export.result = None;
        self.screen = Screen::Cull;
    }

    /// Record `d` for the current shot and advance, sending the card off in its direction.
    pub fn decide(&mut self, d: Decision) {
        let idx = self.cur;
        let Some(p) = self.photos.get(idx) else { return };
        let id = p.id.clone();
        let prev = self.decisions.get(&id).copied().unwrap_or_default();
        self.history.push(Undo { idx, prev });
        if self.history.len() > 500 {
            self.history.remove(0);
        }
        self.set_decision_by_id(&id, d);
        self.flying.retain(|f| f.idx != idx);
        self.flying.push(Fly { idx, keep: d == Decision::Keep });
        if self.flying.len() > 3 {
            self.flying.remove(0);
        }
        self.cur = (idx + 1).min(self.photos.len());
        self.drag_dx = 0.0;
        self.persist();
    }

    /// Take back the last decision and return to that shot.
    pub fn undo(&mut self) -> bool {
        let Some(u) = self.history.pop() else { return false };
        let Some(id) = self.photos.get(u.idx).map(|p| p.id.clone()) else { return false };
        self.set_decision_by_id(&id, u.prev);
        self.flying.retain(|f| f.idx != u.idx);
        self.cur = u.idx;
        self.drag_dx = 0.0;
        self.persist();
        true
    }

    /// Move to `idx` without deciding.
    pub fn go(&mut self, idx: usize) {
        let idx = idx.min(self.photos.len());
        if idx == self.cur {
            return;
        }
        self.flying.retain(|f| f.idx != idx);
        self.cur = idx;
        self.drag_dx = 0.0;
    }

    pub fn next(&mut self) {
        self.go(self.cur + 1);
    }

    pub fn prev(&mut self) {
        self.go(self.cur.saturating_sub(1));
    }

    /// Review grid: Undecided → Keep → Delete → Keep …
    pub fn flip(&mut self, idx: usize) {
        let Some(id) = self.photos.get(idx).map(|p| p.id.clone()) else { return };
        let prev = self.decision(idx);
        let next = if prev == Decision::Keep { Decision::Delete } else { Decision::Keep };
        self.history.push(Undo { idx, prev });
        self.set_decision_by_id(&id, next);
        self.persist();
    }

    fn set_decision_by_id(&mut self, id: &str, d: Decision) {
        if d == Decision::Undecided {
            self.decisions.remove(id);
        } else {
            self.decisions.insert(id.to_owned(), d);
        }
    }

    /// Hand the decisions to the saver thread (it coalesces bursts).
    pub fn persist(&self) {
        if let (Some(tx), Some(root)) = (&self.saver, &self.root) {
            tx.send((root.clone(), self.decisions.clone())).ok();
        }
    }

    pub fn set_filter(&mut self, f: Filter) {
        self.filter = f;
        self.refresh_review();
    }

    pub fn refresh_review(&mut self) {
        let f = self.filter;
        self.review_list = (0..self.photos.len())
            .filter(|&i| match f {
                Filter::All => true,
                Filter::Keep => self.decision(i) == Decision::Keep,
                Filter::Delete => self.decision(i) == Decision::Delete,
                Filter::Undecided => self.decision(i) == Decision::Undecided,
            })
            .collect();
    }

    pub fn open_review(&mut self) {
        if self.photos.is_empty() {
            return;
        }
        self.screen = Screen::Review;
        self.refresh_review();
    }

    pub fn rejects(&self) -> Vec<Photo> {
        self.photos.iter().filter(|p| self.decisions.get(&p.id) == Some(&Decision::Delete)).cloned().collect()
    }

    pub fn keepers(&self) -> Vec<Photo> {
        self.photos.iter().filter(|p| self.decisions.get(&p.id) == Some(&Decision::Keep)).cloned().collect()
    }

    /// Drop shots that went to the Trash.
    pub fn remove_photos(&mut self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let gone: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        let cur_id = self.photos.get(self.cur).map(|p| p.id.clone());
        self.photos.retain(|p| !gone.contains(p.id.as_str()));
        for id in ids {
            self.decisions.remove(id);
        }
        self.index_of = self.photos.iter().enumerate().map(|(i, p)| (p.id.clone(), i)).collect();
        self.cur = cur_id.and_then(|id| self.index_of.get(&id).copied()).unwrap_or(self.photos.len());
        self.history.clear();
        self.flying.clear();
        self.refresh_review();
        self.persist();
    }

    /// Back to the card list.
    /// Whether something is still reading from or writing to the open card (blocks ejecting it).
    pub fn card_busy(&self) -> bool {
        self.export.running || self.trashing || self.scanning.is_some()
    }

    /// Whether the open session's folder is a removable card under /Volumes.
    pub fn session_on_card(&self) -> bool {
        self.root.as_ref().is_some_and(|r| r.starts_with("/Volumes/"))
    }

    pub fn close_session(&mut self) {
        self.persist();
        self.screen = Screen::Home;
    }
}
