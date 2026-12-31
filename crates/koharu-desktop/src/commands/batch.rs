use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use anyhow::{Context as _, Result, bail, ensure};
use koharu_pipeline::{Event, Outcome, PipelineConfig, Request, RunId, Stage, Target};
use koharu_scene::PageId;
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{State, ipc::Channel};
use tempfile::TempDir;
use tokio::{
    sync::{Notify, Semaphore},
    task::JoinSet,
};

use super::{
    Error,
    batch_archive::Chapter,
    batch_queue::{BatchEntry, Queue, WorkItem},
};
use crate::{app::App, library};

/// What a chapter's pages go through before they're rendered.
const STAGES: [Stage; 4] = [
    Stage::Detect,
    Stage::Recognize,
    Stage::Inpaint,
    Stage::Translate,
];
/// The most pages rendered at once, beside the stages still running.
const RENDERS: usize = 3;

#[derive(Deserialize, Type)]
pub struct BatchRequest {
    pub id: String,
    pub chapters: Vec<BatchEntry>,
    pub jpeg_quality: u8,
    /// Whether a chapter is translated only after its other stages, with no
    /// other model loaded, so a larger local one fits.
    pub translate_last: bool,
    /// Whether a chapter's archive is named in the language it's translated
    /// into.
    pub translate_names: bool,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct BatchFailure {
    pub chapter: PathBuf,
    pub error: String,
}

#[derive(Clone, Debug, Default, Serialize, Type)]
pub struct BatchReport {
    #[specta(type = f64)]
    pub completed: usize,
    #[specta(type = f64)]
    pub skipped: usize,
    pub failures: Vec<BatchFailure>,
    pub stopped: bool,
}

#[derive(Clone, Debug, Serialize, Type)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BatchEvent {
    Started {
        #[specta(type = f64)]
        total_chapters: usize,
    },
    QueueChanged {
        paths: Vec<PathBuf>,
    },
    ChapterQueued {
        path: PathBuf,
    },
    ChapterStarted {
        path: PathBuf,
        name: String,
        #[specta(type = f64)]
        pages: usize,
    },
    ChapterProgress {
        path: PathBuf,
        #[specta(type = f64)]
        completed_pages: usize,
        #[specta(type = f64)]
        active_pages: usize,
        #[specta(type = f64)]
        total_pages: usize,
        #[specta(type = f64)]
        completed_steps: usize,
        #[specta(type = f64)]
        total_steps: usize,
        stage: Stage,
    },
    ChapterExporting {
        path: PathBuf,
    },
    ChapterRendered {
        path: PathBuf,
        #[specta(type = f64)]
        completed_pages: usize,
        #[specta(type = f64)]
        total_pages: usize,
    },
    ChapterFinished {
        path: PathBuf,
        output: PathBuf,
    },
    ChapterSkipped {
        path: PathBuf,
        output: PathBuf,
    },
    ChapterFailed {
        path: PathBuf,
        name: String,
        error: String,
    },
    Finished {
        report: BatchReport,
    },
}

#[derive(Default)]
pub struct BatchState {
    active: Mutex<Option<Arc<BatchRun>>>,
    /// The chapters that failed or were stopped, by their archives, so trying
    /// one again does only what's left of it.
    unfinished: Mutex<HashMap<PathBuf, Work>>,
}

impl BatchState {
    /// Removes what unfinished chapters keep on disk, as the app quits.
    pub(crate) fn clear(&self) {
        self.unfinished.lock().clear();
    }
}

/// How far a chapter got.
struct Work {
    chapter: Arc<Chapter>,
    pages: Vec<PageId>,
    /// The stages done, each with its page's place.
    finished: HashSet<(Stage, usize)>,
    /// The places of the pages rendered into `staging`.
    rendered: HashSet<usize>,
    staging: TempDir,
    /// The archive's size and time when it was read.
    version: (u64, Option<SystemTime>),
    /// The language it's translated into, as BCP 47.
    target: String,
    /// Its name in that language, once asked for.
    title: Option<String>,
}

