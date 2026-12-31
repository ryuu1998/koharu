//! The task that owns the runs, so nothing is locked. It admits ready jobs
//! while a permit for a page in flight is free, each a Tokio task in one
//! `JoinSet`, and hears how each went from it, a panic included. Calls wait
//! for the GPU thread in its own line, by priority. The stages are known here
//! only by `Stage` and by the model `stages::key` names.

mod run;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use koharu_scene::{PageId, ProjectId};
use parking_lot::RwLock;
use petgraph::{Direction::Incoming, stable_graph::NodeIndex};
use tokio::{
    runtime::Handle,
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::{self, JoinError, JoinSet},
    time::{self, Instant},
};

use self::run::Job;
pub(crate) use self::run::{Plan, Run};
use crate::{
    Event, Outcome, PipelineConfig, RunId, Stage,
    event::Events,
    gpu::{Gpu, Key, Turn},
    stages::{
        self, Failed, Inputs, Member, Task,
        translate::{self, Conversations},
    },
};

/// Pages admitted and not yet written: one reading its input, one on the
/// GPU, one writing its result, so the CPU works beside the GPU while few
/// pages are held.
const AHEAD: usize = 3;
/// The most pages one recognition call reads.
const RECOGNIZE_PAGES: usize = 8;
/// The most pages an independent run has a hosted model translate at once.
const HOSTED_PAGES: usize = 6;
/// How long a model no setting uses, one a run brought as Generative Fill's
/// does, stays after a run last ended, as Ollama keeps a model five minutes
/// after its last request, so filling again doesn't load it again.
const KEEP: Duration = Duration::from_secs(5 * 60);

pub(crate) enum Command {
    Run(Run),
    /// Stops one run, or every run.
    Stop(Option<RunId>),
    Pause(RunId, oneshot::Sender<()>),
    Resume(RunId),
    Unload,
    /// Unload, unless a run is left.
    UnloadIdle,
    /// The settings changed: unload what nothing uses now.
    Settle,
    Close(ProjectId),
    /// Translates a chapter's file name.
    Title(
        String,
        Box<PipelineConfig>,
        oneshot::Sender<anyhow::Result<String>>,
    ),
}

/// How a run is asked for, as BigQuery runs a job interactive or batch: an
/// interactive run, on blocks or an area, goes ahead of a batch run on pages.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Mode {
    Interactive,
    Batch,
}

/// A job's place in line; the smallest goes first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Priority {
    mode: Mode,
    run: RunId,
    page: usize,
    stage: Stage,
}

/// A ready job: its run's place among the runs, and its node.
#[derive(Clone, Copy)]
struct Candidate {
    run: usize,
    job: NodeIndex,
    stage: Stage,
    priority: Priority,
}

/// A running task's stage, its jobs, and the page it fails on.
struct Running {
    stage: Stage,
    jobs: Vec<(RunId, NodeIndex)>,
    page: PageId,
}

pub(crate) struct Scheduler {
    commands: mpsc::UnboundedReceiver<Command>,
    events: Events,
    gpu: Gpu,
    config: Arc<RwLock<PipelineConfig>>,
    /// In the order they were asked for.
    runs: Vec<Run>,
    /// A permit for each page in flight, which its task holds.
    ahead: Arc<Semaphore>,
    tasks: JoinSet<anyhow::Result<()>>,
    running: HashMap<task::Id, Running>,
    conversations: Conversations,
    /// When the models no setting uses leave: `KEEP` after a run last ended.
    idle: Option<Instant>,
}

impl Scheduler {
    /// Starts the scheduler and the GPU thread. They end when every sender
    /// the pipeline holds drops.
    pub(crate) fn spawn(
        config: Arc<RwLock<PipelineConfig>>,
        events: Events,
    ) -> mpsc::UnboundedSender<Command> {
        let (sender, commands) = mpsc::unbounded_channel();
        let scheduler = Self {
            commands,
            events,
            gpu: Gpu::spawn(Handle::current()),
            config,
            runs: Vec::new(),
            ahead: Arc::new(Semaphore::new(AHEAD)),
            tasks: JoinSet::new(),
            running: HashMap::new(),
            conversations: Conversations::default(),
            idle: None,
        };
        tokio::spawn(scheduler.run());
        sender
    }

