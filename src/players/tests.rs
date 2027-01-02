use super::*;
use crate::net::buf::Reader;
use crate::net::packets::split_id;
use std::collections::HashSet;

fn new_players(max: i32) -> Players {
    let world = World::flat();
    Players::new(max, Some(256), 2, world, &["Admin".into()]).with_features(Features::QUIET)
}

fn players(max: i32) -> Arc<Players> {
    Arc::new(new_players(max))
}

fn pose(x: f64, z: f64) -> Pose {
    Pose {
        pos: pkt::to_fixed([x, -60.0, z]),
        yaw: 0,
        pitch: 0,
        on_ground: true,
    }
}

fn join_as(p: &Arc<Players>, name: &str, uuid: u128, protocol: i32, at: Pose) -> Membership {
    let profile = Profile {
        uuid,
        name: name.into(),
        properties: Vec::new(),
    };
    let v = versions::get(protocol).unwrap();
    let saved = p.world.save().player(uuid).map(Box::new);
    p.join(
        p.next_entity_id(),
        profile,
        v,
        GameMode::Creative,
        at,
        0,
        saved,
    )
}

fn join(p: &Arc<Players>, name: &str, at: Pose) -> Membership {
    let uuid = name.bytes().fold(1, |a, b| a * 256 + b as u128);
    join_as(p, name, uuid, 777, at)
}

fn frames(h: &Handle) -> VecDeque<Bytes> {
    let mut q = VecDeque::new();
    h.outbox.take(&mut q);
    q
}

/// Every packet waiting for this player as (id, body).
fn received(h: &Handle) -> Vec<(i32, Vec<u8>)> {
    let mut out = Vec::new();
    for f in frames(h) {
        let mut r = Reader::new(&f);
        while r.remaining() > 0 {
            let packet = r.prefixed("frame", 4096).unwrap();
            let mut packet = Reader::new(packet);
            let packed = packet.varint().unwrap() > 0;
            let mut data = packet.rest().to_vec();
            if packed {
                data = miniz_oxide::inflate::decompress_to_vec_zlib(&data).unwrap();
            }
            let (id, mut body) = split_id(&data).unwrap();
            out.push((id, body.rest().to_vec()));
        }
    }
    out
}

fn ids(h: &Handle) -> Vec<i32> {
    received(h).into_iter().map(|(id, _)| id).collect()
}

pub fn count(ids: &[i32], id: i32) -> usize {
    ids.iter().filter(|&&i| i == id).count()
}

/// A hub with players in a flat world, driven by hand.
pub struct Game {
    pub hub: Hub,
    pub members: Vec<Membership>,
}

impl Game {
    /// Everyone stands at the origin.
    pub fn new(mode: GameMode, count: u128) -> Self {
        let p = players(10);
        let mut hub = Hub::new(&p);
        let members = (0..count)
            .map(|i| {
                let profile = Profile {
                    uuid: i + 1,
                    name: format!("P{i}"),
                    properties: Vec::new(),
                };
                let v = versions::get(777).unwrap();
                p.join(
                    p.next_entity_id(),
                    profile,
                    v,
                    mode,
                    pose(0.5, 0.5),
                    0,
                    None,
                )
            })
            .collect();
        hub.handle_events();
        Self { hub, members }
    }

    pub fn run(&mut self, ticks: u32) {
        (0..ticks).for_each(|_| self.hub.tick());
    }

    /// Ids of the packets sent to a player since the last call.
    pub fn sent(&self, i: usize) -> Vec<i32> {
        ids(&self.members[i])
    }
}

/// What a player is told about themselves after joining.
fn own_state(v: &versions::Ids) -> [i32; 8] {
    [
        v.commands,
        v.player_abilities,
        v.entity_event,
        v.set_held_slot,
        v.container_set_content,
        v.update_recipes,
        v.set_time,
        v.set_health,
    ]
}

#[test]
fn entity_ids_are_unique_across_threads() {
    let p = players(1);
    let per_thread = || (0..5000).map(|_| p.next_entity_id()).collect::<Vec<_>>();
    let all: Vec<i32> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..4).map(|_| s.spawn(per_thread)).collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    assert!(all.iter().all(|&id| id > 0));
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());

    p.next_id.store(i32::MAX - 1, Ordering::Relaxed);
    assert_eq!(p.next_entity_id(), i32::MAX);
    assert_eq!(
        p.next_entity_id(),
        1,
        "starts over instead of going negative"
    );
}