impl Work {
    fn open(path: &Path, target: String) -> Result<Self> {
        let version = version(path)?;
        let chapter = Arc::new(Chapter::open(path, library::preferred()?)?);
        let project = chapter.session.lock().project();
        let pages = project.pages().map(|page| page.id).collect();
        Ok(Self {
            chapter,
            pages,
            finished: HashSet::new(),
            rendered: HashSet::new(),
            staging: tempfile::tempdir().context("create batch render staging")?,
            version,
            target,
            title: None,
        })
    }

    /// A page's place in the chapter.
    fn place(&self, id: PageId) -> Result<usize> {
        let place = self.pages.iter().position(|&page| page == id);
        place.context("the run told of a page the chapter doesn't have")
    }

    fn done(&self, page: usize) -> bool {
        STAGES
            .iter()
            .all(|&stage| self.finished.contains(&(stage, page)))
    }

    /// The pages not done, and the stages any of them lacks, which are done
    /// again on each: a stage follows from those before it.
    fn left(&self) -> (Vec<usize>, BTreeSet<Stage>) {
        let pages: Vec<usize> = (0..self.pages.len())
            .filter(|&page| !self.done(page))
            .collect();
        let stages = STAGES
            .into_iter()
            .filter(|&stage| {
                pages
                    .iter()
                    .any(|&page| !self.finished.contains(&(stage, page)))
            })
            .collect();
        (pages, stages)
    }
}

fn version(path: &Path) -> Result<(u64, Option<SystemTime>)> {
    let file = std::fs::metadata(path)?;
    Ok((file.len(), file.modified().ok()))
}

#[derive(Default)]
struct Control {
    paused: bool,
    run: Option<RunId>,
}

struct BatchRun {
    id: String,
    translate_last: bool,
    translate_names: bool,
    queue: Mutex<Queue>,
    control: Mutex<Control>,
    stopped: Arc<AtomicBool>,
    wake: Notify,
    export_wake: Condvar,
    events: Channel<BatchEvent>,
}

impl BatchRun {
    fn tell(&self, event: BatchEvent) {
        let _ = self.events.send(event);
    }
    async fn ready(&self) -> bool {
        loop {
            let notified = self.wake.notified();
            if self.stopped.load(Ordering::Acquire) {
                return false;
            }
            if !self.control.lock().paused {
                return true;
            }
            notified.await;
        }
    }
    fn ready_export(&self) -> Result<()> {
        let mut control = self.control.lock();
        while control.paused && !self.stopped.load(Ordering::Acquire) {
            self.export_wake.wait(&mut control);
        }
        ensure!(!self.stopped.load(Ordering::Acquire), "batch stopped");
        Ok(())
    }

    fn publish(
        &self,
        temporary: tempfile::NamedTempFile,
        destination: &std::path::Path,
        overwrite: bool,
    ) -> Result<()> {
        let mut control = self.control.lock();
        while control.paused && !self.stopped.load(Ordering::Acquire) {
            self.export_wake.wait(&mut control);
        }
        ensure!(!self.stopped.load(Ordering::Acquire), "batch stopped");
        if overwrite {
            temporary.persist(destination)?;
        } else {
            temporary.persist_noclobber(destination)?;
        }
        Ok(())
    }
}

struct Guard<'a>(&'a BatchState);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.active.lock().take();
    }
}

fn current(state: &BatchState, id: &str) -> Result<Arc<BatchRun>> {
    let run = state.active.lock().clone().context("no batch is running")?;
    ensure!(run.id == id, "the batch has changed");
    ensure!(
        !run.stopped.load(Ordering::Acquire),
        "the batch is stopping"
    );
    Ok(run)
}