    async fn run(mut self) {
        loop {
            tokio::select! {
                command = self.commands.recv() => match command {
                    Some(command) => self.handle(command),
                    None => break,
                },
                Some(joined) = self.tasks.join_next_with_id() => self.done(joined),
                () = time::sleep_until(self.idle.unwrap_or_else(Instant::now)),
                    if self.idle.is_some() =>
                {
                    self.idle = None;
                    self.settle();
                }
            }
            self.admit();
            self.tell_paused();
        }
        // The pipeline is gone: what's running stops, and nothing is written.
        for run in &self.runs {
            run.cancel.cancel();
        }
        while self.tasks.join_next().await.is_some() {}
    }

    fn emit(&self, event: Event) {
        self.events.send(event);
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Run(run) if run.graph.node_count() == 0 => self.emit(Event::Ended {
                run: run.id,
                outcome: Outcome::Done,
            }),
            Command::Run(run) => self.runs.push(run),
            Command::Stop(only) => {
                // Each task's call waiting for the GPU is dropped unrun.
                let stopped = self
                    .runs
                    .extract_if(.., |run| only.is_none_or(|only| only == run.id))
                    .collect::<Vec<_>>();
                for run in stopped {
                    run.cancel.cancel();
                    self.emit(Event::Ended {
                        run: run.id,
                        outcome: Outcome::Stopped,
                    });
                }
                self.rest();
            }
            Command::Pause(id, resting) => {
                if let Some(run) = self.runs.iter_mut().find(|run| run.id == id) {
                    run.paused.get_or_insert_default().push(resting);
                }
            }
            Command::Resume(id) => {
                if let Some(run) = self.runs.iter_mut().find(|run| run.id == id) {
                    run.paused = None;
                }
            }
            Command::UnloadIdle if !self.runs.is_empty() => {}
            Command::Unload | Command::UnloadIdle => self
                .gpu
                .run(Turn::Upkeep, |models| models.retain(&HashSet::new())),
            Command::Settle => self.settle(),
            Command::Close(project) => self.conversations.close(project),
            Command::Title(title, config, translated) => {
                let gpu = self.gpu.clone();
                tokio::spawn(async move {
                    let title = stages::translate::title(&gpu, &config, title).await;
                    let _ = translated.send(title);
                });
            }
        }
    }

    fn done(&mut self, joined: Result<(task::Id, anyhow::Result<()>), JoinError>) {
        let (id, result) = joined.unwrap_or_else(|error| (error.id(), Err(error.into())));
        let task = self
            .running
            .remove(&id)
            .expect("every task is recorded when it starts");
        let runs = self.runs.len();
        match result {
            Ok(()) => self.leave(&task, None),
            Err(error) => {
                let reason = format!("{} failed: {error:#}", task.stage);
                match error.is::<Failed>() {
                    true => self.leave(&task, Some(&reason)),
                    false => self.fail(&task, &reason),
                }
            }
        }
        if self.runs.len() < runs {
            self.rest();
        }
    }

    /// `task`'s jobs leave their runs, finished or failed for `reason`, and a
    /// run ends with its last.
    fn leave(&mut self, task: &Running, reason: Option<&str>) {
        for mut run in std::mem::take(&mut self.runs) {
            for &(id, job) in &task.jobs {
                if id == run.id
                    && let Some(Job { page, stage, .. }) = run.graph.remove_node(job)
                {
                    let run = id;
                    self.emit(match reason {
                        None => Event::Finished { run, page, stage },
                        Some(reason) => Event::Failed {
                            run,
                            page,
                            stage,
                            reason: reason.to_owned(),
                        },
                    });
                }
            }
            if run.graph.node_count() == 0 {
                self.emit(Event::Ended {
                    run: run.id,
                    outcome: Outcome::Done,
                });
            } else {
                self.runs.push(run);
            }
        }
    }

    /// The runs `task` worked for end, failed for `reason`.
    fn fail(&mut self, task: &Running, reason: &str) {
        for run in std::mem::take(&mut self.runs) {
            if task.jobs.iter().any(|&(id, _)| id == run.id) {
                run.cancel.cancel();
                self.emit(Event::Ended {
                    run: run.id,
                    outcome: Outcome::Failed {
                        page: task.page,
                        stage: task.stage,
                        reason: reason.to_owned(),
                    },
                });
            } else {
                self.runs.push(run);
            }
        }
    }

    /// Tells who paused a run once nothing of it is running.
    fn tell_paused(&mut self) {
        for run in &mut self.runs {
            if run.running(|_| true) == 0
                && let Some(waiting) = &mut run.paused
            {
                for resting in waiting.drain(..) {
                    let _ = resting.send(());
                }
            }
        }
    }

    /// A run ended: the models no setting uses leave `KEEP` from now, and
    /// libtorch's cache now, if no run is left.
    fn rest(&mut self) {
        self.idle = Some(Instant::now() + KEEP);
        if self.runs.is_empty() {
            self.gpu.empty_cache();
        }
    }

    /// Unloads the models neither the settings nor a queued run use, once
    /// the GPU's current call ends.
    fn settle(&self) {
        let mut wanted: HashSet<Key> = stages::chosen(&self.config.read()).collect();
        for run in &self.runs {
            wanted.extend(stages::chosen(&run.config));
            if run.independent
                && let Some(key) = stages::key(Stage::Translate, &run.config)
            {
                wanted.insert(translate::apart(&key));
            }
        }
        self.gpu
            .run(Turn::Upkeep, move |models| models.retain(&wanted));
    }

    /// The ready jobs not yet started, of runs that aren't paused. A project's
    /// translation isn't ready while another holds its conversation, nor an
    /// independent run's while as many as its model takes at once are out.
    fn ready(&self) -> Vec<Candidate> {
        self.runs
            .iter()
            .enumerate()
            .filter(|(_, run)| run.paused.is_none())
            .flat_map(|(at, run)| {
                let busy = match run.independent {
                    true => {
                        let most = match stages::key(Stage::Translate, &run.config) {
                            Some(_) => translate::PAGES,
                            None => HOSTED_PAGES,
                        };
                        run.running(|job| job.stage == Stage::Translate) >= most
                    }
                    false => self.conversations.busy(run.project),
                };
                run.graph.externals(Incoming).filter_map(move |job| {
                    let node = &run.graph[job];
                    if node.running || (busy && node.stage == Stage::Translate) {
                        return None;
                    }
                    Some(Candidate {
                        run: at,
                        job,
                        stage: node.stage,
                        priority: Priority {
                            mode: run.mode,
                            run: run.id,
                            page: node.index,
                            stage: node.stage,
                        },
                    })
                })
            })
            .collect()
    }

    fn admit(&mut self) {
        loop {
            let ready = self.ready();
            // A stage with no model of Koharu's to load, a hosted
            // translation, doesn't wait for the GPU, and an independent run's
            // pages are counted by `ready`, so neither is counted among the
            // pages in flight.
            let uncounted = ready
                .iter()
                .filter(|candidate| {
                    let run = &self.runs[candidate.run];
                    candidate.stage == Stage::Translate
                        && (run.independent || stages::key(candidate.stage, &run.config).is_none())
                })
                .min_by_key(|candidate| candidate.priority);
            if let Some(&uncounted) = uncounted {
                self.start(vec![uncounted], None);
                continue;
            }
            let Some(&first) = ready.iter().min_by_key(|candidate| candidate.priority) else {
                return;
            };
            let Ok(permit) = Arc::clone(&self.ahead).try_acquire_owned() else {
                return;
            };
            let mut chosen = vec![first];
            if first.stage == Stage::Recognize {
                let model = stages::key(first.stage, &self.runs[first.run].config);
                let mut others: Vec<Candidate> = ready
                    .iter()
                    .filter(|other| {
                        other.stage == Stage::Recognize
                            && other.priority != first.priority
                            && stages::key(other.stage, &self.runs[other.run].config) == model
                    })
                    .copied()
                    .collect();
                others.sort_by_key(|other| other.priority);
                chosen.extend(others.into_iter().take(RECOGNIZE_PAGES - 1));
            }
            self.start(chosen, Some(permit));
        }
    }

    fn start(&mut self, chosen: Vec<Candidate>, permit: Option<OwnedSemaphorePermit>) {
        let members: Vec<Member> = chosen
            .iter()
            .map(|candidate| {
                let run = &mut self.runs[candidate.run];
                let job = &mut run.graph[candidate.job];
                job.running = true;
                Member {
                    run: run.id,
                    job: candidate.job,
                    page: job.page,
                    index: job.index,
                    blocks: job.blocks.clone(),
                    session: Arc::clone(&run.session),
                    cancel: run.cancel.clone(),
                    started: Default::default(),
                }
            })
            .collect();
        let first = chosen[0];
        let run = &self.runs[first.run];
        let inputs = Inputs {
            config: Arc::clone(&run.config),
            area: run.area.clone(),
            conversation: (first.stage == Stage::Translate).then(|| {
                if run.independent {
                    return Conversations::alone();
                }
                self.conversations
                    .lock(run.project)
                    .expect("a translation is ready only while its conversation is free")
            }),
        };
        let running = Running {
            stage: first.stage,
            jobs: members
                .iter()
                .map(|member| (member.run, member.job))
                .collect(),
            page: members[0].page,
        };
        let task = Task {
            stage: first.stage,
            members,
            priority: first.priority,
            gpu: self.gpu.clone(),
            events: self.events.clone(),
        };
        let handle = self.tasks.spawn(async move {
            // The page leaves the flight when its task ends, however it ends.
            let _permit = permit;
            stages::run(task, inputs).await
        });
        self.running.insert(handle.id(), running);
    }
}

