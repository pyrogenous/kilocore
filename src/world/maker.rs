//! Makes chunk packets on other threads, each only once however many players wait.

use super::{ChunkPos, World};
use crate::net::versions::Version;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::Semaphore;

/// Threads that work on the queue at the same time.
const WORKERS: usize = 2;

type Job = (&'static Version, ChunkPos);

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// By protocol index and position: closed once the packet is made.
    waiting: HashMap<(usize, ChunkPos), Arc<Semaphore>>,
    workers: usize,
}

pub struct Maker {
    world: Arc<World>,
    queue: Mutex<Queue>,
}

impl Maker {
    pub fn new(world: Arc<World>) -> Arc<Self> {
        Arc::new(Self {
            world,
            queue: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has a chunk's packet made for [`World::ready`]. What it returns is closed when
    /// that is done.
    ///
    /// A worker goes from one chunk to the next by itself: with a busy runtime it could
    /// take long until a player's task gets to start the next one.
    pub fn request(self: &Arc<Self>, v: &'static Version, at: ChunkPos) -> Arc<Semaphore> {
        let mut q = self.lock();
        if let Some(done) = q.waiting.get(&(v.index(), at)) {
            return done.clone();
        }
        let done = Arc::new(Semaphore::new(0));
        q.waiting.insert((v.index(), at), done.clone());
        q.jobs.push_back((v, at));
        if q.workers < WORKERS {
            q.workers += 1;
            let maker = self.clone();
            tokio::task::spawn_blocking(move || maker.work());
        }
        done
    }

    fn work(&self) {
        loop {
            let (v, at) = {
                let mut q = self.lock();
                let Some(job) = q.jobs.pop_front() else {
                    q.workers -= 1;
                    q.jobs = VecDeque::new();
                    return;
                };
                job
            };
            self.world.encode(v, at);
            if let Some(done) = self.lock().waiting.remove(&(v.index(), at)) {
                done.close();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::versions;
    use crate::world::generate::Noise;

    #[tokio::test]
    async fn many_waiters_get_every_chunk() {
        let world = Arc::new(World::new(Box::new(Noise::new(3)), Some(256)));
        let maker = Maker::new(world.clone());
        let mut tasks = tokio::task::JoinSet::new();
        for i in 0..60 {
            let (world, maker) = (world.clone(), maker.clone());
            tasks.spawn(async move {
                let v = versions::get(775 + i % 3).unwrap();
                for x in 0..5 {
                    while world.ready(v, (x, 0)).is_none() {
                        _ = maker.request(v, (x, 0)).acquire().await;
                    }
                }
            });
        }
        tasks.join_all().await;
        assert_eq!(world.cached().0, 5);
        let q = maker.lock();
        assert!(q.waiting.is_empty() && q.jobs.is_empty());
    }
}