#[tauri::command]
#[specta::specta]
pub async fn process_batch(
    app: State<'_, Arc<App>>,
    state: State<'_, BatchState>,
    request: BatchRequest,
    on_event: Channel<BatchEvent>,
) -> std::result::Result<BatchReport, Error> {
    if !(1..=100).contains(&request.jpeg_quality) {
        return Err(anyhow::anyhow!("JPEG quality must be between 1 and 100").into());
    }
    let mut queue = Queue::default();
    queue.append(request.chapters)?;
    let run = Arc::new(BatchRun {
        id: request.id,
        translate_last: request.translate_last,
        translate_names: request.translate_names,
        queue: Mutex::new(queue),
        control: Mutex::new(Control::default()),
        stopped: Arc::new(AtomicBool::new(false)),
        wake: Notify::new(),
        export_wake: Condvar::new(),
        events: on_event,
    });
    {
        let mut active = state.active.lock();
        if active.is_some() {
            return Err(anyhow::anyhow!("another batch is already running").into());
        }
        *active = Some(run.clone());
    }
    let _guard = Guard(&state);
    let paths = run.queue.lock().paths();
    state
        .unfinished
        .lock()
        .retain(|path, _| paths.contains(path));
    run.tell(BatchEvent::Started {
        total_chapters: paths.len(),
    });
    run.tell(BatchEvent::QueueChanged { paths });
    let mut report = BatchReport::default();
    loop {
        if !run.ready().await {
            report.stopped = true;
            break;
        }
        let Some(entry) = run.queue.lock().claim() else {
            break;
        };
        if entry.output.exists() && !entry.overwrite {
            report.skipped += 1;
            run.tell(BatchEvent::ChapterSkipped {
                path: entry.path.clone(),
                output: entry.output,
            });
            run.queue.lock().finish(false);
            continue;
        }
        let path = entry.path.clone();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let result = run_chapter(&app, &run, &state, &entry, request.jpeg_quality).await;
        let stopped = run.stopped.load(Ordering::Acquire);
        match result {
            Ok(output) if !stopped => {
                report.completed += 1;
                report.failures.retain(|failure| failure.chapter != path);
                run.tell(BatchEvent::ChapterFinished { path, output });
                run.queue.lock().finish(false);
            }
            _ if stopped => {
                report.stopped = true;
                run.queue.lock().finish(false);
                break;
            }
            Err(error) => {
                let message = format!("{error:#}");
                report.failures.push(BatchFailure {
                    chapter: path.clone(),
                    error: message.clone(),
                });
                run.tell(BatchEvent::ChapterFailed {
                    path,
                    name,
                    error: message,
                });
                run.queue.lock().finish(true);
            }
            Ok(_) => unreachable!(),
        }
    }
    report
        .failures
        .retain(|failure| run.queue.lock().failed(&failure.chapter));
    app.pipeline.unload_idle();
    run.tell(BatchEvent::Finished {
        report: report.clone(),
    });
    Ok(report)
}

/// Translates and exports a chapter, from where it got to if it was tried
/// before, and gives its archive's path.
async fn run_chapter(
    app: &App,
    batch: &Arc<BatchRun>,
    state: &BatchState,
    entry: &WorkItem,
    quality: u8,
) -> Result<PathBuf> {
    let config = koharu_config::get::<PipelineConfig>()?;
    let target = config.translator.target.to_string();
    let kept = state.unfinished.lock().remove(&entry.path);
    let kept = kept.filter(|work| {
        work.target == target && version(&entry.path).is_ok_and(|version| version == work.version)
    });
    let mut work = match kept {
        Some(work) => work,
        None => {
            let path = entry.path.clone();
            tokio::task::spawn_blocking(move || Work::open(&path, target)).await??
        }
    };
    let mut attempt = Attempt {
        app,
        batch,
        entry,
        quality,
        slots: Arc::new(Semaphore::new(RENDERS)),
        renders: JoinSet::new(),
        failed: BTreeMap::new(),
    };
    let mut result = attempt.translate(&mut work, &config).await;
    if let Some(id) = batch.control.lock().run.take() {
        app.pipeline.stop_run(id);
    }
    while let Some(render) = attempt.renders.join_next().await {
        attempt.rendered(&mut work, render?);
    }
    // What a stopped run had started reads the chapter until it ends.
    while Arc::strong_count(&work.chapter.session) > 1 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if result.is_ok() {
        result = match attempt.failure() {
            Some(failure) => Err(failure),
            None => {
                if batch.translate_names && work.title.is_none() && batch.ready().await {
                    work.title = title(app, batch, entry, config).await;
                }
                export(batch, &work, entry).await
            }
        };
    }
    if let Err(error) = result {
        state.unfinished.lock().insert(entry.path.clone(), work);
        return Err(error);
    }
    Ok(match &work.title {
        Some(title) => batch.queue.lock().rename(&entry.output, title),
        None => entry.output.clone(),
    })
}