#[cfg(test)]
mod tests {
    use koharu_scene::{Edit, Meta, Session};
    use serde_json::json;

    use super::*;

    /// An independent run translating `pages` blank pages, which nothing
    /// admits, in a folder removed with it.
    fn translating(pages: usize) -> anyhow::Result<(tempfile::TempDir, Scheduler)> {
        let dir = tempfile::tempdir()?;
        let mut session = Session::create(dir.path().join("test.khr"), Meta::default())?;
        session.apply(Edit {
            label: "test".to_owned(),
            ops: (0..pages)
                .map(|index| {
                    serde_json::from_value(json!({
                        "op": "add_page", "index": index, "size": {"width": 100, "height": 100},
                    }))
                })
                .collect::<Result<_, _>>()?,
        })?;
        let project = session.project();
        let stages = [Stage::Translate].into();
        let run = Run::new(
            RunId(0),
            Arc::new(parking_lot::Mutex::new(session)),
            project.id(),
            PipelineConfig::default(),
            Plan::new(&project, &crate::Target::Project, &stages)?,
            &stages,
            true,
        );
        let scheduler = Scheduler {
            commands: mpsc::unbounded_channel().1,
            events: Events::new(),
            gpu: Gpu::spawn(Handle::current()),
            config: Arc::default(),
            runs: vec![run],
            ahead: Arc::new(Semaphore::new(AHEAD)),
            tasks: JoinSet::new(),
            running: HashMap::new(),
            conversations: Conversations::default(),
            idle: None,
        };
        Ok((dir, scheduler))
    }

