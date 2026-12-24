#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::color::Rgba;
use rustle_jobs::{Outcome, State, StepRecord, StepState};
use rustle_term::{Block, Palette};

use super::super::{RunHandle, RunNotice, RunSpec};

pub const PATIENCE: Duration = Duration::from_secs(20);

pub fn palette() -> Palette {
    Palette {
        ansi: [Rgba::from_hex(0x808080); 16],
        foreground: Rgba::from_hex(0xE8EAED),
        background: Rgba::from_hex(0x0A0C0F),
        cursor: Rgba::from_hex(0x1597C1),
        link: Rgba::from_hex(0x3DB6E0),
    }
}

pub struct Watch {
    pub handle: RunHandle,
    receiver: Receiver<RunNotice>,
    pub notices: Vec<RunNotice>,
}

impl Watch {
    pub fn start(spec: RunSpec) -> Self {
        let (sender, receiver) = mpsc::channel();
        let handle = RunHandle::start(
            spec,
            Box::new(move |notice| {
                sender.send(notice).ok();
            }),
        )
        .unwrap();
        Self {
            handle,
            receiver,
            notices: Vec::new(),
        }
    }

    pub fn wait(&mut self, wanted: impl Fn(&RunNotice) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let notice = self
                .receiver
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("timed out; got {:?}", self.states()));
            let found = wanted(&notice);
            self.notices.push(notice);
            if found {
                return;
            }
        }
    }

    pub fn wait_state(&mut self, wanted: impl Fn(&State) -> bool) {
        self.wait(|notice| matches!(notice, RunNotice::Changed(state) if wanted(state)));
    }

    pub fn outcome(&mut self) -> Outcome {
        self.wait(|notice| matches!(notice, RunNotice::Finished(_)));
        match self.notices.last() {
            Some(RunNotice::Finished(outcome)) => outcome.clone(),
            _ => unreachable!(),
        }
    }

    pub fn states(&self) -> Vec<State> {
        self.notices
            .iter()
            .filter_map(|notice| match notice {
                RunNotice::Changed(state) => Some(state.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn records(&self) -> Vec<(StepRecord, Option<Block>)> {
        self.notices
            .iter()
            .filter_map(|notice| match notice {
                RunNotice::Step { record, block } => Some((record.clone(), block.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn blocks(&self) -> Vec<Block> {
        self.records()
            .into_iter()
            .filter_map(|(_, block)| block)
            .collect()
    }

    pub fn live_count(&self, prefix: &str) -> usize {
        self.handle
            .terminal()
            .lock()
            .live_lines()
            .iter()
            .filter(|line| line.starts_with(prefix))
            .count()
    }
}

pub fn lines(block: &Block) -> Vec<String> {
    block
        .lines
        .iter()
        .map(|line| line.text().to_string())
        .collect()
}

pub fn summary(watch: &Watch) -> Vec<(usize, u8, Option<i32>, StepState)> {
    watch
        .records()
        .iter()
        .map(|(record, _)| {
            let result = record.result;
            (result.step, result.attempt, result.exit, result.state)
        })
        .collect()
}

pub fn wait_until(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn running(step: usize) -> impl Fn(&State) -> bool {
    move |state| matches!(state, State::Running { step: current, .. } if *current == step)
}