/// The chapter's name translated, or none if that failed: the chapter then
/// keeps its own rather than going without its pages.
async fn title(
    app: &App,
    batch: &BatchRun,
    entry: &WorkItem,
    config: PipelineConfig,
) -> Option<String> {
    let name = entry.path.file_stem()?.to_string_lossy().into_owned();
    let title = app.pipeline.title(name, config).await;
    if batch.translate_last {
        app.pipeline.unload_idle();
    }
    title
        .inspect_err(|error| tracing::warn!("a chapter's name wasn't translated: {error:#}"))
        .ok()
}

/// One try at a chapter.
struct Attempt<'a> {
    app: &'a App,
    batch: &'a Arc<BatchRun>,
    entry: &'a WorkItem,
    quality: u8,
    /// A permit for each page rendering.
    slots: Arc<Semaphore>,
    /// Each page's place, and how its render went.
    renders: JoinSet<(usize, Result<()>)>,
    /// Why pages failed, by their places; the others go on.
    failed: BTreeMap<usize, String>,
}

impl Attempt<'_> {
    /// Runs the stages `work` lacks, and renders each page once it's done.
    async fn translate(&mut self, work: &mut Work, config: &PipelineConfig) -> Result<()> {
        if !self.batch.ready().await {
            bail!("batch stopped");
        }
        let name = self.entry.path.file_name().unwrap_or_default();
        self.batch.tell(BatchEvent::ChapterStarted {
            path: self.entry.path.clone(),
            name: name.to_string_lossy().into_owned(),
            pages: work.pages.len(),
        });
        for page in 0..work.pages.len() {
            if work.done(page) && !work.rendered.contains(&page) {
                self.render(work, page);
            }
        }
        let (left, stages) = work.left();
        if left.is_empty() {
            return Ok(());
        }
        work.finished
            .retain(|(stage, page)| !(stages.contains(stage) && left.contains(page)));
        for stage in STAGES {
            self.progress(work, &HashSet::new(), stage);
        }
        if !self.batch.translate_last {
            return self.run(work, &left, stages, config, true).await;
        }
        let (last, first): (BTreeSet<_>, BTreeSet<_>) = stages
            .into_iter()
            .partition(|&stage| stage == Stage::Translate);
        if !first.is_empty() {
            self.run(work, &left, first, config, true).await?;
        }
        let ready: Vec<usize> = left
            .into_iter()
            .filter(|&page| {
                STAGES.into_iter().all(|stage| {
                    stage == Stage::Translate || work.finished.contains(&(stage, page))
                })
            })
            .collect();
        if ready.is_empty() || last.is_empty() {
            return Ok(());
        }
        // The translator has the device to itself, then leaves it to the next
        // chapter's detector.
        self.app.pipeline.unload_idle();
        let result = self.run(work, &ready, last, config, false).await;
        let project = work.chapter.session.lock().id();
        self.app.pipeline.close(project);
        self.app.pipeline.unload_idle();
        result
    }

    /// Runs `stages` on `pages`, and renders each page it finishes.
    async fn run(
        &mut self,
        work: &mut Work,
        pages: &[usize],
        stages: BTreeSet<Stage>,
        config: &PipelineConfig,
        independent: bool,
    ) -> Result<()> {
        let mut active = HashSet::new();
        let id = {
            let mut control = self.batch.control.lock();
            ensure!(!self.batch.stopped.load(Ordering::Acquire), "batch stopped");
            let id = self.app.pipeline.run(
                work.chapter.session.clone(),
                Request {
                    target: Target::Pages(pages.iter().map(|&page| work.pages[page]).collect()),
                    stages,
                    independent,
                    config: Some(config.clone()),
                },
            )?;
            if control.paused {
                drop(self.app.pipeline.pause(id));
            }
            control.run = Some(id);
            id
        };
        let mut told = 0;
        loop {
            let events = self
                .app
                .pipeline
                .history(id, Duration::from_millis(500))
                .await?;
            for event in &events[told..] {
                match event {
                    Event::Queued { .. } => {}
                    Event::Started { page, stage, .. } => {
                        active.insert((*stage, work.place(*page)?));
                        self.progress(work, &active, *stage);
                    }
                    Event::Finished { page, stage, .. } => {
                        let page = work.place(*page)?;
                        active.remove(&(*stage, page));
                        work.finished.insert((*stage, page));
                        self.progress(work, &active, *stage);
                        if work.done(page) {
                            self.render(work, page);
                        }
                    }
                    Event::Failed {
                        page,
                        stage,
                        reason,
                        ..
                    } => {
                        let page = work.place(*page)?;
                        active.remove(&(*stage, page));
                        self.progress(work, &active, *stage);
                        self.failed.insert(page, reason.clone());
                    }
                    Event::Ended { outcome, .. } => {
                        self.batch.control.lock().run = None;
                        match outcome {
                            Outcome::Done => {}
                            Outcome::Stopped => bail!("batch stopped"),
                            Outcome::Failed { page, reason, .. } => {
                                self.failed.insert(work.place(*page)?, reason.clone());
                            }
                        }
                        return Ok(());
                    }
                }
            }
            told = events.len();
            while let Some(render) = self.renders.try_join_next() {
                self.rendered(work, render?);
            }
        }
    }

    fn progress(&self, work: &Work, active: &HashSet<(Stage, usize)>, stage: Stage) {
        let count = |pages: &HashSet<(Stage, usize)>| {
            pages.iter().filter(|(other, _)| *other == stage).count()
        };
        self.batch.tell(BatchEvent::ChapterProgress {
            path: self.entry.path.clone(),
            completed_pages: count(&work.finished),
            active_pages: count(active),
            total_pages: work.pages.len(),
            completed_steps: work.finished.len(),
            total_steps: work.pages.len() * STAGES.len(),
            stage,
        });
    }

    /// Renders a page beside the stages still running.
    fn render(&mut self, work: &Work, page: usize) {
        let (batch, chapter) = (self.batch.clone(), work.chapter.clone());
        let (id, renderer) = (work.pages[page], self.app.renderer.clone());
        let (slots, quality) = (self.slots.clone(), self.quality);
        let staging = work.staging.path().to_owned();
        self.renders.spawn(async move {
            let _slot = slots.acquire_owned().await;
            let render = tokio::task::spawn_blocking(move || {
                batch.ready_export()?;
                chapter.render_page(&renderer, id, page, quality, &staging)
            });
            (page, render.await.unwrap_or_else(|error| Err(error.into())))
        });
    }

    fn rendered(&mut self, work: &mut Work, (page, result): (usize, Result<()>)) {
        if let Err(error) = result {
            self.failed.insert(page, format!("{error:#}"));
            return;
        }
        work.rendered.insert(page);
        self.batch.tell(BatchEvent::ChapterRendered {
            path: self.entry.path.clone(),
            completed_pages: work.rendered.len(),
            total_pages: work.pages.len(),
        });
    }

    /// Every page's failure, a line each.
    fn failure(&self) -> Option<anyhow::Error> {
        let lines: Vec<String> = self
            .failed
            .iter()
            .map(|(page, reason)| format!("Page {}: {reason}", page + 1))
            .collect();
        (!lines.is_empty()).then(|| anyhow::anyhow!(lines.join("\n")))
    }
}