    #[tokio::test]
    async fn an_independent_run_translates_as_many_pages_as_its_model_takes() -> anyhow::Result<()>
    {
        let (_dir, mut scheduler) = translating(8)?;
        assert_eq!(scheduler.ready().len(), 8);
        let jobs: Vec<_> = scheduler.runs[0].graph.node_indices().collect();
        for &job in &jobs[..translate::PAGES] {
            scheduler.runs[0].graph[job].running = true;
        }
        assert!(scheduler.ready().is_empty());
        scheduler.runs[0].graph.remove_node(jobs[0]);
        assert_eq!(scheduler.ready().len(), 8 - translate::PAGES);
        Ok(())
    }

    #[tokio::test]
    async fn a_paused_run_answers_once_what_it_started_is_done() -> anyhow::Result<()> {
        let (_dir, mut scheduler) = translating(2)?;
        let job = scheduler.runs[0]
            .graph
            .node_indices()
            .next()
            .expect("a job");
        scheduler.runs[0].graph[job].running = true;
        let (sender, mut resting) = oneshot::channel();
        scheduler.handle(Command::Pause(RunId(0), sender));
        scheduler.tell_paused();
        assert!(scheduler.ready().is_empty());
        assert!(resting.try_recv().is_err());
        scheduler.runs[0].graph.remove_node(job);
        scheduler.tell_paused();
        resting.await?;
        scheduler.handle(Command::Resume(RunId(0)));
        assert_eq!(scheduler.ready().len(), 1);
        Ok(())
    }

    #[test]
    fn interactive_runs_go_first_then_the_oldest_page_in_stage_order() {
        let pages = Priority {
            mode: Mode::Batch,
            run: RunId(0),
            page: 0,
            stage: Stage::Detect,
        };
        let interactive = Priority {
            mode: Mode::Interactive,
            run: RunId(1),
            page: 3,
            stage: Stage::Translate,
        };
        let later = Priority { page: 1, ..pages };
        let next_stage = Priority {
            stage: Stage::Recognize,
            ..pages
        };
        assert!(interactive < pages && pages < next_stage && next_stage < later);
    }
}