#[test]
fn places_are_limited_and_returned() {
    let p = players(2);
    let a = p.reserve().unwrap();
    let _b = p.reserve().unwrap();
    assert!(p.reserve().is_none());
    drop(a);
    assert!(p.reserve().is_some());
    assert!(players(0).reserve().is_none());
    assert!(players(-5).reserve().is_none());
}

#[test]
fn join_and_leave_reach_everyone_and_leave_nothing_behind() {
    let p = players(10);
    let mut hub = Hub::new(&p);
    let v = versions::get(777).unwrap().data.ids;

    let a = join(&p, "A", pose(0.5, 0.5));
    hub.handle_events();
    assert_eq!(p.online(), 1);
    assert_eq!(
        ids(&a),
        [&[v.player_info], &own_state(&v)[..], &[v.system_chat]].concat(),
        "sees itself listed"
    );

    let b = join(&p, "B", pose(1.5, 0.5));
    hub.handle_events();
    assert_eq!(p.online(), 2);
    let (got_a, got_b) = (ids(&a), ids(&b));
    assert_eq!(
        got_a,
        [v.player_info, v.add_entity, v.entity_data, v.system_chat]
    );
    // Both list entries, then only the other player's entity.
    assert_eq!(count(&got_b, v.player_info), 2);
    assert_eq!(count(&got_b, v.add_entity), 1);
    let info = got_b.iter().rposition(|&i| i == v.player_info);
    let entity = got_b.iter().position(|&i| i == v.add_entity);
    assert!(info < entity, "listed before it appears");

    let gone = Arc::downgrade(&b.handle);
    drop(b);
    assert_eq!(p.online(), 1, "counted out at once");
    hub.handle_events();
    assert_eq!(
        ids(&a),
        [v.remove_entities, v.player_info_remove, v.system_chat]
    );
    assert!(
        gone.upgrade().is_none(),
        "nothing keeps the player in memory"
    );

    drop(a);
    hub.handle_events();
    assert_eq!((p.online(), hub.entries.len()), (0, 0));
}

#[test]
fn same_account_replaces_the_old_connection() {
    let p = players(10);
    let mut hub = Hub::new(&p);
    let first = join(&p, "A", pose(0.5, 0.5));
    let second = join(&p, "A", pose(0.5, 0.5));
    hub.handle_events();
    assert_eq!(first.outbox.closed().as_deref(), Some(MSG_DUPLICATE));
    assert_eq!(second.outbox.closed(), None);
    // The old connection ending later must not remove the new player.
    drop(first);
    hub.handle_events();
    assert_eq!((p.online(), hub.entries.len()), (1, 1));
    assert_eq!(hub.entries[0].handle.entity_id, second.entity_id);
}

#[test]
fn movement_reaches_others_but_not_the_mover() {
    let p = players(10);
    let mut hub = Hub::new(&p);
    let v = versions::get(777).unwrap().data.ids;
    let all: Vec<_> = ["A", "B", "C"]
        .map(|n| join(&p, n, pose(0.5, 0.5)))
        .into_iter()
        .collect();
    hub.handle_events();
    all.iter().for_each(|h| drop(frames(h)));

    hub.track();
    assert!(all.iter().all(|h| frames(h).is_empty()), "nobody moved");

    for h in &all {
        h.set_pose(Pose {
            yaw: 64,
            ..pose(1.5, 0.5)
        });
    }
    hub.track();
    for h in &all {
        let got = received(h);
        assert_eq!(got.len(), 4, "a move and a head turn for the other two");
        let mut movers = HashSet::new();
        for (id, body) in &got {
            assert!([v.entity_move_rot, v.rotate_head].contains(id));
            movers.insert(Reader::new(body).varint().unwrap());
        }
        let others: HashSet<i32> = all.iter().map(|o| o.entity_id).collect();
        assert_eq!(movers.len(), 2);
        assert!(movers.is_subset(&others) && !movers.contains(&h.entity_id));
    }
    hub.track();
    assert!(all.iter().all(|h| frames(h).is_empty()), "standing still");
}