/// Writes the chapter's archive once every page is rendered.
async fn export(batch: &Arc<BatchRun>, work: &Work, entry: &WorkItem) -> Result<()> {
    ensure!(
        work.rendered.len() == work.pages.len(),
        "not all chapter pages were rendered"
    );
    if !batch.ready().await {
        bail!("batch stopped");
    }
    batch.tell(BatchEvent::ChapterExporting {
        path: entry.path.clone(),
    });
    let (batch, chapter) = (batch.clone(), work.chapter.clone());
    let staging = work.staging.path().to_owned();
    let (output, overwrite) = (entry.output.clone(), entry.overwrite);
    tokio::task::spawn_blocking(move || {
        chapter.publish(
            &staging,
            &output,
            overwrite,
            || batch.ready_export(),
            |temporary, output, overwrite| batch.publish(temporary, output, overwrite),
        )
    })
    .await?
}

#[tauri::command]
#[specta::specta]
pub fn append_batch(
    state: State<'_, BatchState>,
    id: String,
    chapters: Vec<BatchEntry>,
) -> std::result::Result<(), Error> {
    let run = current(&state, &id)?;
    let mut queue = run.queue.lock();
    queue.append(chapters)?;
    run.tell(BatchEvent::QueueChanged {
        paths: queue.paths(),
    });
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn reorder_batch(
    state: State<'_, BatchState>,
    id: String,
    path: PathBuf,
    before: Option<PathBuf>,
) -> std::result::Result<(), Error> {
    let run = current(&state, &id)?;
    let mut queue = run.queue.lock();
    queue.reorder(&path, before.as_deref())?;
    run.tell(BatchEvent::QueueChanged {
        paths: queue.paths(),
    });
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn remove_batch(
    state: State<'_, BatchState>,
    id: String,
    path: PathBuf,
) -> std::result::Result<(), Error> {
    let run = current(&state, &id)?;
    let mut queue = run.queue.lock();
    queue.remove(&path)?;
    run.tell(BatchEvent::QueueChanged {
        paths: queue.paths(),
    });
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn retry_batch(
    state: State<'_, BatchState>,
    id: String,
    path: PathBuf,
) -> std::result::Result<(), Error> {
    let run = current(&state, &id)?;
    let mut queue = run.queue.lock();
    queue.retry(&path)?;
    run.tell(BatchEvent::ChapterQueued { path });
    run.tell(BatchEvent::QueueChanged {
        paths: queue.paths(),
    });
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn pause_batch(
    app: State<'_, Arc<App>>,
    state: State<'_, BatchState>,
    id: String,
) -> std::result::Result<bool, Error> {
    let run = current(&state, &id)?;
    let wait = {
        let mut control = run.control.lock();
        control.paused = true;
        control.run.map(|id| app.pipeline.pause(id))
    };
    if let Some(wait) = wait {
        let _ = wait.await;
    }
    Ok(!run.stopped.load(Ordering::Acquire) && run.control.lock().paused)
}

#[tauri::command]
#[specta::specta]
pub fn resume_batch(
    app: State<'_, Arc<App>>,
    state: State<'_, BatchState>,
    id: String,
) -> std::result::Result<(), Error> {
    let run = current(&state, &id)?;
    {
        let mut control = run.control.lock();
        control.paused = false;
        if let Some(id) = control.run {
            app.pipeline.resume(id);
        }
    }
    run.wake.notify_one();
    run.export_wake.notify_all();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn stop_batch(app: State<'_, Arc<App>>, state: State<'_, BatchState>) {
    if let Some(run) = state.active.lock().clone() {
        let control = run.control.lock();
        run.stopped.store(true, Ordering::Release);
        if let Some(id) = control.run {
            app.pipeline.stop_run(id);
        }
        drop(control);
        run.wake.notify_one();
        run.export_wake.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    #[test]
    fn a_retry_does_only_what_is_left() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("chapter.cbz");
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2).write_to(&mut png, image::ImageFormat::Png)?;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path)?);
        for name in ["1.png", "2.png", "3.png"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(png.get_ref())?;
        }
        zip.finish()?;
        let mut work = Work::open(&path, "en-US".to_owned())?;
        assert_eq!(work.left(), (vec![0, 1, 2], STAGES.into()));
        work.finished = STAGES.map(|stage| (stage, 0)).into();
        for stage in [Stage::Detect, Stage::Recognize, Stage::Inpaint] {
            work.finished.extend([(stage, 1), (stage, 2)]);
        }
        assert_eq!(work.left(), (vec![1, 2], [Stage::Translate].into()));
        work.finished.remove(&(Stage::Inpaint, 2));
        assert_eq!(
            work.left(),
            (vec![1, 2], [Stage::Inpaint, Stage::Translate].into())
        );
        Ok(())
    }
}
