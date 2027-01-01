//! Makes chunk packets on other threads, each only once however many players wait.

use super::{ChunkPos, World};
use crate::net::versions::Version;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::Semaphore;

/// Threads that work on the queue at the same time, at most. Smaller computers use half
/// of what they have, so that the game goes on next to it.
const WORKERS: usize = 4;

/// The version a packet is for, or nothing if only the blocks are needed.
type Job = (Option<&'static Version>, ChunkPos);

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// By protocol index and position: closed once the packet is made.
    waiting: HashMap<(Option<usize>, ChunkPos), Arc<Semaphore>>,
    workers: usize,
}

fn key((v, at): Job) -> (Option<usize>, ChunkPos) {
    (v.map(Version::index), at)
}

pub struct Maker {
    world: Arc<World>,
    queue: Mutex<Queue>,
    workers: usize,
}

impl Maker {
    pub fn new(world: Arc<World>) -> Arc<Self> {
        Arc::new(Self {
            world,
            queue: Mutex::default(),
            workers: std::thread::available_parallelism()
                .map_or(1, |n| (n.get() / 2).clamp(1, WORKERS)),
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
        self.queue((Some(v), at))
    }

    /// Has a chunk's blocks loaded or made, for [`World::in_memory`].
    pub fn load(self: &Arc<Self>, at: ChunkPos) {
        self.queue((None, at));
    }

    fn queue(self: &Arc<Self>, job: Job) -> Arc<Semaphore> {
        let mut q = self.lock();
        if let Some(done) = q.waiting.get(&key(job)) {
            return done.clone();
        }
        let done = Arc::new(Semaphore::new(0));
        q.waiting.insert(key(job), done.clone());
        if job.0.is_none() {
            // Someone is standing there already.
            q.jobs.push_front(job);
        } else {
            q.jobs.push_back(job);
        }
        if q.workers < self.workers {
            q.workers += 1;
            let maker = self.clone();
            tokio::task::spawn_blocking(move || maker.work());
        }
        done
    }

    fn work(&self) {
        loop {
            let job = {
                let mut q = self.lock();
                let Some(job) = q.jobs.pop_front() else {
                    q.workers -= 1;
                    q.jobs = VecDeque::new();
                    return;
                };
                job
            };
            match job {
                (Some(v), at) => drop(self.world.encode(v, at)),
                (None, at) => drop(self.world.chunk(at)),
            }
            if let Some(done) = self.lock().waiting.remove(&key(job)) {
                done.close();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::versions;
    use crate::world::generate::Hills;

    #[tokio::test]
    async fn many_waiters_get_every_chunk() {
        let world = Arc::new(World::new(Box::new(Hills(3)), Some(256)));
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