#[test]
fn entities_come_and_go_with_distance() {
    let p = players(10);
    let mut hub = Hub::new(&p);
    let v = versions::get(777).unwrap().data.ids;
    let (a, b) = (
        join(&p, "A", pose(0.5, 0.5)),
        join(&p, "B", pose(1000.5, 0.5)),
    );
    hub.handle_events();
    assert_eq!(count(&ids(&a), v.add_entity), 0, "too far away");
    assert_eq!(count(&ids(&b), v.add_entity), 0);

    // Range is 2 chunks: 47 is in chunk 2, 48 in chunk 3.
    b.set_pose(pose(47.0, 0.5));
    hub.track();
    // It appears where others knew it, then jumps to where it is now.
    assert_eq!(ids(&a), [v.add_entity, v.entity_data, v.entity_sync]);
    assert_eq!(ids(&b), [v.add_entity, v.entity_data]);
    b.set_pose(pose(48.0, 0.5));
    hub.track();
    assert_eq!(ids(&a), [v.remove_entities]);
    assert_eq!(ids(&b), [v.remove_entities]);

    // Both cross into range in the same tick: still one appearance each.
    a.set_pose(pose(500.0, 500.0));
    b.set_pose(pose(501.0, 500.0));
    hub.track();
    assert_eq!(count(&ids(&a), v.add_entity), 1);
    assert_eq!(count(&ids(&b), v.add_entity), 1);
}

#[test]
fn broadcasts_are_encoded_once_per_protocol() {
    let p = players(10);
    let mut hub = Hub::new(&p);
    let all: Vec<_> = [(1, 777), (2, 777), (3, 775)]
        .map(|(u, proto)| join_as(&p, &format!("P{u}"), u, proto, pose(0.5, 0.5)))
        .into_iter()
        .collect();
    hub.handle_events();
    all.iter().for_each(|h| drop(frames(h)));

    all[0].chat("hello".into());
    hub.handle_events();
    let got: Vec<_> = all.iter().map(|h| frames(h).pop_front().unwrap()).collect();
    assert_eq!(got[0].as_ptr(), got[1].as_ptr(), "the same memory");
    assert_ne!(got[0].as_ptr(), got[2].as_ptr());
    assert!(got[0].ends_with(b"<P1> hello\0"));
    assert!(got[2].ends_with(b"<P1> hello\0"));

    // Movement too: one buffer, of which the mover gets the parts around its own.
    all[2].set_pose(pose(2.5, 0.5));
    hub.track();
    let got: Vec<_> = all[..2]
        .iter()
        .map(|h| frames(h).pop_front().unwrap())
        .collect();
    assert_eq!(got[0].as_ptr(), got[1].as_ptr());
    assert!(frames(&all[2]).is_empty());
}

#[test]
fn a_full_outbox_closes_only_the_slow_client() {
    let mut p = new_players(10);
    p.outbox_limit = 4096;
    let p = Arc::new(p);
    let mut hub = Hub::new(&p);
    let (slow, fast) = (
        join(&p, "Slow", pose(0.5, 0.5)),
        join(&p, "Fast", pose(0.5, 0.5)),
    );
    hub.handle_events();
    let mut lines = 0;
    for i in 0..500 {
        fast.chat(format!("line {i}"));
        hub.handle_events();
        lines += frames(&fast).len();
        let q = lock(&slow.outbox.queue);
        assert!(q.cost <= 4096, "never over the limit");
    }
    assert!(lines >= 500, "the other player got every line");
    assert_eq!(fast.outbox.closed(), None);
    assert_eq!(slow.outbox.closed().as_deref(), Some(MSG_SLOW));
    assert!(frames(&slow).is_empty(), "its frames were freed");
}

#[tokio::test]
async fn outbox_wakes_its_reader() {
    let o = Arc::new(Outbox::new(1000));
    let reader = tokio::spawn({
        let o = o.clone();
        async move {
            let (mut n, mut q) = (0, VecDeque::new());
            loop {
                o.wait().await;
                if let Some(reason) = o.closed() {
                    return (n, reason);
                }
                o.take(&mut q);
                n += q.drain(..).count();
            }
        }
    });
    for _ in 0..100 {
        o.push(Bytes::from_static(b"x"));
        tokio::task::yield_now().await;
    }
    o.close("bye");
    assert_eq!(reader.await.unwrap(), (100, "bye".into()));
    assert_eq!(o.wait_closed().await, "bye");
}

#[test]
fn list_names_everyone_or_counts() {
    let p = players(500);
    let mut hub = Hub::new(&p);
    let all: Vec<_> = (0..150)
        .map(|i| join(&p, &format!("P{i:03}"), pose(i as f64 * 1000.0, 0.0)))
        .collect();
    hub.handle_events();
    all.iter().for_each(|h| drop(frames(h)));
    all[0].list();
    hub.handle_events();
    // Long enough to be compressed: length, uncompressed length, zlib data.
    let frame = frames(&all[0]).pop_front().unwrap();
    let mut r = Reader::new(&frame);
    r.varint().unwrap();
    let len = r.varint().unwrap() as usize;
    let mut body = Vec::new();
    crate::net::compression::decompress_into(r.rest(), len, &mut body).unwrap();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("There are 150 of a max of 500 players online: P000, P001"));
    assert!(text.contains("P099 and 50 more"));
    assert!(frames(&all[1]).is_empty(), "only for who asked");
}

fn console(g: &mut Game, c: HubCommand) -> String {
    g.hub.console(c)
}

#[test]
fn op_and_deop_take_effect_at_once() {
    let mut g = Game::new(GameMode::Survival, 2);
    let v = &versions::get(777).unwrap().data.ids;
    let ask = |g: &mut Game| {
        g.members[0].game_mode_command(GameMode::Creative, None);
        g.hub.handle_events();
        g.members[0].game_mode()
    };
    assert_eq!(ask(&mut g), GameMode::Survival);
    g.sent(0);
    g.sent(1);

    assert_eq!(console(&mut g, HubCommand::Op("p0".into())), "");
    assert!(g.members[0].is_operator() && !g.members[1].is_operator());
    assert_eq!(g.sent(0), [v.entity_event, v.commands, v.system_chat]);
    assert!(g.sent(1).is_empty());
    assert_eq!(ask(&mut g), GameMode::Creative);
    let again = console(&mut g, HubCommand::Op("P0".into()));
    assert_eq!(again, "P0 is already an operator.");

    g.hub.set_mode(0, GameMode::Survival);
    g.sent(0);
    assert_eq!(console(&mut g, HubCommand::Deop("P0".into())), "");
    assert_eq!(g.sent(0), [v.entity_event, v.commands, v.system_chat]);
    assert_eq!(ask(&mut g), GameMode::Survival);
    let again = console(&mut g, HubCommand::Deop("P0".into()));
    assert_eq!(again, "P0 is not an operator.");
}

#[test]
fn operators_are_remembered_while_away() {
    let p = players(10);
    let mut hub = Hub::new(&p);
    // From the settings, in another case.
    hub.console(HubCommand::Deop("ADMIN".into()));
    hub.console(HubCommand::Op("Steve".into()));
    let (admin, steve) = (join(&p, "Admin", pose(0.5, 0.5)), {
        join(&p, "steve", pose(0.5, 0.5))
    });
    hub.handle_events();
    assert!(!admin.is_operator() && steve.is_operator());
}

#[test]
fn console_commands_reach_the_players() {
    let mut g = Game::new(GameMode::Survival, 2);
    let v = &versions::get(777).unwrap().data.ids;
    let mode = |name: &str| HubCommand::GameMode(GameMode::Creative, name.into());
    assert_eq!(console(&mut g, mode("P1")), "");
    assert_eq!(g.members[1].game_mode(), GameMode::Creative);
    assert_eq!(g.members[0].game_mode(), GameMode::Survival);
    assert_eq!(
        console(&mut g, mode("P7")),
        "No player called P7 is online."
    );

    let list = console(&mut g, HubCommand::List);
    let (a, b) = (g.members[0].entity_id, g.members[1].entity_id);
    assert_eq!(
        list,
        format!(
            "2 of 10 players online\nP0 (entity {a}, 26.3 / protocol 777)\nP1 (entity {b}, 26.3 / protocol 777)"
        )
    );

    g.sent(0);
    g.sent(1);
    assert_eq!(console(&mut g, HubCommand::Say("hi & bye".into())), "");
    assert_eq!(
        (g.sent(0), g.sent(1)),
        (vec![v.system_chat], vec![v.system_chat])
    );

    let kick = |name: &str, why: Option<&str>| HubCommand::Kick(name.into(), why.map(Into::into));
    assert_eq!(console(&mut g, kick("p0", Some("be nice"))), "");
    assert_eq!(g.members[0].outbox.closed().as_deref(), Some("be nice"));
    assert_eq!(g.members[1].outbox.closed(), None);
    assert_eq!(console(&mut g, kick("P1", None)), "");
    assert_eq!(g.members[1].outbox.closed().as_deref(), Some(MSG_KICKED));
}

#[test]
fn a_stopping_server_sends_everyone_away() {
    let p = players(10);
    let mut hub = Hub::new(&p);
    let early = join(&p, "early", pose(0.5, 0.5));
    p.send(Event::ShutDown);
    let late = join(&p, "late", pose(0.5, 0.5));
    hub.handle_events();
    for m in [early, late] {
        assert_eq!(m.outbox.closed().as_deref(), Some(MSG_CLOSED));
    }
}
